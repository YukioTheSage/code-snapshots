#+build linux, darwin
package codelapse

import "core:c"
import "core:strings"
import "core:sys/posix"

when ODIN_OS == .Darwin {
	foreign import libc "system:System"
} else {
	foreign import libc "system:c"
}

foreign libc {
	flock :: proc(fd: posix.FD, operation: c.int) -> c.int ---
}

when ODIN_OS == .Linux {
	foreign libc {
		syncfs :: proc(fd: posix.FD) -> c.int ---
		sync_file_range :: proc(fd: posix.FD, offset, bytes: i64, flags: c.uint) -> c.int ---
	}
}

LOCK_SH :: 1
LOCK_EX :: 2
LOCK_NB :: 4

last_error :: proc() -> Fs_Error {
	#partial switch posix.errno() {
	case .ENOENT, .ENOTDIR:
		return .Not_Found
	case .EACCES, .EPERM, .EROFS:
		return .Denied
	case .EEXIST:
		return .Exists
	case .ENOTEMPTY:
		return .Not_Empty
	case .EXDEV:
		return .Cross_Device
	case .EBUSY, .ETXTBSY, .EAGAIN:
		return .Busy
	case .ELOOP:
		return .Is_Link
	}
	return .Other
}

c_path :: proc(path: string) -> cstring {
	return strings.clone_to_cstring(path, context.temp_allocator)
}

to_stat :: proc(st: posix.stat_t) -> Stat {
	kind: Stat_Kind
	switch {
	case posix.S_ISREG(st.st_mode):
		kind = .File
	case posix.S_ISDIR(st.st_mode):
		kind = .Dir
	case posix.S_ISLNK(st.st_mode):
		kind = .Link
	case:
		kind = .Other
	}
	return {
		kind = kind,
		exec = kind == .File && .IXUSR in st.st_mode,
		mode = u32(transmute(posix._mode_t)st.st_mode) & 0o777,
		size = i64(st.st_size),
		mtime = i64(st.st_mtim.tv_sec) * 1_000_000_000 + i64(st.st_mtim.tv_nsec),
		ctime = i64(st.st_ctim.tv_sec) * 1_000_000_000 + i64(st.st_ctim.tv_nsec),
		inode = u64(st.st_ino),
	}
}

// Looks at the path itself, not at what a link points to.
fs_lstat :: proc(path: string) -> (Stat, Fs_Error) {
	st: posix.stat_t
	if posix.lstat(c_path(path), &st) != .OK {
		return {}, last_error()
	}
	return to_stat(st), .None
}

fs_stat :: proc(path: string) -> (Stat, Fs_Error) {
	st: posix.stat_t
	if posix.stat(c_path(path), &st) != .OK {
		return {}, last_error()
	}
	return to_stat(st), .None
}

fs_list :: proc(path: string) -> (entries: [dynamic]Dir_Entry, err: Fs_Error) {
	fd := posix.open(c_path(path), {.DIRECTORY, .NOFOLLOW, .CLOEXEC})
	if fd < 0 {
		return nil, last_error()
	}
	dir := posix.fdopendir(fd)
	if dir == nil {
		posix.close(fd)
		return nil, .Other
	}
	defer posix.closedir(dir)
	for {
		posix.errno(posix.Errno(0))
		item := posix.readdir(dir)
		if item == nil {
			if posix.errno() != posix.Errno(0) {
				err = last_error()
			}
			return
		}
		raw := cstring(raw_data(item.d_name[:]))
		if raw == "." || raw == ".." {
			continue
		}
		entry := Dir_Entry {
			name = strings.clone(string(raw)),
		}
		st: posix.stat_t
		if posix.fstatat(fd, raw, &st, {.SYMLINK_NOFOLLOW}) == .OK {
			entry.stat = to_stat(st)
		} else {
			entry.err = last_error()
		}
		append(&entries, entry)
	}
}

// Returns the state of the file as it was once everything had been read.
fs_read :: proc(path: string, allocator := context.allocator) -> (data: []u8, stat: Stat, err: Fs_Error) {
	fd := posix.open(c_path(path), {.NOFOLLOW, .CLOEXEC, .NONBLOCK})
	if fd < 0 {
		return nil, {}, last_error()
	}
	defer posix.close(fd)
	st: posix.stat_t
	if posix.fstat(fd, &st) != .OK {
		return nil, {}, last_error()
	}
	if !posix.S_ISREG(st.st_mode) {
		return nil, {}, .Other
	}
	buffer := make([dynamic]u8, int(st.st_size) + 1, allocator)
	total := 0
	for {
		if total == len(buffer) {
			resize(&buffer, len(buffer) * 2)
		}
		room := buffer[total:]
		n := posix.read(fd, raw_data(room), len(room))
		if n < 0 {
			if posix.errno() == .EINTR {
				continue
			}
			err = last_error()
			delete(buffer)
			return nil, {}, err
		}
		if n == 0 {
			break
		}
		total += int(n)
	}
	if posix.fstat(fd, &st) != .OK {
		err = last_error()
		delete(buffer)
		return nil, {}, err
	}
	return buffer[:total], to_stat(st), .None
}

// mode 0 means the usual permissions for a new file, FS_MODE_EXEC the usual
// ones for a new program.
FS_MODE_EXEC :: max(u32)

fs_write :: proc(path: string, data: []u8, mode: u32, sync: Sync) -> Fs_Error {
	create := posix.mode_t{.IRUSR, .IWUSR, .IRGRP, .IWGRP, .IROTH, .IWOTH}
	if mode == FS_MODE_EXEC {
		create += {.IXUSR, .IXGRP, .IXOTH}
	}
	fd := posix.open(c_path(path), {.WRONLY, .CREAT, .TRUNC, .NOFOLLOW, .CLOEXEC}, create)
	if fd < 0 {
		return last_error()
	}
	return finish_file(fd, data, mode, sync)
}

// Creates a file that must not exist yet.
fs_create :: proc(path: string, data: []u8, mode: u32, sync: Sync) -> Fs_Error {
	create := posix.mode_t{.IRUSR, .IWUSR, .IRGRP, .IWGRP, .IROTH, .IWOTH}
	if mode == FS_MODE_EXEC {
		create += {.IXUSR, .IXGRP, .IXOTH}
	}
	fd := posix.open(c_path(path), {.WRONLY, .CREAT, .EXCL, .NOFOLLOW, .CLOEXEC}, create)
	if fd < 0 {
		return last_error()
	}
	return finish_file(fd, data, mode, sync)
}

// Writes over a file that exists, which is much faster than replacing it.
// Not possible when it has a second name that must keep the old content, is
// running, or cannot be opened. The check and the write use one open file, so
// it cannot be swapped for another in between.
fs_overwrite :: proc(path: string, data: []u8, expected: Stat, sync: Sync) -> (result: Overwrite, err: Fs_Error) {
	fd := posix.open(c_path(path), {.WRONLY, .NOFOLLOW, .CLOEXEC, .NONBLOCK})
	if fd < 0 {
		return .Not_Possible, .None
	}
	st: posix.stat_t
	if posix.fstat(fd, &st) != .OK || st.st_nlink != 1 || !posix.S_ISREG(st.st_mode) {
		posix.close(fd)
		return .Not_Possible, .None
	}
	if !same_file_state(to_stat(st), expected) {
		posix.close(fd)
		return .Changed, .None
	}
	if err = write_all(fd, data); err == .None && posix.ftruncate(fd, posix.off_t(len(data))) != .OK {
		err = last_error()
	}
	if err != .None {
		posix.close(fd)
		return .Done, err
	}
	return .Done, finish_file(fd, nil, 0, sync)
}

write_all :: proc(fd: posix.FD, data: []u8) -> Fs_Error {
	rest := data
	for len(rest) > 0 {
		chunk := rest
		when CODELAPSE_TEST {
			chunk = rest[:min(len(rest), 700)]
			crash_point()
		}
		n := posix.write(fd, raw_data(chunk), len(chunk))
		if n < 0 {
			if posix.errno() == .EINTR {
				continue
			}
			return last_error()
		}
		rest = rest[n:]
	}
	return .None
}

// Writes data, sets the permissions if asked, and closes the file.
finish_file :: proc(fd: posix.FD, data: []u8, mode: u32, sync: Sync) -> (err: Fs_Error) {
	err = write_all(fd, data)
	if err == .None && mode != 0 && mode != FS_MODE_EXEC {
		if posix.fchmod(fd, transmute(posix.mode_t)posix._mode_t(mode)) != .OK {
			err = last_error()
		}
	}
	if err == .None && sync != .None {
		err = sync_open_file(fd, sync)
	}
	if posix.close(fd) != .OK && err == .None {
		err = last_error()
	}
	return
}

sync_open_file :: proc(fd: posix.FD, sync: Sync) -> Fs_Error {
	when ODIN_OS == .Linux {
		if sync == .Batch {
			return .None if sync_file_range(fd, 0, 0, 7) == 0 else last_error()
		}
	}
	return .None if posix.fsync(fd) == .OK else last_error()
}

// Every file of a batch has been synced on its own here.
fs_finish_batch :: proc(path: string) -> Fs_Error {
	when ODIN_OS == .Linux {
		if tune_sync == 1 {
			fd := posix.open(c_path(parent_path(path)), {.CLOEXEC})
			defer posix.close(fd)
			return .None if syncfs(fd) == 0 else last_error()
		}
	}
	return .None
}

fs_read_link :: proc(path: string) -> (target: string, err: Fs_Error) {
	buffer: [4096]u8
	n := posix.readlink(c_path(path), raw_data(buffer[:]), len(buffer))
	if n < 0 {
		return "", last_error()
	}
	if n == len(buffer) {
		return "", .Other
	}
	return strings.clone(string(buffer[:n])), .None
}

fs_make_link :: proc(path, target: string) -> Fs_Error {
	return .None if posix.symlink(c_path(target), c_path(path)) == .OK else last_error()
}

fs_rename :: proc(from, to: string) -> Fs_Error {
	return .None if posix.rename(c_path(from), c_path(to)) == 0 else last_error()
}

fs_remove :: proc(path: string) -> Fs_Error {
	return .None if posix.unlink(c_path(path)) == .OK else last_error()
}

fs_remove_dir :: proc(path: string) -> Fs_Error {
	return .None if posix.rmdir(c_path(path)) == .OK else last_error()
}

fs_mkdir :: proc(path: string) -> Fs_Error {
	mode := posix.S_IRWXU + posix.S_IRWXG + posix.S_IRWXO
	return .None if posix.mkdir(c_path(path), mode) == .OK else last_error()
}

fs_sync_dir :: proc(path: string) -> Fs_Error {
	return fs_sync_file(path)
}

fs_sync_file :: proc(path: string) -> Fs_Error {
	fd := posix.open(c_path(path), {.CLOEXEC})
	if fd < 0 {
		return last_error()
	}
	defer posix.close(fd)
	return .None if posix.fsync(fd) == .OK else last_error()
}

// Whether one call can make everything on a drive permanent. Elsewhere each
// file has to be synced on its own.
FS_CAN_SYNC_DRIVE :: ODIN_OS == .Linux && !#config(PER_FILE, false)

fs_sync_drive :: proc(path: string) -> bool {
	when ODIN_OS == .Linux {
		fd := posix.open(c_path(path), {.CLOEXEC})
		if fd < 0 {
			return false
		}
		defer posix.close(fd)
		return syncfs(fd) == 0
	} else {
		return false
	}
}

Lock_File :: struct {
	fd: posix.FD,
}

fs_open_lock :: proc(path: string, writable: bool) -> (Lock_File, Fs_Error) {
	flags := posix.O_Flags{.CLOEXEC, .NOFOLLOW}
	if writable {
		flags += {.RDWR, .CREAT}
	}
	fd := posix.open(c_path(path), flags, posix.mode_t{.IRUSR, .IWUSR, .IRGRP, .IROTH})
	if fd < 0 {
		return {}, last_error()
	}
	return {fd}, .None
}

fs_try_lock :: proc(file: Lock_File, exclusive: bool) -> bool {
	return flock(file.fd, (LOCK_EX if exclusive else LOCK_SH) | LOCK_NB) == 0
}

fs_close_lock :: proc(file: Lock_File) {
	posix.close(file.fd)
}

exit_now :: proc(code: int) -> ! {
	posix._exit(c.int(code))
}
