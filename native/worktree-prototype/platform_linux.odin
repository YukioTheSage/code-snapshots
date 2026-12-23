package worktree_prototype

import "core:strings"
import "core:sys/linux"

FICLONE :: 0x40049409

Dir_Item_Kind :: enum {
	File,
	Directory,
	Symlink,
}

Dir_Item :: struct {
	name: string,
	kind: Dir_Item_Kind,
}

Path_Buffer :: [4096]u8

full_path :: proc(buffer: ^Path_Buffer, root, rel: string) -> cstring {
	if len(root) + len(rel) + 2 > len(buffer) {
		fail("path is too long: %s", rel)
	}
	n := copy(buffer[:], root)
	buffer[n] = '/'
	n += 1
	n += copy(buffer[n:], rel)
	buffer[n] = 0
	return cstring(&buffer[0])
}

make_dir :: proc(root, rel: string) {
	path: Path_Buffer
	err := linux.mkdir(full_path(&path, root, rel), transmute(linux.Mode)u32(0o777))
	if err != .NONE && err != .EEXIST {
		fail("cannot create directory %s: %v", rel, err)
	}
}

path_mtime :: proc(path: string) -> (t: Time_Stamp, ok: bool) {
	st: linux.Stat
	if linux.stat(strings.clone_to_cstring(path), &st) != .NONE {
		return
	}
	return {u32(st.mtime.time_sec), u32(st.mtime.time_nsec)}, true
}

list_dir :: proc(root, rel: string) -> []Dir_Item {
	path: Path_Buffer
	fd, err := linux.open(full_path(&path, root, rel), {.DIRECTORY, .CLOEXEC})
	if err != .NONE {
		fail("cannot read directory %s: %v", rel, err)
	}
	defer linux.close(fd)
	items := make([dynamic]Dir_Item)
	buffer: [32 * 1024]u8
	for {
		n, read_err := linux.getdents(fd, buffer[:])
		if read_err != .NONE {
			fail("cannot read directory %s: %v", rel, read_err)
		}
		if n == 0 {
			return items[:]
		}
		offset := 0
		for entry in linux.dirent_iterate_buf(buffer[:n], &offset) {
			name := linux.dirent_name(entry)
			if name == "." || name == ".." {
				continue
			}
			#partial switch entry.type {
			case .REG:
				append(&items, Dir_Item{strings.clone(name), .File})
			case .DIR:
				append(&items, Dir_Item{strings.clone(name), .Directory})
			case .LNK:
				append(&items, Dir_Item{strings.clone(name), .Symlink})
			case:
				fail("cannot copy %s/%s: not a file, directory or symlink", rel, name)
			}
		}
	}
}

to_file_stat :: proc(st: ^linux.Stat) -> File_Stat {
	return {
		ctime = {u32(st.ctime.time_sec), u32(st.ctime.time_nsec)},
		mtime = {u32(st.mtime.time_sec), u32(st.mtime.time_nsec)},
		dev = u32(st.dev),
		ino = u32(st.ino),
		uid = u32(st.uid),
		gid = u32(st.gid),
		size = u32(st.size),
	}
}

// expected is the index's view of a tracked file, or nil for an untracked one.
place_file :: proc(
	src_root, dst_root, rel: string,
	kind: Task_Kind,
	expected: ^File_Stat,
	try_clone: bool,
	buffer: []u8,
) -> (
	outcome: Outcome,
	stat: File_Stat,
) {
	src_path, dst_path: Path_Buffer
	src_name := full_path(&src_path, src_root, rel)
	dst_name := full_path(&dst_path, dst_root, rel)
	missing := Outcome.Failed if expected == nil else Outcome.Changed
	st: linux.Stat

	if kind == .Symlink {
		if linux.lstat(src_name, &st) != .NONE || !linux.S_ISLNK(st.mode) {
			return missing, {}
		}
		if expected != nil && to_file_stat(&st) != expected^ {
			return .Changed, {}
		}
		n, read_err := linux.readlink(src_name, buffer)
		if read_err != .NONE || n >= len(buffer) {
			return .Failed, {}
		}
		buffer[n] = 0
		times := keep_mtime(&st)
		if linux.symlink(cstring(&buffer[0]), dst_name) != .NONE ||
		   linux.utimensat(linux.AT_FDCWD, dst_name, &times[0], {.SYMLINK_NOFOLLOW}) != .NONE ||
		   linux.lstat(dst_name, &st) != .NONE {
			return .Failed, {}
		}
		return .Linked, to_file_stat(&st)
	}

	src, src_err := linux.open(src_name, {.NOFOLLOW, .CLOEXEC})
	if src_err != .NONE {
		return missing, {}
	}
	defer linux.close(src)
	if linux.fstat(src, &st) != .NONE {
		return .Failed, {}
	}
	if expected != nil && to_file_stat(&st) != expected^ {
		return .Changed, {}
	}
	source_size := i64(st.size)
	times := keep_mtime(&st)

	permissions := transmute(linux.Mode)(transmute(u32)st.mode & 0o777)
	dst, dst_err := linux.open(dst_name, {.WRONLY, .CREAT, .EXCL, .CLOEXEC}, permissions)
	if dst_err != .NONE {
		return .Failed, {}
	}
	defer linux.close(dst)

	outcome = .Copied
	if try_clone && source_size > 0 && linux.ioctl(dst, FICLONE, uintptr(src)) == 0 {
		outcome = .Cloned
	} else if !copy_bytes(src, dst, buffer) {
		return .Failed, {}
	}

	if linux.utimensat(dst, nil, &times[0], {}) != .NONE || linux.fstat(dst, &st) != .NONE {
		return .Failed, {}
	}
	return outcome, to_file_stat(&st)
}

// Copies keep the source's modification time, so that build tools still trust
// the artifacts that came along with them.
keep_mtime :: proc(source: ^linux.Stat) -> [2]linux.Time_Spec {
	return {{time_nsec = linux.UTIME_OMIT}, source.mtime}
}

copy_bytes :: proc(src, dst: linux.Fd, buffer: []u8) -> bool {
	for {
		n, read_err := linux.read(src, buffer)
		if read_err != .NONE {
			return false
		}
		if n == 0 {
			return true
		}
		for written := 0; written < n; {
			w, write_err := linux.write(dst, buffer[written:n])
			if write_err != .NONE {
				return false
			}
			written += w
		}
	}
}
