package codelapse

import "core:os"
import "core:slice"
import "core:strings"
import "core:time"

// Reads the workspace into a tree of folders. Files that look the same as in
// the manifest of the last save are not opened, and a folder in which nothing
// changed keeps the hash it had.

Item :: struct {
	name:    string,
	kind:    Kind,
	stat:    Stat,
	size:    i64,
	hash:    Hash,
	// The state matches the manifest, so the hash is known.
	known:   bool,
	// The file did not change while it was read.
	settled: bool,
	gone:    bool,
	child:   ^Folder,
}

Folder :: struct {
	path:      string,
	hash:      Hash,
	rules:     ^Rules,
	items:     [dynamic]Item,
	saved:     ^Saved_Folder,
	parent:    ^Folder,
	// Position in the parent's items.
	index:     int,
	unchanged: bool,
	err:       Fs_Error,
	problems:  [dynamic]Problem,
}

Problem :: struct {
	name:   string,
	reason: string,
	// Keep the last saved version, as the present one cannot be read.
	keep:   bool,
}

// Something that is in the workspace but could not be saved. A restore never
// deletes these.
Skipped :: struct {
	path:   string `json:"path"`,
	reason: string `json:"reason"`,
	// The snapshot holds the last version that could be read.
	kept:   bool `json:"kept,omitempty"`,
}

Scan :: struct {
	store:         ^Store,
	config:        Config,
	root:          ^Folder,
	// Every folder, each one after the folder it is in.
	folders:       [dynamic]^Folder,
	skipped:       [dynamic]Skipped,
	manifest:      Manifest,
	// The manifest describes a snapshot that still exists, so everything in
	// it is known to be in the store.
	manifest_live: bool,
	// The last full snapshot, used for files that cannot be read now.
	previous:      ^Snapshot,
	save:          bool,
	// Only some paths were looked at.
	partial:       bool,
	use_gitignore: bool,
	started:       i64,
	file_count:    int,
	total_bytes:   i64,
}

scan_workspace :: proc(store: ^Store, config: Config, save: bool, only: []string = nil, extra: []string = nil) -> (scan: ^Scan, err: Error) {
	scan = new(Scan)
	scan.store = store
	scan.config = config
	scan.save = save
	scan.partial = only != nil
	scan.started = time.now()._nsec
	scan.manifest = load_manifest(store)
	scan.root = new(Folder)
	#reverse for &snapshot in store.snapshots {
		if !snapshot.is_selective {
			scan.previous = &snapshot
			break
		}
	}

	scan.root.rules = parse_rules(nil, "", BUILT_IN_RULES)
	own_rules, _, own_err := fs_read(join_path(store.workspace, ".snapshotignore"))
	if own_err == .None {
		scan.root.rules = parse_rules(scan.root.rules, "", string(own_rules))
	} else if own_err != .Not_Found {
		return nil, errorf("Cannot read .snapshotignore: %s", fs_error_text(own_err))
	}
	scan.use_gitignore = own_err == .Not_Found

	if len(scan.manifest.folders) > 0 && len(store.damaged) == 0 {
		root_hash := scan.manifest.folders[0].hash
		for snapshot in store.snapshots {
			scan.manifest_live ||= snapshot.root == root_hash
		}
	}
	if only == nil {
		if len(scan.manifest.folders) > 0 {
			scan.root.saved = &scan.manifest.folders[0]
		}
		scan_folders(scan, scan.root)
		if scan.root.err != .None {
			return nil, errorf("Cannot read the workspace %s: %s", store.workspace, fs_error_text(scan.root.err))
		}
	}
	for path in only {
		add_path(scan, path)
	}
	for path in extra {
		add_path(scan, path)
	}
	append(&scan.folders, scan.root)
	for i := 0; i < len(scan.folders); i += 1 {
		folder := scan.folders[i]
		settle_problems(scan, folder)
		for item in folder.items {
			if item.child != nil && !item.gone {
				append(&scan.folders, item.child)
			}
		}
	}
	hash_files(scan)
	hash_folders(scan)
	if save && store.writer.err != nil {
		return nil, store.writer.err
	}
	return scan, nil
}

scan_folders :: proc(scan: ^Scan, top: ^Folder) {
	threads := clamp(os.get_processor_core_count(), 1, 8)
	run_tree([]^Folder{top}, scan, threads, scan_folder)
}

// How the command line reaches a running VS Code. It has a key, and is only
// good for as long as that VS Code runs.
CONNECTION_FILE :: ".vscode/codelapse-connection.json"

// Git's own data, snapshot stores and the connection file are never part of a
// snapshot.
is_never_saved :: proc(scan: ^Scan, folder, name: string) -> bool {
	if is_git_name(name) || name == ".snapshots" {
		return true
	}
	path := join_path(folder, name, context.temp_allocator)
	if path == CONNECTION_FILE {
		return true
	}
	location := scan.config.location
	return strings.equal_fold(path, location) if scan.store.case_insensitive else path == location
}

read_rules :: proc(scan: ^Scan, folder: ^Folder) -> Fs_Error {
	if !scan.use_gitignore {
		return .None
	}
	path := join_path(folder.path, ".gitignore", context.temp_allocator)
	text, _, err := fs_read(join_path(scan.store.workspace, path, context.temp_allocator))
	if err == .Not_Found || err == .Is_Link {
		return .None
	}
	// Guessing here could save secrets the file was meant to keep out.
	if err == .None {
		folder.rules = parse_rules(folder.rules, folder.path, string(text))
	}
	return err
}

// Runs on several threads, each with its own folders. The saved list and the
// one read now are both sorted, so they are compared side by side.
scan_folder :: proc(scan: ^Scan, folder: ^Folder, found: ^[dynamic]^Folder) {
	entries, err := fs_list(join_path(scan.store.workspace, folder.path, context.temp_allocator))
	if err != .None {
		folder.err = err
		return
	}
	slice.sort_by(entries[:], proc(a, b: Dir_Entry) -> bool {return a.name < b.name})
	for entry in entries {
		if entry.name == ".gitignore" && entry.stat.kind == .File {
			if folder.err = read_rules(scan, folder); folder.err != .None {
				return
			}
		}
	}
	saved := saved_items(scan.manifest, folder.saved)
	at, same := 0, 0
	reserve(&folder.items, len(entries))
	for entry in entries {
		if entry.err == .Not_Found || is_never_saved(scan, folder.path, entry.name) {
			continue
		}
		is_dir := entry.stat.kind == .Dir
		if is_ignored(folder.rules, folder.path, entry.name, is_dir, scan.store.case_insensitive) {
			continue
		}
		if !valid_name(entry.name) {
			append(&folder.problems, Problem{entry.name, "the name is not valid text", false})
			continue
		}
		if entry.err != .None {
			append(&folder.problems, Problem{entry.name, fs_error_text(entry.err), true})
			continue
		}
		for at < len(saved) && saved_name(scan.manifest, saved[at]) < entry.name {
			at += 1
		}
		before: ^Saved_Item
		if at < len(saved) && saved_name(scan.manifest, saved[at]) == entry.name {
			before = &saved[at]
		}
		if is_dir {
			child := new(Folder)
			child.path = join_path(folder.path, entry.name)
			child.rules = folder.rules
			child.parent = folder
			child.index = len(folder.items)
			if before != nil && before.kind == .Dir && before.folder != NO_FOLDER {
				child.saved = &scan.manifest.folders[before.folder]
				same += 1
			}
			append(&folder.items, Item{name = entry.name, kind = .Dir, child = child})
			append(found, child)
		} else if item, ok := new_item(scan, folder, entry.name, entry.stat, scan.config.max_file_bytes); ok {
			if before != nil && matches_saved(before, item) {
				item.hash = before.hash
				item.known = true
				item.settled = true
				same += 1
			}
			append(&folder.items, item)
		}
	}
	folder.unchanged = folder.saved != nil && len(folder.problems) == 0 && same == len(saved) && same == len(folder.items)
}

new_item :: proc(scan: ^Scan, folder: ^Folder, name: string, stat: Stat, max_bytes: i64) -> (item: Item, ok: bool) {
	item = {
		name = name,
		stat = stat,
		size = stat.size,
	}
	#partial switch stat.kind {
	case .File:
		if max_bytes > 0 && stat.size > max_bytes {
			append(&folder.problems, Problem{name, "the file is larger than the size limit", false})
			return
		}
		item.kind = .Exec if stat.exec else .File
	case .Link:
		if ODIN_OS == .Windows {
			append(&folder.problems, Problem{name, "links are not saved on Windows", true})
			return
		}
		item.kind = .Link
	case:
		append(&folder.problems, Problem{name, "not a regular file", false})
		return
	}
	return item, true
}

// Lists what could not be read as skipped and, where possible, keeps what the
// last full snapshot had there, so that "could not read" never looks like
// "deleted".
settle_problems :: proc(scan: ^Scan, folder: ^Folder) {
	for &item in folder.items {
		if item.child == nil || item.child.err == .None {
			continue
		}
		item.gone = true
		if item.child.err != .Not_Found {
			append(&folder.problems, Problem{item.name, fs_error_text(item.child.err), true})
		}
	}
	for problem in folder.problems {
		keep_last_version(scan, folder, problem)
	}
}

keep_last_version :: proc(scan: ^Scan, folder: ^Folder, problem: Problem) {
	path := join_path(folder.path, problem.name)
	skipped := Skipped {
		path   = path,
		reason = problem.reason,
	}
	if problem.keep && scan.save && scan.previous != nil {
		if entry, found := find_entry(scan.store, scan.previous.root, path); found {
			append(&folder.items, Item{name = problem.name, kind = entry.kind, hash = entry.hash, size = entry.size, known = true})
			skipped.kept = true
		}
	}
	folder.unchanged = false
	append(&scan.skipped, skipped)
}

// Adds one path that was asked for by name, even if it is ignored.
add_path :: proc(scan: ^Scan, path: string) {
	skip :: proc(scan: ^Scan, path, reason: string) {
		append(&scan.skipped, Skipped{path = path, reason = reason})
	}
	folder := scan.root
	if scan.partial && folder.path == "" && len(folder.items) == 0 {
		if err := read_rules(scan, folder); err != .None {
			skip(scan, path, fs_error_text(err))
			return
		}
	}
	rest := path
	parts: for name in strings.split_iterator(&rest, "/") {
		is_last := rest == ""
		here := join_path(folder.path, name)
		if is_never_saved(scan, folder.path, name) {
			skip(scan, path, "belongs to git or CodeLapse")
			return
		}
		for item in folder.items {
			if item.name == name {
				if is_last || item.child == nil {
					return
				}
				folder = item.child
				continue parts
			}
		}
		stat, err := fs_lstat(join_path(scan.store.workspace, here))
		if err != .None {
			skip(scan, path, fs_error_text(err))
			return
		}
		folder.unchanged = false
		if stat.kind != .Dir {
			if !is_last {
				skip(scan, path, "is inside a link or file")
			} else if item, ok := new_item(scan, folder, name, stat, 0); ok {
				append(&folder.items, item)
			}
			return
		}
		child := new(Folder)
		child.path = here
		child.rules = folder.rules
		child.parent = folder
		child.index = len(folder.items)
		append(&folder.items, Item{name = name, kind = .Dir, child = child})
		if is_last {
			scan_folders(scan, child)
		} else {
			child.err = read_rules(scan, child)
		}
		folder = child
	}
}

hash_files :: proc(scan: ^Scan) {
	Work :: struct {
		folder: ^Folder,
		index:  int,
		err:    Fs_Error,
	}
	work := make([dynamic]Work)
	for folder in scan.folders {
		if folder.unchanged && (!scan.save || scan.manifest_live) {
			continue
		}
		for item, i in folder.items {
			in_store := !scan.save || scan.manifest_live || has_object(scan.store, item.hash)
			if item.kind != .Dir && !item.gone && !(item.known && in_store) {
				append(&work, Work{folder, i, .None})
			}
		}
	}
	Job :: struct {
		scan: ^Scan,
		work: []Work,
	}
	run_parallel(len(work), Job{scan, work[:]}, proc(job: Job, i: int) {
		work := &job.work[i]
		work.err = hash_file(job.scan, work.folder.path, &work.folder.items[work.index])
	})
	for entry in work {
		item := &entry.folder.items[entry.index]
		if entry.err != .None {
			item.gone = true
			keep_last_version(scan, entry.folder, {item.name, fs_error_text(entry.err), true})
		}
	}
}

hash_file :: proc(scan: ^Scan, folder: string, item: ^Item) -> Fs_Error {
	put :: proc(scan: ^Scan, data: []u8) -> Hash {
		return put_object(scan.store, data) if scan.save else sha256(data)
	}
	path := join_path(join_path(scan.store.workspace, folder, context.temp_allocator), item.name, context.temp_allocator)
	if item.kind == .Link {
		target, err := fs_read_link(path)
		if err == .Not_Found {
			item.gone = true
			return .None
		}
		item.hash = put(scan, transmute([]u8)target)
		item.size = i64(len(target))
		item.settled = true
		return err
	}
	for attempt in 0 ..< 3 {
		data, stat, err := fs_read(path)
		if err == .Not_Found {
			item.gone = true
			return .None
		}
		if err != .None {
			return err
		}
		item.settled = same_file_state(item.stat, stat)
		item.stat = stat
		if item.settled || attempt == 2 {
			item.hash = put(scan, data)
			item.kind = .Exec if stat.exec else .File
			item.size = i64(len(data))
		}
		delete(data)
		if item.settled {
			break
		}
	}
	return .None
}

// Works out the hash of every folder from the bottom up. Folders without any
// files in them are left out, as in git.
hash_folders :: proc(scan: ^Scan) {
	#reverse for folder in scan.folders {
		for item in folder.items {
			if item.child != nil && !item.child.unchanged {
				folder.unchanged = false
			}
			if item.child == nil && !item.gone {
				if item.kind == .Dir {
					kept, _ := flatten_tree(scan.store, item.hash)
					for _, entry in kept {
						scan.file_count += 1
						scan.total_bytes += entry.size
					}
				} else {
					scan.file_count += 1
					scan.total_bytes += item.size
				}
			}
		}
		if folder.unchanged && (!scan.save || scan.manifest_live) {
			folder.hash = folder.saved.hash
		} else {
			entries := make([dynamic]Tree_Entry, 0, len(folder.items))
			for item in folder.items {
				if !item.gone {
					append(&entries, Tree_Entry{item.name, item.kind, item.hash, item.size})
				}
			}
			if len(entries) > 0 || folder.parent == nil {
				slice.sort_by(entries[:], proc(a, b: Tree_Entry) -> bool {return a.name < b.name})
				data := encode_tree(entries[:])
				// Listings are mostly hashes, which do not get smaller.
				folder.hash = put_object(scan.store, data, pack = false) if scan.save else sha256(data)
			}
		}
		if folder.parent != nil {
			item := &folder.parent.items[folder.index]
			item.hash = folder.hash
			item.gone ||= folder.hash == {}
		}
	}
}
