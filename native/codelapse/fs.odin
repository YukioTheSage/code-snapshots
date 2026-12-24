package codelapse

import "core:os"
import "core:strings"
import "core:unicode/utf8"

// The parts of the file system the engine needs. fs_posix.odin and
// fs_windows.odin each provide the same set of fs_* procedures.

Fs_Error :: enum {
	None,
	Not_Found,
	Denied,
	Exists,
	Not_Empty,
	Cross_Device,
	Busy,
	Is_Link,
	Other,
}

// How far written content must have got before a call returns.
Sync :: enum {
	// Wherever the system keeps it. Something else makes it permanent.
	None,
	// On its way: sent to the drive, which may still hold it in its own
	// memory. fs_finish_batch then makes a whole batch permanent at once.
	Batch,
	// Permanent.
	Full,
}

Overwrite :: enum {
	Done,
	// The file is no longer the one that was expected. It was not touched.
	Changed,
	// It has to be replaced instead. It was not touched.
	Not_Possible,
}

fs_error_text :: proc(err: Fs_Error) -> string {
	switch err {
	case .None:
		return "no error"
	case .Not_Found:
		return "not found"
	case .Denied:
		return "permission denied"
	case .Exists:
		return "already exists"
	case .Not_Empty:
		return "folder is not empty"
	case .Cross_Device:
		return "on another drive"
	case .Busy:
		return "in use by another program"
	case .Is_Link:
		return "is a link"
	case .Other:
	}
	return "the system reported an error"
}

Stat_Kind :: enum u8 {
	None,
	File,
	Dir,
	Link,
	Other,
}

// ctime is the time the system itself last recorded a change, which programs
// cannot set back. Together with inode it catches edits that keep size and
// mtime the same.
Stat :: struct {
	kind:  Stat_Kind,
	exec:  bool,
	mode:  u32,
	size:  i64,
	mtime: i64,
	ctime: i64,
	inode: u64,
}

Dir_Entry :: struct {
	name: string,
	stat: Stat,
	err:  Fs_Error,
}

same_file_state :: proc(a, b: Stat) -> bool {
	return a.kind == b.kind && a.exec == b.exec && a.size == b.size && a.mtime == b.mtime && a.inode == b.inode
}

join_path :: proc(a, b: string, allocator := context.allocator) -> string {
	if a == "" {
		return strings.clone(b, allocator)
	}
	if b == "" {
		return strings.clone(a, allocator)
	}
	return strings.concatenate({a, "/", b}, allocator)
}

parent_path :: proc(path: string) -> string {
	i := strings.last_index_byte(path, '/')
	return path[:i] if i >= 0 else ""
}

base_name :: proc(path: string) -> string {
	return path[strings.last_index_byte(path, '/') + 1:]
}

// Whether path is dir itself or something inside it. The empty dir is the root.
is_under :: proc(path, dir: string) -> bool {
	if dir == "" || path == dir {
		return true
	}
	return len(path) > len(dir) && path[len(dir)] == '/' && strings.has_prefix(path, dir)
}

make_dirs :: proc(path: string) -> Fs_Error {
	stat, err := fs_stat(path)
	if err == .None {
		return .None if stat.kind == .Dir else .Exists
	}
	parent := parent_path(path)
	if parent != "" && parent != path {
		make_dirs(parent) or_return
	}
	err = fs_mkdir(path)
	return .None if err == .Exists else err
}

// Writes a small file so that a reader sees the old or the new version, never
// a mix, and the new version survives a power cut.
write_file_safely :: proc(path: string, data: []u8, tmp_dir: string, mode: u32 = 0) -> Fs_Error {
	tmp := strings.concatenate({tmp_dir, "/", random_name()})
	if err := fs_write(tmp, data, mode, .Full); err != .None {
		fs_remove(tmp)
		return err
	}
	crash_point()
	if err := fs_rename(tmp, path); err != .None {
		fs_remove(tmp)
		return err
	}
	crash_point()
	return fs_sync_dir(parent_path(path))
}

random_name :: proc() -> string {
	bytes: [8]u8
	random_bytes(bytes[:])
	return strings.concatenate({"t-", hex_text(bytes[:])})
}

valid_name :: proc(name: string) -> bool {
	if name == "" || name == "." || name == ".." || !utf8.valid_string(name) {
		return false
	}
	return !strings.contains_any(name, "/\x00") && !(ODIN_OS == .Windows && strings.contains_any(name, "\\:"))
}

// Turns a path typed by the user into the form used inside snapshots, and
// refuses anything outside the workspace.
workspace_path :: proc(root, typed: string) -> (path: string, ok: bool) {
	text := typed
	when ODIN_OS == .Windows {
		text, _ = strings.replace_all(text, "\\", "/")
	}
	if os.is_absolute_path(text) {
		if !is_under(text, root) || text == root {
			return "", false
		}
		text = text[len(root) + 1:]
	}
	parts := make([dynamic]string)
	for part in strings.split_iterator(&text, "/") {
		if part == "" || part == "." {
			continue
		}
		if !valid_name(part) {
			return "", false
		}
		append(&parts, part)
	}
	return strings.join(parts[:], "/"), len(parts) > 0
}
