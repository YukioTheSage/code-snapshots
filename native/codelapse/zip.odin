package codelapse

import "core:hash"
import "core:mem"
import "core:os"
import "core:time"

// Writes a snapshot as a zip file. The store packs content in the same way
// zip does, so what is packed already is copied as it is.

Zip_Local :: struct #packed {
	magic:       u32le,
	using about: Zip_About,
}

Zip_About :: struct #packed {
	needs:       u16le,
	flags:       u16le,
	method:      u16le,
	time:        u16le,
	date:        u16le,
	crc:         u32le,
	stored:      u32le,
	raw:         u32le,
	name_length: u16le,
	extra:       u16le,
}

Zip_Central :: struct #packed {
	magic:       u32le,
	made_by:     u16le,
	using about: Zip_About,
	comment:     u16le,
	disk:        u16le,
	internal:    u16le,
	external:    u32le,
	offset:      u32le,
}

Zip_End :: struct #packed {
	magic:         u32le,
	disk:          u16le,
	first_disk:    u16le,
	count_on_disk: u16le,
	count:         u16le,
	size:          u32le,
	offset:        u32le,
	comment:       u16le,
}

write_zip :: proc(store: ^Store, snapshot: ^Snapshot, full: string) -> (size: i64, err: Error) {
	files := flatten_tree(store, snapshot.root) or_return
	folder := parent_path(full)
	if fs_err := make_dirs(folder); fs_err != .None {
		return 0, errorf("Cannot create %s: %s", folder, fs_error_text(fs_err))
	}
	tmp := join_path(folder, random_name())
	file, open_err := os.open(tmp, {.Write, .Create, .Excl}, os.Permissions_Read_All + {.Write_User})
	if open_err != nil {
		return 0, errorf("Cannot write to %s: %v", folder, open_err)
	}
	size, err = write_zip_file(store, snapshot, files, file)
	if close_err := os.close(file); err == nil && close_err != nil {
		err = errorf("Cannot write to %s: %v", folder, close_err)
	}
	if err == nil {
		if fs_err := fs_rename(tmp, full); fs_err != .None {
			err = errorf("Cannot write %s: %s", full, fs_error_text(fs_err))
		}
	}
	if err != nil {
		fs_remove(tmp)
	}
	return
}

@(private = "file")
write_zip_file :: proc(store: ^Store, snapshot: ^Snapshot, files: File_Map, file: ^os.File) -> (size: i64, err: Error) {
	LIMIT :: 0xffff_ffff
	TOO_LARGE :: "This snapshot is too large for a zip file. Use --format json."
	if len(files) >= 0xffff {
		return 0, TOO_LARGE
	}
	moment := time.from_nanoseconds(snapshot.timestamp * 1_000_000)
	year, month, day := time.date(moment)
	hour, minute, second := time.clock_from_time(moment)
	year = max(year, 1980)

	out, central: [dynamic]u8
	flush :: proc(file: ^os.File, out: ^[dynamic]u8, size: ^i64) -> Error {
		rest := out[:]
		for len(rest) > 0 {
			n, err := os.write(file, rest)
			if err != nil || n <= 0 {
				return errorf("Cannot write the zip file: %v", err)
			}
			rest = rest[n:]
		}
		size^ += i64(len(out))
		clear(out)
		return nil
	}
	for path in sorted_paths(files) {
		entry := files[path]
		data := get_object(store, entry.hash) or_return
		location, _ := find_object(store, entry.hash)
		if len(data) >= LIMIT || size + i64(len(out)) + i64(location.entry.stored) >= LIMIT {
			return 0, TOO_LARGE
		}
		about := Zip_About {
			needs       = 20,
			// The name is UTF-8.
			flags       = 1 << 11,
			method      = 8 if location.entry.codec == .Deflate else 0,
			time        = u16le(hour << 11 | minute << 5 | second / 2),
			date        = u16le((year - 1980) << 9 | int(month) << 5 | day),
			crc         = u32le(hash.crc32(data)),
			stored      = u32le(location.entry.stored),
			raw         = u32le(len(data)),
			name_length = u16le(len(path)),
		}
		mode := 0o100644
		#partial switch entry.kind {
		case .Exec:
			mode = 0o100755
		case .Link:
			mode = 0o120777
		}
		local := Zip_Local{0x04034b50, about}
		listed := Zip_Central {
			magic    = 0x02014b50,
			made_by  = 3 << 8 | 20,
			about    = about,
			external = u32le(mode << 16),
			offset   = u32le(size + i64(len(out))),
		}
		append(&out, ..mem.ptr_to_bytes(&local))
		append(&out, path)
		start := len(out)
		resize(&out, start + int(location.entry.stored))
		if !read_exactly(store.packs[location.pack].file, out[start:], i64(location.entry.offset)) {
			return 0, errorf("%s could not be read", store.packs[location.pack].path)
		}
		append(&central, ..mem.ptr_to_bytes(&listed))
		append(&central, path)
		delete(data)
		if len(out) > 8 * mem.Megabyte {
			flush(file, &out, &size) or_return
		}
	}
	end := Zip_End {
		magic         = 0x06054b50,
		count_on_disk = u16le(len(files)),
		count         = u16le(len(files)),
		size          = u32le(len(central)),
		offset        = u32le(size + i64(len(out))),
	}
	append(&out, ..central[:])
	append(&out, ..mem.ptr_to_bytes(&end))
	flush(file, &out, &size) or_return
	return
}
