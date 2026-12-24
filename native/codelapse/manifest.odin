package codelapse

import "core:hash/xxhash"
import "core:mem"
import "core:slice"
import "core:strings"

// The state of every file at the last full save, folder by folder. The file is
// one block of memory laid out so that it can be used as it is, without
// building anything from it first.
//
//   Manifest_Head, folders, items, names

Saved_Folder :: struct {
	first, count: u32le,
	hash:         Hash,
}

Saved_Item :: struct {
	hash:       Hash,
	size:       i64le,
	mtime:      i64le,
	ctime:      i64le,
	inode:      u64le,
	name_start: u32le,
	name_bytes: u16le,
	kind:       Kind,
	// Other files may have changed again without a trace.
	trusted:    b8,
	folder:     u32le,
	mode:       u32le,
}

Manifest_Head :: struct {
	magic:                       [8]u8,
	check:                       u64le,
	folders, items, name_bytes: u64le,
}

#assert(size_of(Saved_Folder) == 40)
#assert(size_of(Saved_Item) == 80)
#assert(size_of(Manifest_Head) == 40)

Manifest :: struct {
	folders: []Saved_Folder,
	items:   []Saved_Item,
	names:   []u8,
}

MANIFEST_START :: "CLMANIF1"
NO_FOLDER :: max(u32le)

// A file changed this recently may change again without its time moving, on
// drives that store coarse times, so it is read again next time.
SETTLE_TIME :: 2_000_000_000

load_manifest :: proc(store: ^Store) -> (manifest: Manifest) {
	data, _, err := fs_read(store_path(store, "manifest"))
	if err != .None || len(data) < size_of(Manifest_Head) {
		return
	}
	head := (^Manifest_Head)(raw_data(data))
	body := data[size_of(Manifest_Head):]
	if string(head.magic[:]) != MANIFEST_START || u64(head.check) != xxhash.XXH3_64(body) {
		return
	}
	// The checksum rules out damage. These rule out a file written on purpose
	// to make the program read outside its memory.
	LIMIT :: 1 << 32
	folders, items, names := u64(head.folders), u64(head.items), u64(head.name_bytes)
	if folders > LIMIT || items > LIMIT || names > LIMIT {
		return
	}
	folder_bytes := int(folders) * size_of(Saved_Folder)
	item_bytes := int(items) * size_of(Saved_Item)
	if folder_bytes + item_bytes + int(names) != len(body) {
		return
	}
	read := Manifest {
		slice.reinterpret([]Saved_Folder, body[:folder_bytes]),
		slice.reinterpret([]Saved_Item, body[folder_bytes:][:item_bytes]),
		body[folder_bytes + item_bytes:],
	}
	for folder in read.folders {
		if u64(folder.first) + u64(folder.count) > items {
			return
		}
	}
	for item in read.items {
		if u64(item.name_start) + u64(item.name_bytes) > names || (item.folder != NO_FOLDER && u64(item.folder) >= folders) {
			return
		}
	}
	return read
}

saved_items :: proc(manifest: Manifest, folder: ^Saved_Folder) -> []Saved_Item {
	return manifest.items[folder.first:][:folder.count] if folder != nil else nil
}

saved_name :: proc(manifest: Manifest, item: Saved_Item) -> string {
	return string(manifest.names[item.name_start:][:item.name_bytes])
}

matches_saved :: proc(saved: ^Saved_Item, item: Item) -> bool {
	return(
		bool(saved.trusted) &&
		saved.kind == item.kind &&
		i64(saved.size) == item.stat.size &&
		i64(saved.mtime) == item.stat.mtime &&
		i64(saved.ctime) == item.stat.ctime &&
		u64(saved.inode) == item.stat.inode \
	)
}

// Losing the manifest only costs time, so a failure here is not reported.
save_manifest :: proc(scan: ^Scan) {
	if scan.partial || (scan.root.unchanged && scan.manifest_live) {
		return
	}
	numbers := make(map[^Folder]u32le, len(scan.folders))
	folders := make([dynamic]Saved_Folder, 0, len(scan.folders))
	items := make([dynamic]Saved_Item, 0, scan.file_count + len(scan.folders))
	names := make([dynamic]u8, 0, scan.file_count * 16)
	for folder in scan.folders {
		if folder.hash != {} {
			numbers[folder] = u32le(len(numbers))
		}
	}
	for folder in scan.folders {
		if folder.hash == {} {
			continue
		}
		slice.sort_by(folder.items[:], proc(a, b: Item) -> bool {return a.name < b.name})
		first := len(items)
		for item in folder.items {
			if item.gone {
				continue
			}
			newest := max(item.stat.mtime, item.stat.ctime)
			append(
				&items,
				Saved_Item {
					hash = item.hash,
					size = i64le(item.stat.size),
					mtime = i64le(item.stat.mtime),
					ctime = i64le(item.stat.ctime),
					inode = u64le(item.stat.inode),
					name_start = u32le(len(names)),
					name_bytes = u16le(len(item.name)),
					kind = item.kind,
					trusted = b8(item.settled && newest < scan.started - SETTLE_TIME),
					folder = numbers[item.child] if item.child != nil else NO_FOLDER,
					mode = u32le(item.stat.mode),
				},
			)
			append(&names, item.name)
		}
		append(&folders, Saved_Folder{u32le(first), u32le(len(items) - first), folder.hash})
	}
	if len(items) >= int(max(u32)) || len(names) >= int(max(u32)) {
		return
	}
	data := make([dynamic]u8, size_of(Manifest_Head))
	append(&data, ..slice.to_bytes(folders[:]))
	append(&data, ..slice.to_bytes(items[:]))
	append(&data, ..names[:])
	head := Manifest_Head {
		check      = u64le(xxhash.XXH3_64(data[size_of(Manifest_Head):])),
		folders    = u64le(len(folders)),
		items      = u64le(len(items)),
		name_bytes = u64le(len(names)),
	}
	copy(head.magic[:], MANIFEST_START)
	copy(data[:], mem.ptr_to_bytes(&head))
	tmp := strings.concatenate({scan.store.dir, "/tmp/", random_name()})
	if fs_write(tmp, data[:], 0, .None) != .None || fs_rename(tmp, store_path(scan.store, "manifest")) != .None {
		fs_remove(tmp)
	}
}
