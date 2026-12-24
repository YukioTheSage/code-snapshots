package codelapse

import "core:fmt"
import vmem "core:mem/virtual"
import "core:slice"
import "core:strconv"
import "core:strings"

// Moves snapshots made by older versions into the store. They are folders next
// to it, .snapshots/snapshot-*/snapshot.json, in which a file is given in full,
// as a difference from an earlier snapshot, or as "the same as in" one.
//
// Every record is read once, oldest first. By then the files of the snapshots
// it builds on are known by hash, so "the same" is a lookup and a difference
// is applied once, however long the chain behind it is. The old folders are
// never changed. store/imported names the ones that are done with, so opening
// the store costs one directory listing from then on.

Old_State :: enum {
	Listed,
	Read,
	Working,
	Ready,
	// The record is not a usable snapshot and never will be.
	Damaged,
	// It could not be read this time.
	Unreadable,
}

Old_Record :: struct {
	// The name in store/imported.
	name:    string,
	path:    string,
	stat:    Stat,
	state:   Old_State,
	reason:  string,
	data:    Snapshot,
	entries: []Old_Entry,
	files:   Old_Files,
	// Holds the text of the record until its files are in the store.
	arena:   vmem.Arena,
}

Old_Files :: struct {
	files:   File_Map,
	// What the older version read where that is something else: a few texts
	// it got wrong, and the last content of files that were deleted. Whatever
	// builds on this snapshot builds on what was read.
	misread: File_Map,
}

Old_Entry :: struct {
	path:        string,
	base:        string,
	content:     string,
	has_content: bool,
	diff:        string,
	deleted:     bool,
	problem:     string,
	hash:        Hash,
	size:        i64,
	misread:     Tree_Entry,
}

Import :: struct {
	store:   ^Store,
	dir:     string,
	records: map[string]^Old_Record,
}

QUARANTINE :: "quarantine/"

// Old snapshots that are not in the store yet. Without any old ones this is
// a single listing of the snapshot folder.
list_old_snapshots :: proc(store: ^Store) -> (records: [dynamic]^Old_Record) {
	dir := parent_path(store.dir)
	done: map[string]string
	have_done := false
	is_new :: proc(store: ^Store, done: ^map[string]string, have_done: ^bool, name: string) -> bool {
		if !have_done^ {
			have_done^ = true
			text := read_text(store_path(store, "imported"))
			for line in strings.split_lines_iterator(&text) {
				tab := strings.index_byte(line, '\t')
				done[line[:tab] if tab >= 0 else line] = line[tab + 1:] if tab >= 0 else ""
			}
		}
		state, found := done[name]
		if !found || state == "" {
			return !found
		}
		// Damaged when last seen. Look again only if it was repaired.
		stat, err := fs_lstat(old_path(parent_path(store.dir), name))
		return err == .None && state != old_file_state(stat)
	}
	entries, _ := fs_list(dir)
	for entry in entries {
		if entry.stat.kind != .Dir {
			continue
		}
		if strings.has_prefix(entry.name, "snapshot-") && is_old_id(entry.name) {
			if is_new(store, &done, &have_done, entry.name) {
				append(&records, new_clone(Old_Record{name = entry.name, path = old_path(dir, entry.name)}))
			}
		} else if entry.name == "quarantine" {
			// Older versions moved records here that they could not read,
			// also for being larger than 10 MB.
			moved, _ := fs_list(join_path(dir, entry.name))
			for item in moved {
				name := strings.concatenate({QUARANTINE, item.name})
				if is_old_id(item.name) && strings.has_prefix(item.name, "snapshot") && is_new(store, &done, &have_done, name) {
					append(&records, new_clone(Old_Record{name = name, path = old_path(dir, name)}))
				}
			}
		}
	}
	return
}

old_path :: proc(dir, name: string) -> string {
	path := join_path(dir, name)
	if stat, _ := fs_lstat(path); stat.kind == .File {
		return path
	}
	return join_path(path, "snapshot.json")
}

old_file_state :: proc(stat: Stat) -> string {
	return fmt.aprintf("%d %d", stat.size, stat.mtime)
}

is_old_id :: proc(text: string) -> bool {
	for c in transmute([]u8)text {
		switch c {
		case 'a' ..= 'z', 'A' ..= 'Z', '0' ..= '9', '.', '_', '-':
		case:
			return false
		}
	}
	return text != "" && text != "." && text != ".."
}

import_old_snapshots :: proc(store: ^Store, found: []^Old_Record) -> Error {
	im := Import {
		store = store,
		dir   = parent_path(store.dir),
	}
	have: map[string]struct{}
	for snapshot in store.snapshots {
		have[snapshot.id] = {}
	}

	// The records in quarantine do not say whose they are until they are read.
	order := make([dynamic]^Old_Record)
	for record in found {
		if !strings.has_prefix(record.name, QUARANTINE) && record.name not_in have {
			im.records[record.name] = record
			append(&order, record)
		}
	}
	for record in found {
		if strings.has_prefix(record.name, QUARANTINE) {
			read_old_record(record)
			id := record.data.id
			if record.state == .Read && id not_in have && id not_in im.records {
				im.records[id] = record
				append(&order, record)
			}
		}
	}

	index, _ := json_parse(read_text(join_path(im.dir, "index.json")))
	sort_old_records(order[:], index)

	AHEAD :: 8
	sequence := store.current.sequence
	for snapshot in store.snapshots {
		sequence = max(sequence, snapshot.sequence)
	}
	moved := make([dynamic]^Old_Record)
	for record, i in order {
		if i % AHEAD == 0 {
			run_parallel(min(AHEAD, len(order) - i), order[i:], proc(order: []^Old_Record, i: int) {
				read_old_record(order[i])
			}, 1)
		}
		resolve_old_record(&im, record)
		if store.writer.err != nil {
			return store.writer.err
		}
		if record.state == .Ready {
			sequence += 1
			record.data.sequence = sequence
			finish_old_record(store, record)
			append(&moved, record)
		}
	}
	finish_writer(store) or_return
	for record in moved {
		save_record(store, record.data) or_return
		append(&store.snapshots, record.data)
	}
	if store.current.id == "" {
		if id := old_current(index); id != "" {
			for snapshot in store.snapshots {
				if snapshot.id == id {
					set_current(store, {snapshot.id, snapshot.sequence}) or_return
				}
			}
		}
	}
	note_imported(store, found) or_return
	if len(moved) > 0 {
		warn("Moved %d snapshots made by an older version into the new store. The old files were not changed.", len(moved))
	}
	return nil
}

// Remembers what need not be looked at again. A snapshot that is deleted later
// stays in the list, so it does not come back.
note_imported :: proc(store: ^Store, found: []^Old_Record) -> Error {
	path := store_path(store, "imported")
	list := strings.builder_make()
	again: map[string]struct{}
	for record in found {
		again[record.name] = {}
	}
	old, _, _ := fs_read(path)
	text := string(old)
	for line in strings.split_lines_iterator(&text) {
		tab := strings.index_byte(line, '\t')
		if name := line[:tab] if tab >= 0 else line; name != "" && name not_in again {
			fmt.sbprintln(&list, line)
		}
	}
	for record in found {
		#partial switch record.state {
		case .Unreadable:
			warn("Warning: the old snapshot %s could not be read and will be tried again: %s", record.name, record.reason)
		case .Damaged:
			warn("Warning: the old snapshot %s is damaged and was left out: %s", record.name, record.reason)
			fmt.sbprintf(&list, "%s\t%s\n", record.name, old_file_state(record.stat))
		case:
			fmt.sbprintln(&list, record.name)
		}
	}
	if err := write_file_safely(path, list.buf[:], store_path(store, "tmp")); err != .None {
		return errorf("Cannot write %s: %s", path, fs_error_text(err))
	}
	return nil
}

// The order of the old index, which is the order of creation. Snapshots that
// are missing from it go where their time puts them.
sort_old_records :: proc(records: []^Old_Record, index: Json_Value) {
	place: map[string]int
	list, _ := json_get(index, "snapshots")
	for item, i in list.items {
		place[json_get_text(item, "id")] = i
	}
	Key :: struct {
		record: ^Old_Record,
		time:   i64,
		place:  int,
	}
	listed, others: [dynamic]Key
	for record in records {
		id := record.data.id if record.data.id != "" else record.name
		key := Key{record, record.data.timestamp, place[id] or_else -1}
		if key.time == 0 && key.place >= 0 {
			item, _ := json_get(list.items[key.place], "timestamp")
			key.time = i64(strconv.parse_f64(item.text) or_else 0)
		}
		if key.time == 0 {
			// snapshot-<time>-<random>
			rest := strings.trim_prefix(id, "snapshot-")
			end := strings.index_byte(rest, '-')
			key.time = strconv.parse_i64_of_base(rest[:end] if end >= 0 else rest, 10) or_else 0
		}
		append(&listed if key.place >= 0 else &others, key)
	}
	slice.sort_by(listed[:], proc(a, b: Key) -> bool {return a.place < b.place})
	slice.sort_by(others[:], proc(a, b: Key) -> bool {return a.time < b.time})
	next := 0
	for &slot in records {
		if len(others) > 0 && (next == len(listed) || others[0].time < listed[next].time) {
			slot = others[0].record
			ordered_remove(&others, 0)
		} else {
			slot = listed[next].record
			next += 1
		}
	}
}

// The extension names the current snapshot, with null for "none". The CLI only
// kept a position in the list.
old_current :: proc(index: Json_Value) -> string {
	if active, found := json_get(index, "activeSnapshotId"); found {
		return active.text
	}
	list, _ := json_get(index, "snapshots")
	at, _ := json_get(index, "currentIndex")
	if i, ok := strconv.parse_int(at.text, 10); ok && i >= 0 && i < len(list.items) {
		return json_get_text(list.items[i], "id")
	}
	return ""
}

// ---- Reading one record ----

read_old_record :: proc(record: ^Old_Record) {
	if record.state != .Listed {
		return
	}
	normal := context.allocator
	_ = vmem.arena_init_growing(&record.arena)
	context.allocator = vmem.arena_allocator(&record.arena)

	record.state = .Unreadable
	stat, err := fs_lstat(record.path)
	if err == .None && stat.kind != .File {
		record.reason = "it is not a regular file"
		return
	}
	data: []u8
	if err == .None {
		data, record.stat, err = fs_read(record.path)
	}
	if err != .None {
		record.reason = fs_error_text(err)
		return
	}
	record.state = .Damaged
	value, json_err := json_parse(string(data))
	if json_err != nil {
		record.reason = strings.clone(json_err.(string), normal)
		return
	}
	id := json_get_text(value, "id")
	files, _ := json_get(value, "files")
	if !is_old_id(id) || files.kind != .Object {
		record.reason = "it does not hold a snapshot"
		return
	}
	if !strings.has_prefix(record.name, QUARANTINE) && id != record.name {
		record.reason = "it holds another snapshot than its name says"
		return
	}
	record.data = read_old_details(value, id, normal)

	entries := make([dynamic]Old_Entry, 0, len(files.items))
	for name, i in files.names {
		append(&entries, read_old_entry(name, files.items[i]))
	}
	record.entries = entries[:]
	record.state = .Read
}

read_old_details :: proc(value: Json_Value, id: string, allocator := context.allocator) -> (s: Snapshot) {
	context.allocator = allocator
	text :: proc(value: Json_Value, name: string) -> string {
		return strings.clone(json_get_text(value, name))
	}
	list :: proc(value: Json_Value, name: string) -> []string {
		items := make([dynamic]string)
		given, _ := json_get(value, name)
		for item in given.items {
			if item.kind == .Text && item.text != "" {
				append(&items, strings.clone(item.text))
			}
		}
		return items[:]
	}
	flag :: proc(value: Json_Value, name: string) -> bool {
		given, _ := json_get(value, name)
		return given.kind == .True
	}
	timestamp, _ := json_get(value, "timestamp")
	s = {
		id             = strings.clone(id),
		timestamp      = i64(strconv.parse_f64(timestamp.text) or_else 0),
		description    = text(value, "description"),
		git_branch     = text(value, "gitBranch"),
		git_commit     = text(value, "gitCommitHash"),
		tags           = list(value, "tags"),
		notes          = text(value, "notes"),
		task_reference = text(value, "taskReference"),
		is_favorite    = flag(value, "isFavorite"),
		selected_files = list(value, "selectedFiles"),
		imported       = true,
	}
	for &path in s.selected_files {
		path, _ = strings.replace_all(path, "\\", "/")
	}
	// Selecting nothing meant everything.
	s.is_selective = flag(value, "isSelective") && len(s.selected_files) > 0
	return
}

// On Windows the paths were stored with backslashes.
read_old_entry :: proc(name: string, value: Json_Value) -> (entry: Old_Entry) {
	entry.path, _ = strings.replace_all(name, "\\", "/")
	parts := entry.path
	for part in strings.split_iterator(&parts, "/") {
		if !valid_name(part) || is_git_name(part) {
			entry.problem = "its path cannot be used on this computer"
		}
	}
	if entry.path == CONNECTION_FILE {
		entry.problem = "it was only good while that VS Code ran"
	}
	deleted, _ := json_get(value, "deleted")
	entry.deleted = deleted.kind == .True
	content, _ := json_get(value, "content")
	entry.content = content.text
	entry.has_content = content.kind == .Text
	entry.diff = json_get_text(value, "diff")
	entry.base = json_get_text(value, "baseSnapshotId")
	if binary, _ := json_get(value, "isBinary"); binary.kind == .True && !entry.has_content {
		entry.problem = "the older version did not save files that are not text"
	} else if entry.problem == "" && !entry.has_content && entry.base == "" {
		entry.problem = "the older version did not save its content"
	}
	return
}

// ---- Putting the files in the store ----

// The files of a snapshot that others build on, which may be in the store,
// about to be moved, or moved once and deleted since.
old_files :: proc(im: ^Import, id: string) -> (files: Old_Files) {
	record, listed := im.records[id]
	if !listed {
		for snapshot in im.store.snapshots {
			if snapshot.id == id && !snapshot.misread {
				files.files, _ = flatten_tree(im.store, snapshot.root)
				return
			}
		}
		if !is_old_id(id) {
			return
		}
		record = new_clone(Old_Record{name = strings.clone(id), path = old_path(im.dir, id)})
		im.records[record.name] = record
	}
	resolve_old_record(im, record)
	return record.files
}

resolve_old_record :: proc(im: ^Import, record: ^Old_Record) {
	read_old_record(record)
	if record.state != .Read {
		return
	}
	// A snapshot that builds on itself finds no files here.
	record.state = .Working
	Work :: struct {
		store:   ^Store,
		entries: []Old_Entry,
		bases:   map[string]Old_Files,
	}
	work := Work {
		store   = im.store,
		entries = record.entries,
	}
	for &entry in record.entries {
		if entry.problem != "" || entry.has_content {
			continue
		}
		if entry.base not_in work.bases {
			work.bases[entry.base] = old_files(im, entry.base)
		}
	}
	run_parallel(len(record.entries), &work, proc(work: ^Work, i: int) {
		entry := &work.entries[i]
		if entry.problem != "" {
			return
		}
		if entry.has_content {
			entry.hash = put_object(work.store, transmute([]u8)entry.content)
			entry.size = i64(len(entry.content))
			return
		}
		files := work.bases[entry.base]
		base, found := files.misread[entry.path]
		if !found {
			base, found = files.files[entry.path]
		}
		if !found {
			entry.problem = "the older snapshot it builds on is missing"
			return
		}
		entry.hash, entry.size = base.hash, base.size
		if entry.diff != "" {
			apply_old_diff(work.store, entry)
		}
	})

	skipped := make([dynamic]Skipped)
	reserve(&record.files.files, len(record.entries))
	for entry in record.entries {
		if entry.problem != "" {
			if !entry.deleted {
				append(&skipped, Skipped{path = strings.clone(entry.path), reason = entry.problem})
			}
		} else if entry.deleted {
			record.files.misread[strings.clone(entry.path)] = {
				kind = .File,
				hash = entry.hash,
				size = entry.size,
			}
			record.data.misread = true
		} else {
			path := strings.clone(entry.path)
			record.files.files[path] = {
				kind = .File,
				hash = entry.hash,
				size = entry.size,
			}
			if entry.misread.kind != .None {
				record.files.misread[path] = entry.misread
				record.data.misread = true
			}
		}
	}
	record.data.skipped = skipped[:]
	record.entries = nil
	vmem.arena_destroy(&record.arena)
	record.state = .Ready
}

apply_old_diff :: proc(store: ^Store, entry: ^Old_Entry) {
	context.allocator = context.temp_allocator
	data, err := get_object(store, entry.hash)
	if err != nil {
		entry.problem = "the older snapshot it builds on is damaged"
		return
	}
	old := string(data)
	text, ok := apply_patch(old, entry.diff)
	if !ok || may_be_misread(old, entry.diff) {
		before, before_ok := apply_patch_as_before(old, entry.diff)
		if !ok {
			text, ok = before, before_ok
		} else if before_ok && before != text {
			entry.misread = {
				kind = .File,
				hash = put_object(store, transmute([]u8)before),
				size = i64(len(before)),
			}
		}
	}
	if !ok {
		entry.problem = "its stored difference does not fit"
		return
	}
	entry.hash = put_object(store, transmute([]u8)text)
	entry.size = i64(len(text))
}

// Builds the folder listings.
finish_old_record :: proc(store: ^Store, record: ^Old_Record) {
	Node :: struct {
		files:   map[string]Tree_Entry,
		folders: map[string]^Node,
	}
	put_node :: proc(store: ^Store, node: ^Node) -> Hash {
		entries := make([dynamic]Tree_Entry, 0, len(node.files) + len(node.folders))
		defer delete(entries)
		for name, file in node.files {
			append(&entries, Tree_Entry{name, file.kind, file.hash, file.size})
		}
		for name, folder in node.folders {
			append(&entries, Tree_Entry{name = name, kind = .Dir, hash = put_node(store, folder)})
		}
		slice.sort_by(entries[:], proc(a, b: Tree_Entry) -> bool {return a.name < b.name})
		data := encode_tree(entries[:])
		defer delete(data)
		return put_object(store, data, pack = false)
	}
	arena: vmem.Arena
	_ = vmem.arena_init_growing(&arena)
	defer vmem.arena_destroy(&arena)
	s := &record.data
	{
		context.allocator = vmem.arena_allocator(&arena)
		root := new(Node)
		for path, file in record.files.files {
			node := root
			folder := parent_path(path)
			for part in strings.split_iterator(&folder, "/") {
				next, found := node.folders[part]
				if !found {
					next = new(Node)
					node.folders[part] = next
				}
				node = next
			}
			node.files[base_name(path)] = file
			s.file_count += 1
			s.total_bytes += file.size
		}
		s.root = put_node(store, root)
	}
	s.root_hex = hex_text(s.root[:])
}
