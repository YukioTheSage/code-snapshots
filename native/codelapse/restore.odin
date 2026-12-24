package codelapse

import "core:encoding/json"
import "core:fmt"
import "core:os"
import "core:slice"
import "core:strings"
import "core:sync"
import "core:thread"

// A restore changes the workspace in this order:
//
//   1. Compare the snapshot with the workspace, stepping over every folder
//      that is the same in both, and list what has to change.
//   2. Check that the store has all the content that is needed.
//   3. If a file about to be replaced or deleted is in no snapshot yet, take
//      a backup snapshot.
//   4. Write the list of changes to restore.journal.
//   5. Delete, create and overwrite files where they are, on several threads.
//   6. Make sure it has all reached the drive, then remove restore.journal.
//
// Up to step 4 nothing in the workspace has been touched. If step 5 fails or
// is cut short, the journal and the store are used to put everything back,
// except files that were edited in the meantime.

Restore_Options :: struct {
	backup:       bool,
	files:        []string,
	has_files:    bool,
	// Only find out what would change.
	dry_run:      bool,
}

Restore_Result :: struct {
	restored:  int,
	deleted:   int,
	skipped:   [dynamic]Skipped,
	backup_id: string,
	// Only for a dry run.
	changes:   Comparison,
}

File_State :: struct {
	kind: Kind `json:"kind"`,
	hash: string `json:"hash,omitempty"`,
	mode: u32 `json:"mode,omitempty"`,
}

Change :: struct {
	path:   string `json:"path"`,
	before: File_State `json:"before"`,
	after:  File_State `json:"after"`,
	// Not written to the journal.
	stat:   Stat `json:"-"`,
	entry:  Tree_Entry `json:"-"`,
	// The old content is known to be in a snapshot.
	saved:  bool `json:"-"`,
}

// A folder that is missing as a whole is one entry, however much is in it.
New_Folder :: struct {
	path: string `json:"path"`,
	hash: string `json:"hash"`,
	tree: Hash `json:"-"`,
}

Journal :: struct {
	target:   string `json:"target"`,
	previous: Current `json:"previous"`,
	deletes:  []Change `json:"deletes"`,
	writes:   []Change `json:"writes"`,
	created:  []New_Folder `json:"created"`,
	// Other folders that did not exist before, deepest last.
	folders:  []string `json:"folders"`,
	// Set when the changes are to become a git commit: the commit before it.
	head:     string `json:"head,omitempty"`,
}

Restore :: struct {
	store:   ^Store,
	target:  ^Snapshot,
	// Only what differs between the snapshot and the workspace.
	want:    File_Map,
	have:    map[string]Found_File,
	created: [dynamic]New_Folder,
	deletes: [dynamic]Change,
	writes:  [dynamic]Change,
	// Paths in deletes, for quick lookup.
	leaving: map[string]struct{},
	// List the files in missing folders one by one.
	by_file: bool,
	folders: [dynamic]string,
	seen:    map[string]struct{},
	mutex:   sync.Mutex,
	err:     Error,
	files:   int,
	result:  Restore_Result,
}

Found_File :: struct {
	kind:  Kind,
	hash:  Hash,
	stat:  Stat,
	saved: bool,
}

restore_snapshot :: proc(store: ^Store, config: Config, target_id: string, opts: Restore_Options) -> (result: Restore_Result, err: Error) {
	found := find_snapshot(store, target_id) or_return
	// Taking the backup can move the list this points into.
	target := new_clone(found^)
	r := Restore {
		store  = store,
		target = target,
		by_file = opts.dry_run,
	}
	// Only a restore of everything brings the workspace to the snapshot. After
	// one of a selective snapshot it is at none, and after one of some files
	// it is as much at the last one as before.
	current := Current{target.id, target.sequence}
	if len(opts.files) > 0 {
		current = store.current
	} else if target.is_selective {
		current = {}
	}
	for skipped in target.skipped {
		append(&r.result.skipped, skipped)
	}
	if len(opts.files) == 0 && opts.has_files {
		return {}, "No files were named after --files"
	}
	if len(opts.files) > 0 || target.is_selective {
		select_files(&r, opts.files) or_return
	} else {
		scan := scan_workspace(store, config, false) or_return
		compare_folders(&r, scan, scan.root, target.root, "") or_return
		plan_deletes(&r) or_return
	}
	plan_writes(&r) or_return
	check_stored(&r) or_return
	if opts.dry_run {
		for change in r.writes {
			append(&r.result.changes.added if change.before.kind == .None else &r.result.changes.modified, change.path)
		}
		for change in r.deletes {
			append(&r.result.changes.deleted, change.path)
		}
		return r.result, nil
	}
	keep_unsaved_work(&r, config, opts.backup) or_return

	if len(r.deletes) + len(r.writes) + len(r.created) == 0 {
		set_current(store, current) or_return
		return r.result, nil
	}
	journal := carry_out(&r) or_return
	if current_err := set_current(store, current); current_err != nil {
		return {}, undo_failed(store, &journal, current_err.(string))
	}
	crash_point()
	remove_journal(store) or_return
	r.result.restored = r.files
	r.result.deleted = len(r.deletes)
	return r.result, nil
}

// Makes the planned changes, or none of them. The journal stays, so that what
// comes next can still undo them.
carry_out :: proc(r: ^Restore, head := "") -> (journal: Journal, err: Error) {
	journal = {
		target   = r.target.id,
		previous = r.store.current,
		deletes  = r.deletes[:],
		writes   = r.writes[:],
		created  = r.created[:],
		folders  = r.folders[:],
		head     = head,
	}
	data, _ := json.marshal(journal)
	path := store_path(r.store, "restore.journal")
	if fs_err := write_file_safely(path, data, store_path(r.store, "tmp")); fs_err != .None {
		return {}, errorf("Nothing was changed. The restore could not be prepared: %s", fs_error_text(fs_err))
	}
	crash_point()
	if apply_err := apply_changes(r); apply_err != nil {
		return {}, undo_failed(r.store, &journal, apply_err.(string))
	}
	return journal, nil
}

undo_failed :: proc(store: ^Store, journal: ^Journal, reason: string) -> Error {
	if undo_err := undo_restore(store, journal); undo_err != nil {
		return errorf("The restore failed: %s. %s", reason, undo_err.(string))
	}
	return errorf("The restore failed and was undone: %s", reason)
}

// Restores only some files. Nothing else is looked at and nothing is deleted.
select_files :: proc(r: ^Restore, files: []string) -> Error {
	if len(files) == 0 {
		r.want = flatten_tree(r.store, r.target.root) or_return
		return check_name_collisions(r, r.want)
	}
	for selected in files {
		entry, found := find_entry(r.store, r.target.root, selected)
		if !found {
			return errorf("%s is not in snapshot %s", selected, r.target.id)
		}
		if entry.kind != .Dir {
			r.want[selected] = entry
			continue
		}
		inside := flatten_tree(r.store, entry.hash) or_return
		for path, file in inside {
			r.want[join_path(selected, path)] = file
		}
	}
	return check_name_collisions(r, r.want)
}

// "Readme.md" and "README.md" are one file on Windows and usually on macOS.
check_name_collisions :: proc(r: ^Restore, files: File_Map) -> Error {
	if !r.store.case_insensitive {
		return nil
	}
	folded := make(map[string]string, len(files))
	for path in files {
		key := strings.to_lower(path)
		if other, found := folded[key]; found {
			return same_file_error(other, path)
		}
		folded[key] = path
	}
	return nil
}

same_file_error :: proc(a, b: string) -> Error {
	return errorf("Nothing was changed. This snapshot holds both %s and %s, which are the same file on this computer", a, b)
}

read_target_folder :: proc(r: ^Restore, hash: Hash) -> (entries: []Tree_Entry, err: Error) {
	entries = read_tree(r.store, hash) or_return
	if r.store.case_insensitive {
		folded := make(map[string]string, len(entries))
		for entry in entries {
			key := strings.to_lower(entry.name)
			if other, found := folded[key]; found {
				return nil, same_file_error(other, entry.name)
			}
			folded[key] = entry.name
		}
	}
	return
}

// Walks through both trees together. have is nil where the workspace has no
// such folder, and want is empty where the snapshot has none.
compare_folders :: proc(r: ^Restore, scan: ^Scan, have: ^Folder, want: Hash, path: string) -> Error {
	add_have :: proc(r: ^Restore, scan: ^Scan, path: string, item: Item) -> Error {
		if item.gone {
			return nil
		}
		here := join_path(path, item.name)
		if item.child != nil {
			return compare_folders(r, scan, item.child, {}, here)
		}
		r.have[here] = {item.kind, item.hash, item.stat, item.known && scan.manifest_live}
		return nil
	}
	if have != nil && have.hash == want {
		return nil
	}
	if have == nil && !r.by_file {
		if _, err := fs_lstat(join_path(r.store.workspace, path)); err == .Not_Found {
			want := want
			append(&r.created, New_Folder{path, hex_text(want[:]), want})
			return nil
		}
	}
	entries: []Tree_Entry
	if want != {} {
		entries = read_target_folder(r, want) or_return
	}
	items: []Item
	if have != nil {
		slice.sort_by(have.items[:], proc(a, b: Item) -> bool {return a.name < b.name})
		items = have.items[:]
	}
	at := 0
	for entry in entries {
		for ; at < len(items) && items[at].name < entry.name; at += 1 {
			add_have(r, scan, path, items[at]) or_return
		}
		here := join_path(path, entry.name)
		item: ^Item
		if at < len(items) && items[at].name == entry.name {
			item = &items[at]
			at += 1
			if !item.gone && item.hash == entry.hash && same_kind(item.kind, entry.kind, r.target.imported) {
				continue
			}
		}
		if entry.kind == .Dir {
			child := item.child if item != nil && !item.gone else nil
			compare_folders(r, scan, child, entry.hash, here) or_return
			if item != nil && child == nil {
				add_have(r, scan, path, item^) or_return
			}
		} else {
			if item != nil {
				add_have(r, scan, path, item^) or_return
			}
			r.want[here] = entry
		}
	}
	for ; at < len(items); at += 1 {
		add_have(r, scan, path, items[at]) or_return
	}
	return nil
}

plan_deletes :: proc(r: ^Restore) -> Error {
	rules: map[string]^Rules
	old_paths: map[string]struct{}
	if r.target.imported && len(r.have) > 0 {
		old_paths = paths_in_old_snapshots(r.store) or_return
	}
	outer: for path, file in r.have {
		if path in r.want {
			continue
		}
		for skipped in r.target.skipped {
			if is_under(path, skipped.path) {
				continue outer
			}
		}
		// A file the snapshot ignored was never saved, and it being absent
		// there says nothing. A .env file is the usual case.
		if was_ignored(r, &rules, path) {
			append(&r.result.skipped, Skipped{path = path, reason = "the snapshot ignored this file"})
			continue
		}
		if r.target.imported && path not_in old_paths {
			append(&r.result.skipped, Skipped{path = path, reason = "no snapshot of the older version has this file, so it may have been left out"})
			continue
		}
		add_delete(r, path, file)
	}
	return nil
}

// An old snapshot did not say which files it left out. A file that another
// old snapshot has is one it could save, so there its absence means something.
paths_in_old_snapshots :: proc(store: ^Store) -> (paths: map[string]struct{}, err: Error) {
	seen: map[Hash]struct{}
	for snapshot in store.snapshots {
		if !snapshot.imported || snapshot.root in seen {
			continue
		}
		seen[snapshot.root] = {}
		files := flatten_tree(store, snapshot.root) or_return
		for path in files {
			paths[path] = {}
		}
	}
	return
}

plan_writes :: proc(r: ^Restore) -> Error {
	folded: map[string]struct{}
	if r.store.case_insensitive {
		for path in r.leaving {
			folded[strings.to_lower(path)] = {}
		}
	}
	for folder in r.created {
		check_parents(r, folder.path) or_return
	}
	for path in sorted_paths(r.want) {
		entry := r.want[path]
		if entry.kind == .Link && ODIN_OS == .Windows {
			append(&r.result.skipped, Skipped{path = path, reason = "links are not restored on Windows"})
			continue
		}
		change := Change {
			path  = path,
			entry = entry,
		}
		hash := entry.hash
		change.after = {
			kind = entry.kind,
			hash = hex_text(hash[:]),
		}
		if file, found := r.have[path]; found {
			set_before(&change, file)
		} else if !r.store.case_insensitive || strings.to_lower(path) not_in folded {
			// Ignored, skipped or absent.
			present := look_at(r.store, path) or_return
			if present.hash == entry.hash && same_kind(present.kind, entry.kind, r.target.imported) {
				continue
			}
			if present.kind == .Dir {
				clear_folder(r, path) or_return
			} else if present.kind != .None {
				set_before(&change, present)
			}
		}
		if r.target.imported && change.before.kind == .Exec {
			change.after.kind, change.after.mode = .Exec, change.before.mode
		}
		check_parents(r, path) or_return
		append(&r.writes, change)
	}
	slice.sort_by(r.deletes[:], proc(a, b: Change) -> bool {return a.path < b.path})
	return nil
}

set_before :: proc(change: ^Change, file: Found_File) {
	hash := file.hash
	change.before = {file.kind, hex_text(hash[:]), file.stat.mode}
	change.stat = file.stat
	change.saved = file.saved
	// Keep unusual permissions, such as a file only its owner may read.
	if file.kind == change.after.kind && file.kind != .Link {
		change.after.mode = file.stat.mode
	}
}

add_delete :: proc(r: ^Restore, path: string, file: Found_File) {
	if path in r.leaving {
		return
	}
	change := Change {
		path = path,
	}
	set_before(&change, file)
	append(&r.deletes, change)
	r.leaving[path] = {}
}

look_at :: proc(store: ^Store, path: string) -> (file: Found_File, err: Error) {
	full := join_path(store.workspace, path)
	stat, fs_err := fs_lstat(full)
	if fs_err == .Not_Found {
		return {}, nil
	}
	if fs_err == .None {
		#partial switch stat.kind {
		case .Dir:
			return {kind = .Dir, stat = stat}, nil
		case .File:
			data: []u8
			data, stat, fs_err = fs_read(full)
			if fs_err == .None {
				defer delete(data)
				return {.Exec if stat.exec else .File, sha256(data), stat, false}, nil
			}
		case .Link:
			target: string
			target, fs_err = fs_read_link(full)
			if fs_err == .None {
				return {.Link, sha256(transmute([]u8)target), stat, false}, nil
			}
		}
	}
	return {}, errorf("Nothing was changed. %s cannot be replaced: %s", path, fs_error_text(fs_err) if fs_err != .None else "it is not a regular file")
}

// Every folder above path must be a real folder. Following a link here would
// write outside the workspace.
check_parents :: proc(r: ^Restore, path: string) -> Error {
	folder := parent_path(path)
	if folder == "" || folder in r.seen {
		return nil
	}
	check_parents(r, folder) or_return
	r.seen[folder] = {}
	stat, err := fs_lstat(join_path(r.store.workspace, folder))
	if err == .None && stat.kind == .Dir {
		return nil
	}
	if err != .None && err != .Not_Found {
		return errorf("Nothing was changed. %s cannot be opened: %s", folder, fs_error_text(err))
	}
	append(&r.folders, folder)
	if err == .None && folder not_in r.leaving {
		add_delete(r, folder, look_at(r.store, folder) or_return)
	}
	return nil
}

// A file is to take the place of a folder. That is only right when everything
// in the folder is being removed anyway.
clear_folder :: proc(r: ^Restore, folder: string) -> Error {
	entries, err := fs_list(join_path(r.store.workspace, folder))
	if err != .None {
		return errorf("Nothing was changed. %s cannot be opened: %s", folder, fs_error_text(err))
	}
	for entry in entries {
		path := join_path(folder, entry.name)
		if entry.stat.kind == .Dir {
			clear_folder(r, path) or_return
		} else if path in r.have {
			add_delete(r, path, r.have[path])
		} else if path not_in r.leaving {
			return errorf("Nothing was changed. The snapshot has a file at %s, but there is a folder there now, and %s in it would be lost", folder, path)
		}
	}
	return nil
}

// Whether the .gitignore files inside the snapshot leave this path out.
was_ignored :: proc(r: ^Restore, known: ^map[string]^Rules, path: string) -> bool {
	rules_for :: proc(r: ^Restore, known: ^map[string]^Rules, folder: string) -> ^Rules {
		if rules, found := known[folder]; found {
			return rules
		}
		rules: ^Rules
		if folder == "" {
			rules = parse_rules(nil, "", BUILT_IN_RULES)
		} else {
			rules = rules_for(r, known, parent_path(folder))
		}
		entry, found := find_entry(r.store, r.target.root, join_path(folder, ".gitignore"))
		if found && (entry.kind == .File || entry.kind == .Exec) {
			if text, err := get_object(r.store, entry.hash); err == nil {
				rules = parse_rules(rules, folder, string(text))
			}
		}
		known[strings.clone(folder)] = rules
		return rules
	}
	for i in 0 ..= len(path) {
		if i == len(path) || path[i] == '/' {
			folder, name := parent_path(path[:i]), base_name(path[:i])
			if is_ignored(rules_for(r, known, folder), folder, name, i < len(path), r.store.case_insensitive) {
				return true
			}
		}
	}
	return false
}

// Finds missing content before anything is touched. Damaged content shows
// when it is read; the restore is then undone.
check_stored :: proc(r: ^Restore) -> Error {
	check_folder :: proc(r: ^Restore, hash: Hash, path: string) -> Error {
		for entry in read_target_folder(r, hash) or_return {
			here := join_path(path, entry.name)
			if entry.kind == .Dir {
				check_folder(r, entry.hash, here) or_return
			} else if !has_object(r.store, entry.hash) {
				return errorf("%s is missing from the store", here)
			} else if entry.kind == .Link && ODIN_OS == .Windows {
				append(&r.result.skipped, Skipped{path = here, reason = "links are not restored on Windows"})
			}
		}
		return nil
	}
	err: Error
	for folder in r.created {
		if err == nil {
			err = check_folder(r, folder.tree, folder.path)
		}
	}
	for change in r.writes {
		if err == nil && !has_object(r.store, change.entry.hash) {
			err = errorf("%s is missing from the store", change.path)
		}
	}
	if err != nil {
		return errorf("Nothing was changed. The snapshot cannot be restored: %s", err.(string))
	}
	return nil
}

write_mode :: proc(state: File_State) -> u32 {
	if state.mode != 0 {
		return state.mode
	}
	return FS_MODE_EXEC if state.kind == .Exec else 0
}

// Content that is about to disappear must be in some snapshot first.
keep_unsaved_work :: proc(r: ^Restore, config: Config, always: bool) -> Error {
	needed := always
	extra := make([dynamic]string)
	unsure := make([dynamic]Hash)
	for list in ([2][]Change{r.deletes[:], r.writes[:]}) {
		for change in list {
			if change.before.kind == .None {
				continue
			}
			append(&extra, change.path)
			if !change.saved {
				hash, _ := hash_from_hex(change.before.hash)
				append(&unsure, hash)
			}
		}
	}
	if len(unsure) > 0 && !needed {
		live, err := reachable_objects(r.store)
		// If a listing cannot be read, take the backup to be sure.
		needed = err != nil
		for hash in unsure {
			needed ||= hash not_in live
		}
	}
	if needed {
		backup, err := create_snapshot(r.store, config, {
			description = fmt.aprintf("Before restoring \"%s\"", r.target.description),
			tags = []string{"backup"},
			extra = extra[:],
			protect = r.target.id,
			if_changed = true,
		})
		if err != nil {
			return errorf("Nothing was changed. The backup could not be saved: %s", err.(string))
		}
		// Nothing changed since the last snapshot, so that one is the backup.
		r.result.backup_id = backup.id if backup.id != "" else last_full_snapshot(r.store).id
	}
	for list in ([2][]Change{r.deletes[:], r.writes[:]}) {
		for change in list {
			hash, _ := hash_from_hex(change.before.hash)
			if change.before.kind != .None && !has_object(r.store, hash) {
				return errorf("Nothing was changed. %s was edited while the restore was being prepared. Try again.", change.path)
			}
		}
	}
	return nil
}

// Stops if the file is no longer the one that was looked at.
unchanged_since :: proc(store: ^Store, change: Change) -> bool {
	stat, err := fs_lstat(join_path(store.workspace, change.path, context.temp_allocator))
	if change.before.kind == .None {
		return err == .Not_Found
	}
	return err == .None && same_file_state(stat, change.stat)
}

apply_changes :: proc(r: ^Restore) -> Error {
	store := r.store
	// Writing to the drive while files are still being created takes about
	// half the time of doing it afterwards.
	Flusher :: struct {
		stop: bool,
		path: string,
	}
	flusher := Flusher{false, store.workspace}
	flushing: ^thread.Thread
	if FS_CAN_SYNC_DRIVE && len(r.created) + len(r.writes) > 0 {
		flushing = thread.create_and_start_with_poly_data(&flusher, proc(flusher: ^Flusher) {
			for !sync.atomic_load(&flusher.stop) {
				if !fs_sync_drive(flusher.path) {
					return
				}
				free_all(context.temp_allocator)
			}
		})
	}
	err := change_files(r)
	if flushing != nil {
		sync.atomic_store(&flusher.stop, true)
		thread.join(flushing)
		thread.destroy(flushing)
	}
	if err != nil {
		return err
	}
	return sync_changes(store, r.writes[:], r.deletes[:], r.created[:])
}

change_files :: proc(r: ^Restore) -> Error {
	store := r.store
	for change in r.deletes {
		if !unchanged_since(store, change) {
			return errorf("%s was edited during the restore", change.path)
		}
		err := fs_remove(join_path(store.workspace, change.path))
		if fail_point() {
			err = .Other
		}
		if err != .None {
			return errorf("%s could not be deleted: %s", change.path, fs_error_text(err))
		}
		crash_point()
	}
	for change in r.deletes {
		remove_empty_folders(store, parent_path(change.path))
	}
	for change in r.writes {
		full := join_path(store.workspace, change.path)
		if stat, err := fs_lstat(full); change.before.kind == .None && err == .None && stat.kind == .Dir {
			remove_folder_tree(full)
		}
		make_parent(r, change.path) or_return
	}
	for folder in r.created {
		make_parent(r, folder.path) or_return
	}
	threads := clamp(os.get_processor_core_count() * 2, 2, 8)
	run_tree(r.created[:], r, threads, create_folder)
	if r.err == nil {
		run_parallel(len(r.writes), r, write_change)
	}
	return r.err
}

make_parent :: proc(r: ^Restore, path: string) -> Error {
	folder := parent_path(path)
	if err := make_dirs(join_path(r.store.workspace, folder)); err != .None {
		return errorf("The folder %s could not be created: %s", folder, fs_error_text(err))
	}
	return nil
}

// Keeps the first error. The other threads stop when they see it.
fail_restore :: proc(r: ^Restore, err: Error) {
	sync.guard(&r.mutex)
	if r.err == nil {
		r.err = err
	}
}

has_failed :: proc(r: ^Restore) -> bool {
	sync.guard(&r.mutex)
	return r.err != nil
}

// Restored files only have to be permanent before restore.journal is removed.
// Until then a power cut is undone like any other interruption.
RESTORE_SYNC :: Sync.None when FS_CAN_SYNC_DRIVE else Sync.Batch

// Creates a folder that does not exist and the files directly in it.
create_folder :: proc(r: ^Restore, folder: New_Folder, found: ^[dynamic]New_Folder) {
	if has_failed(r) {
		return
	}
	full := join_path(r.store.workspace, folder.path)
	if err := fs_mkdir(full); err != .None {
		fail_restore(r, errorf("The folder %s could not be created: %s", folder.path, fs_error_text(err)))
		return
	}
	crash_point()
	entries, tree_err := read_tree(r.store, folder.tree)
	if tree_err != nil {
		fail_restore(r, tree_err)
		return
	}
	for entry in entries {
		path := join_path(folder.path, entry.name)
		if entry.kind == .Dir {
			append(found, New_Folder{path = path, tree = entry.hash})
			continue
		}
		if entry.kind == .Link && ODIN_OS == .Windows {
			continue
		}
		data, get_err := get_object(r.store, entry.hash, context.temp_allocator)
		if get_err != nil {
			fail_restore(r, errorf("%s: %s", path, get_err.(string)))
			return
		}
		write_new_file(r, path, data, {kind = entry.kind})
	}
	if !FS_CAN_SYNC_DRIVE {
		if err := fs_sync_dir(full); err != .None {
			fail_restore(r, errorf("%s: %s", folder.path, fs_error_text(err)))
		}
	}
}

write_new_file :: proc(r: ^Restore, path: string, data: []u8, state: File_State) {
	full := join_path(r.store.workspace, path, context.temp_allocator)
	err: Fs_Error
	if state.kind == .Link {
		err = fs_make_link(full, string(data))
	} else {
		err = fs_create(full, data, write_mode(state), RESTORE_SYNC)
	}
	finish_change(r, path, err)
}

finish_change :: proc(r: ^Restore, path: string, err: Fs_Error) {
	err := err
	if fail_point() {
		err = .Other
	}
	if err != .None {
		fail_restore(r, errorf("%s could not be written: %s", path, fs_error_text(err)))
		return
	}
	sync.atomic_add(&r.files, 1)
	crash_point()
}

write_change :: proc(r: ^Restore, i: int) {
	if has_failed(r) {
		return
	}
	change := r.writes[i]
	data, get_err := get_object(r.store, change.entry.hash, context.temp_allocator)
	if get_err != nil {
		fail_restore(r, errorf("%s: %s", change.path, get_err.(string)))
		return
	}
	full := join_path(r.store.workspace, change.path, context.temp_allocator)
	if change.before.kind != .None && change.before.kind == change.after.kind && change.after.kind != .Link {
		result, err := fs_overwrite(full, data, change.stat, RESTORE_SYNC)
		switch result {
		case .Done:
			finish_change(r, change.path, err)
			return
		case .Changed:
			fail_restore(r, errorf("%s was edited during the restore", change.path))
			return
		case .Not_Possible:
		}
	}
	if !unchanged_since(r.store, change) {
		fail_restore(r, errorf("%s was edited during the restore", change.path))
		return
	}
	if change.before.kind != .None {
		if err := fs_remove(full); err != .None {
			fail_restore(r, errorf("%s could not be replaced: %s", change.path, fs_error_text(err)))
			return
		}
		crash_point()
	}
	write_new_file(r, change.path, data, change.after)
}

sync_changes :: proc(store: ^Store, writes, deletes: []Change, created: []New_Folder) -> Error {
	if fs_sync_drive(store.workspace) {
		return nil
	}
	folders: map[string]struct{}
	for list in ([2][]Change{writes, deletes}) {
		for change in list {
			folders[parent_path(change.path)] = {}
		}
	}
	for folder in created {
		folders[parent_path(folder.path)] = {}
	}
	for folder in folders {
		err := fs_sync_dir(join_path(store.workspace, folder))
		if err != .None && err != .Not_Found {
			return errorf("The restored files could not be made permanent: %s", fs_error_text(err))
		}
	}
	if err := fs_finish_batch(strings.concatenate({store.dir, "/tmp/", random_name()})); err != .None {
		return errorf("The restored files could not be made permanent: %s", fs_error_text(err))
	}
	return nil
}

// Used when undoing, where speed does not matter: the file appears complete or
// not at all.
place_file :: proc(full, staged: string, state: File_State) -> Fs_Error {
	near := strings.concatenate({full, ".codelapse-tmp"})
	if state.kind == .Link {
		fs_remove(near)
		fs_make_link(near, staged) or_return
	} else {
		err := fs_rename(staged, full)
		if err != .Cross_Device {
			return err
		}
		data, _ := fs_read(staged) or_return
		defer delete(data)
		fs_write(near, data, write_mode(state), .Full) or_return
	}
	err := fs_rename(near, full)
	if err != .None {
		fs_remove(near)
	}
	return err
}

remove_empty_folders :: proc(store: ^Store, folder: string) {
	for path := folder; path != ""; path = parent_path(path) {
		if err := fs_remove_dir(join_path(store.workspace, path)); err != .None && err != .Not_Found {
			return
		}
	}
}

// Only ever removes empty folders: removing a folder with files in it fails.
remove_folder_tree :: proc(full: string) {
	entries, _ := fs_list(full)
	for entry in entries {
		if entry.stat.kind == .Dir {
			remove_folder_tree(join_path(full, entry.name))
		}
	}
	fs_remove_dir(full)
}

remove_journal :: proc(store: ^Store) -> Error {
	if err := fs_remove(store_path(store, "restore.journal")); err != .None {
		return errorf("The restore could not be completed: %s", fs_error_text(err))
	}
	fs_sync_dir(store.dir)
	return nil
}

// Called when a command finds that an earlier restore was cut short.
recover_restore :: proc(store: ^Store) -> Error {
	path := store_path(store, "restore.journal")
	data, _, err := fs_read(path)
	journal: Journal
	if err != .None || json.unmarshal(data, &journal, .JSON) != nil {
		return errorf("An earlier restore was cut short and %s cannot be read", path)
	}
	if journal.head != "" {
		if _, commit := read_git_head(store.workspace); commit != "" && commit != journal.head {
			// The commit was made, so the files are as they should be.
			return remove_journal(store)
		}
	}
	undo_restore(store, &journal) or_return
	if journal.head != "" {
		_, _ = run_git(store.workspace, {"reset", "-q"})
	}
	warn("An earlier restore of %s was cut short, so its changes were undone.", journal.target)
	return nil
}

// Puts back what the journal lists. A file that is neither as it was before
// nor as the restore left it has been edited since, and stays as it is.
undo_restore :: proc(store: ^Store, journal: ^Journal) -> Error {
	put_back :: proc(store: ^Store, change: Change, failed: ^[dynamic]string) {
		if !valid_relative(change.path) {
			append(failed, change.path)
			return
		}
		full := join_path(store.workspace, change.path)
		if change.after.kind != .None {
			fs_remove(strings.concatenate({full, ".codelapse-tmp"}))
		}
		file, look_err := look_at(store, change.path)
		kind, hash := file.kind, file.hash
		if look_err != nil {
			append(failed, change.path)
			return
		}
		if kind == .Dir {
			// Only empty folders can be left from the restore itself.
			if change.before.kind == .None {
				return
			}
			remove_folder_tree(full)
			if _, err := fs_lstat(full); err != .Not_Found {
				warn("Warning: %s is now a folder with files in it and was left as it is", change.path)
				return
			}
			kind = .None
		}
		state := hex_text(hash[:]) if kind != .None else ""
		if kind == change.before.kind && state == change.before.hash {
			return
		}
		if (kind != change.after.kind || state != change.after.hash) && !was_cut_short(store, change, kind) {
			warn("Warning: %s was edited after the restore stopped and was left as it is", change.path)
			return
		}
		err: Fs_Error
		if change.before.kind == .None {
			err = fs_remove(full)
		} else {
			before, _ := hash_from_hex(change.before.hash)
			data, get_err := get_object(store, before)
			if get_err != nil {
				append(failed, change.path)
				return
			}
			staged := string(data)
			err = make_dirs(parent_path(full))
			if err == .None && change.before.kind != .Link {
				staged = strings.concatenate({store.dir, "/tmp/", random_name()})
				err = fs_write(staged, data, write_mode(change.before), .Full)
			}
			if err == .None {
				err = place_file(full, staged, change.before)
			}
		}
		if err != .None {
			append(failed, change.path)
		}
		crash_point()
	}

	failed := make([dynamic]string)
	for folder in journal.created {
		hash, ok := hash_from_hex(folder.hash)
		if !ok || !valid_relative(folder.path) {
			append(&failed, folder.path)
		} else {
			remove_created(store, folder.path, hash, &failed)
		}
	}
	#reverse for change in journal.writes {
		put_back(store, change, &failed)
	}
	#reverse for folder in journal.folders {
		if valid_relative(folder) {
			fs_remove_dir(join_path(store.workspace, folder))
		}
	}
	#reverse for change in journal.deletes {
		put_back(store, change, &failed)
	}
	if len(failed) > 0 {
		return errorf(
			"%d files could not be put back yet, starting with %s. Close programs that use them and run any CodeLapse command to try again.",
			len(failed),
			failed[0],
		)
	}
	sync_changes(store, journal.writes, journal.deletes, journal.created) or_return
	if store.current != journal.previous {
		if journal.previous.id == "" {
			fs_remove(store_path(store, "current"))
			store.current = {}
		} else {
			set_current(store, journal.previous) or_return
		}
	}
	return remove_journal(store)
}

// Removes what the restore created in a folder that was not there before.
// Anything else that has appeared in it stays.
remove_created :: proc(store: ^Store, path: string, tree: Hash, failed: ^[dynamic]string) {
	full := join_path(store.workspace, path)
	if stat, err := fs_lstat(full); err == .Not_Found || (err == .None && stat.kind != .Dir) {
		return
	}
	entries, tree_err := read_tree(store, tree)
	if tree_err != nil {
		append(failed, path)
		return
	}
	for entry in entries {
		here := join_path(path, entry.name)
		if entry.kind == .Dir {
			remove_created(store, here, entry.hash, failed)
			continue
		}
		file, err := look_at(store, here)
		if err != nil {
			append(failed, here)
			continue
		}
		if file.kind == .None {
			continue
		}
		ours := file.hash == entry.hash
		if !ours && file.kind != .Link && file.kind != .Dir {
			ours = is_unfinished(store, here, {}, entry.hash)
		}
		if !ours {
			warn("Warning: %s was edited after the restore stopped and was left as it is", here)
		} else if fs_remove(join_path(store.workspace, here)) != .None {
			append(failed, here)
		}
		crash_point()
	}
	fs_remove_dir(full)
}

// Whether the restore was stopped in the middle of this change: between
// deleting the old file and creating the new one, or while writing.
was_cut_short :: proc(store: ^Store, change: Change, kind: Kind) -> bool {
	if change.after.kind == .None {
		return false
	}
	if kind == .None {
		return change.before.kind != .None
	}
	if kind == .Link || change.after.kind == .Link {
		return false
	}
	before, _ := hash_from_hex(change.before.hash)
	after, _ := hash_from_hex(change.after.hash)
	return is_unfinished(store, change.path, before, after)
}

// Compares block by block, since a power cut can leave any mix of blocks that
// were written and blocks that were not. A file somebody edited does not look
// like that.
is_unfinished :: proc(store: ^Store, path: string, before, after: Hash) -> bool {
	disk, _, err := fs_read(join_path(store.workspace, path))
	if err != .None {
		return false
	}
	old: []u8
	if before != {} {
		data, old_err := get_object(store, before)
		if old_err != nil {
			return false
		}
		old = data
	}
	new, new_err := get_object(store, after)
	return new_err == nil && is_mixture(disk, old, new)
}

is_mixture :: proc(disk, old, new: []u8) -> bool {
	BLOCK :: 512
	if len(disk) > max(len(old), len(new)) {
		return false
	}
	for start := 0; start < len(disk); start += BLOCK {
		end := min(start + BLOCK, len(disk))
		at := start
		for at < min(end, len(new)) && disk[at] == new[at] {
			at += 1
		}
		if end <= len(old) && string(disk[at:end]) == string(old[at:end]) {
			continue
		}
		for b in disk[at:end] {
			if b != 0 {
				return false
			}
		}
	}
	return true
}

valid_relative :: proc(path: string) -> bool {
	rest := path
	for part in strings.split_iterator(&rest, "/") {
		if !valid_name(part) || is_git_name(part) {
			return false
		}
	}
	return path != ""
}
