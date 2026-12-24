package codelapse

import "base:runtime"
import "core:compress/deflate"
import "core:crypto/sha2"
import "core:fmt"
import "core:hash/xxhash"
import "core:mem"
import "core:os"
import "core:slice"
import "core:strconv"
import "core:strings"
import "core:sync"
import "core:time"

// The store keeps every distinct piece of content once, named by its SHA-256.
//
//   format               version of this layout
//   lock                 held while a command uses the store
//   packs/<n>.pack       file contents and folder listings; never changed
//   snapshots/<id>.json  one record per snapshot; there is no central index
//   current              the snapshot the workspace was last moved to
//   manifest             file states seen by the last save, only ever a speed-up
//   restore.journal      present only while a restore is under way
//   tmp/                 unfinished work, emptied by the next writer

Hash :: [32]u8

Kind :: enum u8 {
	None,
	File,
	Exec,
	Link,
	Dir,
}

Codec :: enum u8 {
	Raw,
	Deflate,
}

PACK_START :: "CLPACK01"
PACK_END :: "CLPEND01"
FORMAT :: "1"

Pack_Entry :: struct {
	hash:   Hash,
	offset: u64le,
	stored: u64le,
	raw:    u64le,
	codec:  Codec,
	_:      [7]u8,
}

Pack_Tail :: struct {
	table_offset: u64le,
	count:        u64le,
	table_check:  u64le,
	magic:        [8]u8,
}

#assert(size_of(Pack_Entry) == 64)
#assert(size_of(Pack_Tail) == 32)

Pack :: struct {
	number:  int,
	path:    string,
	size:    i64,
	file:    ^os.File,
	entries: []Pack_Entry,
}

Location :: struct {
	pack:  int,
	entry: Pack_Entry,
}

Pack_Writer :: struct {
	file:    ^os.File,
	path:    string,
	offset:  u64,
	entries: [dynamic]Pack_Entry,
	known:   map[Hash]Pack_Entry,
	err:     Error,
	mutex:   sync.Mutex,
}

Store :: struct {
	workspace:        string,
	dir:              string,
	exists:           bool,
	case_insensitive: bool,
	exclusive:        bool,
	lock:             Lock_File,
	locked:           bool,
	packs:            [dynamic]Pack,
	writer:           Pack_Writer,
	// Packs or records that cannot be read. Cleanup stays off while there
	// are any, because it can no longer tell what is still needed.
	damaged:          [dynamic]string,
	snapshots:        [dynamic]Snapshot,
	current:          Current,
}

Access :: enum {
	Read,
	Write,
}

store_path :: proc(store: ^Store, name: string) -> string {
	return join_path(store.dir, name)
}

open_store :: proc(workspace: string, config: Config, access: Access) -> (store: ^Store, err: Error) {
	store = new(Store)
	store.workspace = workspace
	outer := join_path(workspace, config.location)
	store.dir = join_path(outer, "store")

	// A cloned repository must not be able to point the store elsewhere.
	path := workspace
	for part in strings.split(store.dir[len(workspace) + 1:], "/") {
		path = join_path(path, part)
		stat, stat_err := fs_lstat(path)
		if stat_err == .Not_Found {
			break
		}
		if stat_err != .None {
			return store, errorf("Cannot open the snapshot folder %s: %s", path, fs_error_text(stat_err))
		}
		if stat.kind != .Dir {
			return store, errorf("Refusing to use %s: it is not a normal folder", path)
		}
	}

	exclusive := access == .Write
	old := list_old_snapshots(store)
	_, missing := fs_lstat(store.dir)
	if exclusive || (len(old) > 0 && missing == .Not_Found) {
		exclusive = true
		for name in ([?]string{"", "packs", "snapshots", "tmp"}) {
			if dir_err := make_dirs(store_path(store, name)); dir_err != .None {
				err = errorf("Cannot create the snapshot folder %s: %s", store.dir, fs_error_text(dir_err))
				if access == .Read {
					warn("Warning: the snapshots of the older version cannot be shown: %s", err.(string))
					err = nil
				}
				return store, err
			}
		}
	} else if missing == .Not_Found {
		return store, nil
	}
	store.exists = true

	lock_store(store, exclusive) or_return
	stat, _ := fs_lstat(store_path(store, "restore.journal"))
	if !store.exclusive && (stat.kind != .None || len(old) > 0) {
		// Both change the store.
		unlock_store(store)
		lock_store(store, true) or_return
	}
	load_store(store) or_return
	if stat.kind != .None {
		undo_err := recover_restore(store)
		if undo_err != nil && access == .Write {
			return store, undo_err
		} else if undo_err != nil {
			// Reading stays possible when a restore cannot be undone yet.
			warn("Warning: %s", undo_err.(string))
			return store, nil
		}
	}
	if len(old) > 0 {
		// Another command may have moved them while this one waited.
		import_err := import_old_snapshots(store, list_old_snapshots(store)[:])
		if import_err != nil {
			discard_writer(store)
			err = errorf("The snapshots of the older version could not be moved into the store: %s", import_err.(string))
			if access == .Write {
				return store, err
			}
			warn("Warning: %s", err.(string))
			err = nil
		}
	}
	return store, nil
}

lock_store :: proc(store: ^Store, exclusive: bool) -> Error {
	path := store_path(store, "lock")
	file, err := fs_open_lock(path, exclusive)
	if err == .Not_Found && !exclusive {
		file, err = fs_open_lock(path, true)
	}
	if err != .None {
		return errorf("Cannot open %s: %s", path, fs_error_text(err))
	}
	started := time.tick_now()
	wait := time.Millisecond
	for !fs_try_lock(file, exclusive) {
		if time.tick_since(started) > time.Duration(options.timeout_ms) * time.Millisecond {
			fs_close_lock(file)
			return "The snapshot store is busy: another CodeLapse command is still running"
		}
		time.sleep(wait)
		wait = min(wait * 2, 50 * time.Millisecond)
	}
	store.lock = file
	store.locked = true
	store.exclusive = exclusive
	return nil
}

unlock_store :: proc(store: ^Store) {
	if store.locked {
		fs_close_lock(store.lock)
		store.locked = false
	}
}

close_store :: proc(store: ^Store) {
	if store == nil {
		return
	}
	discard_writer(store)
	delete(store.writer.entries)
	delete(store.writer.known)
	store.writer = {}
	for pack in store.packs {
		os.close(pack.file)
	}
	clear(&store.packs)
	unlock_store(store)
}

load_store :: proc(store: ^Store) -> Error {
	format_path := store_path(store, "format")
	format, _, err := fs_read(format_path)
	if err == .Not_Found && store.exclusive {
		if err = write_file_safely(format_path, transmute([]u8)string(FORMAT), store_path(store, "tmp")); err != .None {
			return errorf("Cannot write %s: %s", format_path, fs_error_text(err))
		}
	} else if err == .None && strings.trim_space(string(format)) != FORMAT {
		return errorf("This snapshot store has format %q, made by a newer CodeLapse. Update CodeLapse to use it.", string(format))
	} else if err != .None && err != .Not_Found {
		return errorf("Cannot read %s: %s", format_path, fs_error_text(err))
	}
	if _, stat_err := fs_lstat(store_path(store, "FORMAT")); stat_err == .None {
		store.case_insensitive = true
	}
	if store.exclusive {
		if entries, list_err := fs_list(store_path(store, "tmp")); list_err == .None {
			for entry in entries {
				fs_remove(strings.concatenate({store.dir, "/tmp/", entry.name}))
			}
		}
	}
	load_packs(store) or_return
	return load_snapshots(store)
}

load_packs :: proc(store: ^Store) -> Error {
	for pack in store.packs {
		os.close(pack.file)
	}
	clear(&store.packs)
	dir := store_path(store, "packs")
	entries, err := fs_list(dir)
	if err != .None && err != .Not_Found {
		return errorf("Cannot read %s: %s", dir, fs_error_text(err))
	}
	for entry in entries {
		number, ok := strconv.parse_int(strings.trim_suffix(entry.name, ".pack"), 10)
		if !ok || !strings.has_suffix(entry.name, ".pack") {
			continue
		}
		pack := Pack {
			number = number,
			path   = join_path(dir, entry.name),
			size   = entry.stat.size,
		}
		if !load_pack(&pack) {
			append(&store.damaged, pack.path)
			continue
		}
		append(&store.packs, pack)
	}
	slice.sort_by(store.packs[:], proc(a, b: Pack) -> bool {return a.number < b.number})
	return nil
}

load_pack :: proc(pack: ^Pack) -> bool {
	file, err := os.open(pack.path)
	if err != nil {
		return false
	}
	tail: Pack_Tail
	pack.file = file
	ok: bool
	defer if !ok {
		os.close(file)
	}
	if pack.size < size_of(Pack_Tail) + len(PACK_START) ||
	   !read_exactly(file, mem.ptr_to_bytes(&tail), pack.size - size_of(Pack_Tail)) {
		return false
	}
	table_end := u64(pack.size - size_of(Pack_Tail))
	count, start := u64(tail.count), u64(tail.table_offset)
	if string(tail.magic[:]) != PACK_END ||
	   start > table_end ||
	   count != (table_end - start) / size_of(Pack_Entry) ||
	   (table_end - start) % size_of(Pack_Entry) != 0 {
		return false
	}
	pack.entries = make([]Pack_Entry, int(count))
	table := slice.to_bytes(pack.entries)
	if !read_exactly(file, table, i64(start)) || u64le(xxhash.XXH3_64(table)) != tail.table_check {
		return false
	}
	for entry in pack.entries {
		if u64(entry.offset) > start || u64(entry.stored) > start - u64(entry.offset) || entry.codec > .Deflate {
			return false
		}
	}
	ok = true
	return true
}

read_exactly :: proc(file: ^os.File, into: []u8, offset: i64) -> bool {
	done := 0
	for done < len(into) {
		n, err := os.read_at(file, into[done:], offset + i64(done))
		if n <= 0 || (err != nil && err != .EOF) {
			return false
		}
		done += n
	}
	return true
}

// Every pack ends in a table sorted by hash, so looking something up needs no
// index of its own. New content is the most asked for: newest pack first.
find_object :: proc(store: ^Store, hash: Hash) -> (location: Location, found: bool) {
	hash := hash
	#reverse for &pack, i in store.packs {
		low, high := 0, len(pack.entries)
		for low < high {
			middle := (low + high) / 2
			if string(pack.entries[middle].hash[:]) < string(hash[:]) {
				low = middle + 1
			} else {
				high = middle
			}
		}
		if low < len(pack.entries) && pack.entries[low].hash == hash {
			return {i, pack.entries[low]}, true
		}
	}
	return {}, false
}

has_object :: proc(store: ^Store, hash: Hash) -> bool {
	if _, found := find_object(store, hash); found {
		return true
	}
	sync.guard(&store.writer.mutex)
	return hash in store.writer.known
}

// Content is checked against its name every time it is read, so damage on the
// disk is reported and never written into the workspace.
get_object :: proc(store: ^Store, hash: Hash, allocator := context.allocator) -> (data: []u8, err: Error) {
	hash := hash
	pack: Pack
	location, found := find_object(store, hash)
	entry := location.entry
	if found {
		pack = store.packs[location.pack]
	} else {
		// Put by this command and not in a finished pack yet.
		sync.guard(&store.writer.mutex)
		entry, found = store.writer.known[hash]
		pack = {file = store.writer.file, path = store.writer.path}
	}
	if !found {
		return nil, errorf("Stored content %s is missing", hex_text(hash[:6]))
	}
	stored := make([]u8, int(entry.stored), allocator)
	data = stored
	good := read_exactly(pack.file, stored, i64(entry.offset))
	if good && entry.codec == .Deflate {
		raw := make([dynamic]u8, 0, int(entry.raw), allocator)
		good = deflate.decompress_raw(&raw, stored, int(entry.raw), allocator = allocator) == nil
		delete(stored, allocator)
		data = raw[:]
	}
	if !good || len(data) != int(entry.raw) || sha256(data) != hash {
		delete(data, allocator)
		return nil, errorf("Stored content %s in %s is damaged", hex_text(hash[:6]), pack.path)
	}
	return data, nil
}

sha256 :: proc(data: []u8) -> (hash: Hash) {
	ctx: sha2.Context_256
	sha2.init_256(&ctx)
	sha2.update(&ctx, data)
	sha2.final(&ctx, hash[:])
	return
}

// Safe to call from several threads. Errors are kept and reported by
// finish_writer.
put_object :: proc(store: ^Store, data: []u8, pack := true) -> Hash {
	hash := sha256(data)
	if has_object(store, hash) {
		return hash
	}
	codec := Codec.Raw
	stored := data
	packed: [dynamic]u8
	packed.allocator = context.allocator
	defer delete(packed)
	if pack && worth_packing(data) && deflate.compress_raw(&packed, data, .Fastest) == nil && len(packed) < len(data) {
		codec = .Deflate
		stored = packed[:]
	}
	write_stored(store, hash, stored, len(data), codec)
	return hash
}

// Photos, archives and the like do not get smaller. A sample shows that
// without packing a large file for nothing.
worth_packing :: proc(data: []u8) -> bool {
	SAMPLE :: 64 * 1024
	if len(data) < 64 {
		return false
	}
	if len(data) < 8 * SAMPLE {
		return true
	}
	packed: [dynamic]u8
	packed.allocator = context.allocator
	defer delete(packed)
	middle := len(data) / 2
	return deflate.compress_raw(&packed, data[middle:middle + SAMPLE], .Fastest) == nil && len(packed) < SAMPLE * 95 / 100
}

write_stored :: proc(store: ^Store, hash: Hash, stored: []u8, raw_size: int, codec: Codec) {
	writer := &store.writer
	sync.guard(&writer.mutex)
	if hash in writer.known || writer.err != nil {
		return
	}
	// The caller's memory may be gone before the pack is finished.
	context.allocator = runtime.heap_allocator()
	if writer.file == nil {
		writer.path = strings.concatenate({store.dir, "/tmp/", random_name()})
		file, err := os.open(writer.path, {.Read, .Write, .Create, .Trunc}, os.Permissions_Read_All + {.Write_User})
		if err != nil {
			writer.err = errorf("Cannot write to %s: %v", store.dir, err)
			return
		}
		writer.file = file
		writer.offset = 0
		write_bytes(writer, transmute([]u8)string(PACK_START))
	}
	entry := Pack_Entry {
		hash   = hash,
		offset = u64le(writer.offset),
		stored = u64le(len(stored)),
		raw    = u64le(raw_size),
		codec  = codec,
	}
	write_bytes(writer, stored)
	append(&writer.entries, entry)
	writer.known[hash] = entry
}

write_bytes :: proc(writer: ^Pack_Writer, data: []u8) {
	rest := data
	for len(rest) > 0 && writer.err == nil {
		n, err := os.write_at(writer.file, rest, i64(writer.offset))
		if err != nil || n <= 0 {
			writer.err = errorf("Cannot save the snapshot data: %v", err)
			return
		}
		rest = rest[n:]
		writer.offset += u64(n)
	}
}

// Makes everything put so far permanent and readable. Nothing may refer to an
// object before this has returned.
finish_writer :: proc(store: ^Store) -> Error {
	writer := &store.writer
	if writer.file == nil {
		return writer.err
	}
	table_offset := writer.offset
	slice.sort_by(writer.entries[:], proc(a, b: Pack_Entry) -> bool {
		a, b := a, b
		return string(a.hash[:]) < string(b.hash[:])
	})
	table := slice.to_bytes(writer.entries[:])
	tail := Pack_Tail {
		table_offset = u64le(table_offset),
		count        = u64le(len(writer.entries)),
		table_check  = u64le(xxhash.XXH3_64(table)),
	}
	copy(tail.magic[:], PACK_END)
	write_bytes(writer, table)
	write_bytes(writer, mem.ptr_to_bytes(&tail))
	if writer.err == nil {
		if err := os.sync(writer.file); err != nil {
			writer.err = errorf("Cannot save the snapshot data: %v", err)
		}
	}
	if writer.err != nil {
		err := writer.err
		discard_writer(store)
		return err
	}
	os.close(writer.file)
	writer.file = nil
	crash_point()

	number := 1
	for pack in store.packs {
		number = max(number, pack.number + 1)
	}
	for path in store.damaged {
		damaged, _ := strconv.parse_int(strings.trim_suffix(base_name(path), ".pack"), 10)
		number = max(number, damaged + 1)
	}
	pack := Pack {
		number = number,
		path   = fmt.aprintf("%s/packs/%08d.pack", store.dir, number),
		size   = i64(writer.offset),
	}
	if err := fs_rename(writer.path, pack.path); err != .None {
		discard_writer(store)
		return errorf("Cannot save the snapshot data: %s", fs_error_text(err))
	}
	crash_point()
	if err := fs_sync_dir(store_path(store, "packs")); err != .None {
		return errorf("Cannot save the snapshot data: %s", fs_error_text(err))
	}
	if !load_pack(&pack) {
		return errorf("The snapshot data in %s could not be read back", pack.path)
	}
	append(&store.packs, pack)
	reset_writer(writer)
	return nil
}

discard_writer :: proc(store: ^Store) {
	if store.writer.file != nil {
		os.close(store.writer.file)
		fs_remove(store.writer.path)
	}
	reset_writer(&store.writer)
}

reset_writer :: proc(writer: ^Pack_Writer) {
	clear(&writer.entries)
	clear(&writer.known)
	writer.file = nil
	writer.err = nil
}

// ---- Folder listings ----

Tree_Entry :: struct {
	name: string,
	kind: Kind,
	hash: Hash,
	size: i64,
}

encode_tree :: proc(entries: []Tree_Entry) -> []u8 {
	data := make([dynamic]u8, 0, len(entries) * 64)
	for entry in entries {
		hash, size, length := entry.hash, u64le(entry.size), u16le(len(entry.name))
		append(&data, u8(entry.kind))
		append(&data, ..mem.ptr_to_bytes(&length))
		append(&data, ..mem.ptr_to_bytes(&size))
		append(&data, ..hash[:])
		append(&data, entry.name)
	}
	return data[:]
}

TREE_ENTRY_BYTES :: 1 + 2 + 8 + 32

// Names are checked again here, so a tampered store cannot make a restore
// write outside the workspace.
read_tree :: proc(store: ^Store, hash: Hash) -> (entries: []Tree_Entry, err: Error) {
	hash := hash
	data := get_object(store, hash) or_return
	list := make([dynamic]Tree_Entry, 0, len(data) / 60 + 1)
	bad := errorf("Stored folder %s is damaged", hex_text(hash[:6]))
	for len(data) > 0 {
		if len(data) < TREE_ENTRY_BYTES {
			return nil, bad
		}
		length := int((^u16le)(raw_data(data[1:]))^)
		entry := Tree_Entry {
			kind = Kind(data[0]),
			size = i64((^u64le)(raw_data(data[3:]))^),
		}
		copy(entry.hash[:], data[11:43])
		data = data[TREE_ENTRY_BYTES:]
		if len(data) < length {
			return nil, bad
		}
		entry.name = string(data[:length])
		data = data[length:]
		in_order := len(list) == 0 || list[len(list) - 1].name < entry.name
		if entry.kind < .File || entry.kind > .Dir || !valid_name(entry.name) || is_git_name(entry.name) || !in_order {
			return nil, bad
		}
		append(&list, entry)
	}
	return list[:], nil
}

find_entry :: proc(store: ^Store, root: Hash, path: string) -> (found: Tree_Entry, ok: bool) {
	found = {kind = .Dir, hash = root}
	rest := path
	parts: for part in strings.split_iterator(&rest, "/") {
		if found.kind != .Dir {
			return {}, false
		}
		entries, err := read_tree(store, found.hash)
		if err != nil {
			return {}, false
		}
		for entry in entries {
			if entry.name == part {
				found = entry
				continue parts
			}
		}
		return {}, false
	}
	return found, true
}

File_Map :: map[string]Tree_Entry

flatten_tree :: proc(store: ^Store, root: Hash) -> (files: File_Map, err: Error) {
	add :: proc(store: ^Store, hash: Hash, base: string, files: ^File_Map) -> Error {
		entries := read_tree(store, hash) or_return
		for entry in entries {
			path := join_path(base, entry.name)
			if entry.kind == .Dir {
				add(store, entry.hash, path, files) or_return
			} else {
				files[path] = entry
			}
		}
		return nil
	}
	err = add(store, root, "", &files)
	return
}

is_git_name :: proc(name: string) -> bool {
	return len(name) == 4 && strings.equal_fold(name, ".git")
}
