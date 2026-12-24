package codelapse

import "core:encoding/json"
import "core:fmt"
import "core:os"
import "core:slice"
import "core:strings"
import "core:time"

Snapshot :: struct {
	id:             string `json:"id"`,
	// Order of creation. Clocks can go backwards; this cannot.
	sequence:       i64 `json:"sequence"`,
	timestamp:      i64 `json:"timestamp"`,
	description:    string `json:"description"`,
	git_branch:     string `json:"gitBranch,omitempty"`,
	git_commit:     string `json:"gitCommitHash,omitempty"`,
	tags:           []string `json:"tags"`,
	notes:          string `json:"notes,omitempty"`,
	task_reference: string `json:"taskReference,omitempty"`,
	is_favorite:    bool `json:"isFavorite"`,
	is_selective:   bool `json:"isSelective"`,
	selected_files: []string `json:"selectedFiles"`,
	root_hex:       string `json:"root"`,
	file_count:     int `json:"fileCount"`,
	total_bytes:    i64 `json:"totalBytes"`,
	skipped:        []Skipped `json:"skipped"`,
	// Made by an older version, which left files out without saying so and
	// did not record which files are programs.
	imported:       bool `json:"imported,omitempty"`,
	// Older snapshots may build on something else than what is in this one.
	// See Old_Files.
	misread:        bool `json:"misread,omitempty"`,
	root:           Hash `json:"-"`,
}

// The sequence keeps next/previous working after that snapshot is deleted.
Current :: struct {
	id:       string `json:"id"`,
	sequence: i64 `json:"sequence"`,
}

Create_Options :: struct {
	description:    string,
	tags:           []string,
	notes:          string,
	task_reference: string,
	is_favorite:    bool,
	selected_files: []string,
	is_selective:   bool,
	// Ignored files that a restore is about to replace.
	extra:          []string,
	// Never removed by the cleanup that follows.
	protect:        string,
	// Make none when the newest snapshots already hold all of this.
	if_changed:     bool,
}

load_snapshots :: proc(store: ^Store) -> Error {
	clear(&store.snapshots)
	dir := store_path(store, "snapshots")
	entries, err := fs_list(dir)
	if err != .None && err != .Not_Found {
		return errorf("Cannot read %s: %s", dir, fs_error_text(err))
	}
	for entry in entries {
		if !strings.has_suffix(entry.name, ".json") {
			continue
		}
		path := join_path(dir, entry.name)
		data, _, read_err := fs_read(path)
		snapshot: Snapshot
		good := read_err == .None && json.unmarshal(data, &snapshot, .JSON) == nil
		if good {
			snapshot.root, good = hash_from_hex(snapshot.root_hex)
		}
		if !good || strings.concatenate({snapshot.id, ".json"}) != entry.name {
			append(&store.damaged, path)
			continue
		}
		append(&store.snapshots, snapshot)
	}
	slice.sort_by(store.snapshots[:], proc(a, b: Snapshot) -> bool {
		return a.sequence < b.sequence || (a.sequence == b.sequence && a.id < b.id)
	})
	for path in store.damaged {
		warn("Warning: %s is damaged and was left out", path)
	}
	store.current = {}
	if data, _, read_err := fs_read(store_path(store, "current")); read_err == .None {
		if json.unmarshal(data, &store.current, .JSON) != nil {
			store.current = {}
		}
	}
	return nil
}

save_record :: proc(store: ^Store, snapshot: Snapshot) -> Error {
	data, err := json.marshal(snapshot)
	if err != nil {
		return errorf("Cannot save the snapshot: %v", err)
	}
	path := fmt.aprintf("%s/snapshots/%s.json", store.dir, snapshot.id)
	if fs_err := write_file_safely(path, data, store_path(store, "tmp")); fs_err != .None {
		return errorf("Cannot save the snapshot: %s", fs_error_text(fs_err))
	}
	return nil
}

set_current :: proc(store: ^Store, current: Current) -> Error {
	data, _ := json.marshal(current)
	if err := write_file_safely(store_path(store, "current"), data, store_path(store, "tmp")); err != .None {
		return errorf("Cannot save the current position: %s", fs_error_text(err))
	}
	store.current = current
	return nil
}

find_snapshot :: proc(store: ^Store, typed: string) -> (found: ^Snapshot, err: Error) {
	matches := 0
	for &snapshot in store.snapshots {
		if snapshot.id == typed {
			return &snapshot, nil
		}
		if typed != "" && strings.contains(snapshot.id, typed) {
			found = &snapshot
			matches += 1
		}
	}
	if matches > 1 {
		return nil, errorf("%q matches %d snapshots. Type more of the ID.", typed, matches)
	}
	if matches == 0 {
		return nil, errorf("Snapshot %s not found", typed)
	}
	return found, nil
}

create_snapshot :: proc(store: ^Store, config: Config, opts: Create_Options) -> (snapshot: Snapshot, err: Error) {
	only: []string
	if opts.is_selective {
		if len(opts.selected_files) == 0 {
			return {}, "A selective snapshot needs at least one file. Name them with --files a.txt,b.txt"
		}
		only = opts.selected_files
	}
	scan := scan_workspace(store, config, true, only, opts.extra) or_return

	bytes: [4]u8
	random_bytes(bytes[:])
	now := time.to_unix_nanoseconds(time.now()) / 1_000_000
	snapshot = {
		id             = fmt.aprintf("snapshot-%d-%s", now, hex_text(bytes[:])),
		timestamp      = now,
		description    = opts.description,
		tags           = slice.clone(opts.tags),
		notes          = opts.notes,
		task_reference = opts.task_reference,
		is_favorite    = opts.is_favorite,
		is_selective   = opts.is_selective,
		selected_files = slice.clone(opts.selected_files),
	}
	for other in store.snapshots {
		snapshot.sequence = max(snapshot.sequence, other.sequence)
	}
	snapshot.sequence = max(snapshot.sequence, store.current.sequence) + 1
	if config.add_commit_info {
		snapshot.git_branch, snapshot.git_commit = read_git_head(store.workspace)
	}
	snapshot.root = scan.root.hash
	snapshot.file_count, snapshot.total_bytes = scan.file_count, scan.total_bytes
	snapshot.root_hex = hex_text(snapshot.root[:])
	snapshot.skipped = scan.skipped[:]
	if opts.is_selective && snapshot.file_count == 0 {
		return {}, errorf("None of the selected files could be saved: %s", scan.skipped[0].path if len(scan.skipped) > 0 else "nothing there")
	}
	if opts.if_changed && is_saved_already(store, snapshot) {
		discard_writer(store)
		save_manifest(scan)
		return {}, nil
	}
	finish_writer(store) or_return
	save_record(store, snapshot) or_return
	append(&store.snapshots, snapshot)

	// The snapshot is safe from here on, so what follows can only warn.
	if current_err := set_current(store, {snapshot.id, snapshot.sequence}); current_err != nil {
		warn("Warning: %s", current_err.(string))
	}
	save_manifest(scan)
	if prune_err := prune_snapshots(store, config, snapshot.id, opts.protect); prune_err != nil {
		warn("Warning: old snapshots were not cleaned up: %s", prune_err.(string))
	}
	return snapshot, nil
}

// The workspace is at the current snapshot, or else follows the newest one.
last_full_snapshot :: proc(store: ^Store) -> (last: ^Snapshot) {
	for &other in store.snapshots {
		if !other.is_selective && (last == nil || last.id != store.current.id) {
			last = &other
		}
	}
	return
}

// A selection is compared with the newest snapshot that covers each file.
is_saved_already :: proc(store: ^Store, snapshot: Snapshot) -> bool {
	if !snapshot.is_selective {
		last := last_full_snapshot(store)
		return last != nil && last.root == snapshot.root
	}
	files, err := flatten_tree(store, snapshot.root)
	if err != nil {
		return false
	}
	selected: for path in snapshot.selected_files {
		#reverse for &other in store.snapshots {
			if covers(&other, path) {
				old, _ := find_entry(store, other.root, path)
				new, _ := find_entry(store, snapshot.root, path)
				if old.hash != new.hash || old.kind != new.kind {
					return false
				}
				continue selected
			}
		}
		return false
	}
	return len(files) > 0
}

delete_record :: proc(store: ^Store, id: string) -> Error {
	path := fmt.aprintf("%s/snapshots/%s.json", store.dir, id)
	if err := fs_remove(path); err != .None {
		return errorf("Cannot delete snapshot %s: %s", id, fs_error_text(err))
	}
	fs_sync_dir(store_path(store, "snapshots"))
	crash_point()
	for snapshot, i in store.snapshots {
		if snapshot.id == id {
			ordered_remove(&store.snapshots, i)
			break
		}
	}
	return nil
}

prune_snapshots :: proc(store: ^Store, config: Config, created, protect: string) -> Error {
	oldest :: proc(store: ^Store, created, protect: string) -> (id: string, ok: bool) {
		for snapshot in store.snapshots {
			if !snapshot.is_favorite && snapshot.id != created && snapshot.id != protect {
				return snapshot.id, true
			}
		}
		return "", false
	}
	removed := false
	for len(store.snapshots) > config.max_snapshots {
		id := oldest(store, created, protect) or_break
		delete_record(store, id) or_return
		removed = true
	}
	if config.max_store_bytes > 0 && len(store.damaged) == 0 {
		for {
			live := reachable_objects(store) or_return
			total: i64
			for hash in live {
				location, _ := find_object(store, hash)
				total += i64(location.entry.stored)
			}
			if total <= config.max_store_bytes {
				break
			}
			id := oldest(store, created, protect) or_break
			delete_record(store, id) or_return
			removed = true
		}
	}
	// At the limit every new snapshot removes one. Finding what is unused
	// means reading every listing, so that is done now and then.
	if removed && (config.max_store_bytes > 0 || store.snapshots[len(store.snapshots) - 1].sequence % 8 == 0) {
		return collect_garbage(store)
	}
	return nil
}

reachable_objects :: proc(store: ^Store) -> (live: map[Hash]struct{}, err: Error) {
	mark :: proc(store: ^Store, hash: Hash, live: ^map[Hash]struct{}) -> Error {
		if hash in live {
			return nil
		}
		live[hash] = {}
		entries := read_tree(store, hash) or_return
		for entry in entries {
			if entry.kind == .Dir {
				mark(store, entry.hash, live) or_return
			} else {
				live[entry.hash] = {}
			}
		}
		return nil
	}
	for snapshot in store.snapshots {
		mark(store, snapshot.root, &live) or_return
	}
	return live, nil
}

// Frees content no snapshot uses. New packs are complete before old ones go,
// so stopping at any point loses nothing.
collect_garbage :: proc(store: ^Store) -> Error {
	if len(store.damaged) > 0 {
		return errorf("%s is damaged, so nothing was removed", store.damaged[0])
	}
	live := reachable_objects(store) or_return
	live_bytes := make([]i64, len(store.packs))
	for hash in live {
		location, found := find_object(store, hash)
		if !found {
			hash := hash
			return errorf("Stored content %s is missing, so nothing was removed", hex_text(hash[:6]))
		}
		live_bytes[location.pack] += i64(location.entry.stored) + size_of(Pack_Entry)
	}
	SMALL :: 1 << 20
	MANY_PACKS :: 50
	merge_small := len(store.packs) > MANY_PACKS
	old_paths := make([dynamic]string)
	for pack, i in store.packs {
		rewrite := live_bytes[i] * 2 < pack.size || (merge_small && pack.size < SMALL)
		if !rewrite {
			continue
		}
		append(&old_paths, pack.path)
		for entry in pack.entries {
			location, _ := find_object(store, entry.hash)
			if entry.hash not_in live || location.pack != i {
				continue
			}
			stored := make([]u8, int(entry.stored))
			defer delete(stored)
			if !read_exactly(pack.file, stored, i64(entry.offset)) {
				return errorf("%s could not be read, so nothing was removed", pack.path)
			}
			write_stored(store, entry.hash, stored, int(entry.raw), entry.codec)
		}
	}
	if len(old_paths) == 0 {
		return nil
	}
	finish_writer(store) or_return
	for pack in store.packs {
		os.close(pack.file)
	}
	clear(&store.packs)
	for path in old_paths {
		crash_point()
		fs_remove(path)
	}
	fs_sync_dir(store_path(store, "packs"))
	return load_packs(store)
}

covers :: proc(snapshot: ^Snapshot, path: string) -> bool {
	if !snapshot.is_selective {
		return true
	}
	for selected in snapshot.selected_files {
		if is_under(path, selected) {
			return true
		}
	}
	return false
}

Comparison :: struct {
	added:     [dynamic]string,
	deleted:   [dynamic]string,
	modified:  [dynamic]string,
	identical: int,
	from, to:  File_Map,
}

// A selective snapshot says nothing about files outside its selection, so
// only the files both sides cover are compared.
compare_snapshots :: proc(store: ^Store, a, b: ^Snapshot) -> (result: Comparison, err: Error) {
	result.from = flatten_tree(store, a.root) or_return
	result.to = flatten_tree(store, b.root) or_return
	for path, old in result.from {
		if !covers(b, path) {
			continue
		}
		if new, found := result.to[path]; !found {
			append(&result.deleted, path)
		} else if new.hash != old.hash || !same_kind(new.kind, old.kind, a.imported || b.imported) {
			append(&result.modified, path)
		} else {
			result.identical += 1
		}
	}
	for path in result.to {
		if path not_in result.from && covers(a, path) {
			append(&result.added, path)
		}
	}
	slice.sort(result.added[:])
	slice.sort(result.deleted[:])
	slice.sort(result.modified[:])
	return
}

// In an old snapshot a program looks like any other file.
same_kind :: proc(a, b: Kind, imported: bool) -> bool {
	return a == b || (imported && (a == .File || a == .Exec) && (b == .File || b == .Exec))
}

Broken_File :: struct {
	snapshot: string,
	// Empty when a folder cannot be read.
	path:     string,
	reason:   string,
	missing:  bool,
}

broken_text :: proc(file: Broken_File) -> string {
	if file.path == "" {
		return fmt.aprintf("%s: %s", file.snapshot, file.reason)
	}
	return fmt.aprintf("%s: %s: %s", file.snapshot, file.path, file.reason)
}

// Reads all content of these snapshots and checks it. What several of them
// share is read once.
check_snapshots :: proc(store: ^Store, snapshots: []Snapshot) -> (broken: [dynamic]Broken_File) {
	trees := make([]File_Map, len(snapshots))
	place: map[Hash]int
	hashes: [dynamic]Hash
	for snapshot, i in snapshots {
		err: Error
		trees[i], err = flatten_tree(store, snapshot.root)
		if err != nil {
			append(&broken, Broken_File{snapshot = snapshot.id, reason = err.(string)})
		}
		for _, entry in trees[i] {
			if entry.hash not_in place {
				place[entry.hash] = len(hashes)
				append(&hashes, entry.hash)
			}
		}
	}
	Work :: struct {
		store:   ^Store,
		hashes:  []Hash,
		reasons: []string,
	}
	work := Work{store, hashes[:], make([]string, len(hashes))}
	run_parallel(len(hashes), &work, proc(work: ^Work, i: int) {
		data, err := get_object(work.store, work.hashes[i])
		if err != nil {
			work.reasons[i] = err.(string)
		}
		delete(data)
	})
	for snapshot, i in snapshots {
		for path in sorted_paths(trees[i]) {
			hash := trees[i][path].hash
			if reason := work.reasons[place[hash]]; reason != "" {
				_, found := find_object(store, hash)
				append(&broken, Broken_File{snapshot.id, path, reason, !found})
			}
		}
	}
	return
}
