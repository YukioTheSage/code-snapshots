package codelapse

import "core:strings"
import win "core:sys/windows"

FS_MODE_EXEC :: max(u32)

last_error :: proc() -> Fs_Error {
	switch win.GetLastError() {
	case win.ERROR_FILE_NOT_FOUND, win.ERROR_PATH_NOT_FOUND, 123, 267:
		return .Not_Found
	case win.ERROR_ACCESS_DENIED, 19:
		return .Denied
	case win.ERROR_ALREADY_EXISTS, win.ERROR_FILE_EXISTS:
		return .Exists
	case 145:
		return .Not_Empty
	case 17:
		return .Cross_Device
	case win.ERROR_SHARING_VIOLATION, 33:
		return .Busy
	}
	return .Other
}

// The \\?\ prefix lifts the 260 character limit and keeps names such as
// "aux" or "file." exactly as they are. It needs backslashes and full paths.
wide_path :: proc(path: string) -> win.wstring {
	text, _ := strings.replace_all(path, "/", "\\", context.temp_allocator)
	if strings.has_prefix(text, `\\`) {
		text = strings.concatenate({`\\?\UNC\`, text[2:]}, context.temp_allocator)
	} else {
		text = strings.concatenate({`\\?\`, text}, context.temp_allocator)
	}
	return win.utf8_to_wstring(text, context.temp_allocator)
}

// Links and junctions name another place. Other reparse points, such as
// OneDrive files, are ordinary files with extra data.
is_name_surrogate :: proc(tag: u32) -> bool {
	return tag & 0x20000000 != 0
}

unix_nanoseconds :: proc(ticks: i64) -> i64 {
	return (ticks - 116444736000000000) * 100
}

to_stat_kind :: proc(attributes, tag: u32) -> Stat_Kind {
	if attributes & win.FILE_ATTRIBUTE_REPARSE_POINT != 0 && is_name_surrogate(tag) {
		return .Link
	}
	return .Dir if attributes & win.FILE_ATTRIBUTE_DIRECTORY != 0 else .File
}

FILE_BASIC_INFO_DATA :: struct {
	creation, access, write, change: i64,
	attributes:                      u32,
	_:                               u32,
}

FILE_TAG_INFO_DATA :: struct {
	attributes, tag: u32,
}

FILE_DIR_INFO_DATA :: struct {
	next_offset:         u32,
	file_index:          u32,
	creation:            i64,
	access:              i64,
	write:               i64,
	change:              i64,
	size:                i64,
	allocation:          i64,
	attributes:          u32,
	name_bytes:          u32,
	// Holds the reparse tag when the entry is a reparse point.
	extra_size:          u32,
	short_name_bytes:    i8,
	short_name:          [12]u16,
	file_id:             u64,
}

#assert(offset_of(FILE_DIR_INFO_DATA, file_id) == 96)

handle_stat :: proc(handle: win.HANDLE) -> (Stat, Fs_Error) {
	info: win.BY_HANDLE_FILE_INFORMATION
	basic: FILE_BASIC_INFO_DATA
	tag: FILE_TAG_INFO_DATA
	if !win.GetFileInformationByHandle(handle, &info) ||
	   !win.GetFileInformationByHandleEx(handle, .FileBasicInfo, &basic, size_of(basic)) ||
	   !win.GetFileInformationByHandleEx(handle, .FileAttributeTagInfo, &tag, size_of(tag)) {
		return {}, last_error()
	}
	return {
			kind = to_stat_kind(tag.attributes, tag.tag),
			size = i64(info.nFileSizeHigh) << 32 | i64(info.nFileSizeLow),
			mtime = unix_nanoseconds(basic.write),
			ctime = unix_nanoseconds(basic.change),
			inode = u64(info.nFileIndexHigh) << 32 | u64(info.nFileIndexLow),
		},
		.None
}

SHARE_ALL :: win.FILE_SHARE_READ | win.FILE_SHARE_WRITE | win.FILE_SHARE_DELETE

open_for_stat :: proc(path: string, flags: u32) -> (Stat, Fs_Error) {
	handle := win.CreateFileW(
		wide_path(path),
		win.FILE_READ_ATTRIBUTES,
		SHARE_ALL,
		nil,
		win.OPEN_EXISTING,
		win.FILE_FLAG_BACKUP_SEMANTICS | flags,
		nil,
	)
	if handle == win.INVALID_HANDLE_VALUE {
		return {}, last_error()
	}
	defer win.CloseHandle(handle)
	return handle_stat(handle)
}

fs_lstat :: proc(path: string) -> (Stat, Fs_Error) {
	return open_for_stat(path, win.FILE_FLAG_OPEN_REPARSE_POINT)
}

fs_stat :: proc(path: string) -> (Stat, Fs_Error) {
	return open_for_stat(path, 0)
}

fs_list :: proc(path: string) -> (entries: [dynamic]Dir_Entry, err: Fs_Error) {
	handle := win.CreateFileW(
		wide_path(path),
		win.FILE_LIST_DIRECTORY,
		SHARE_ALL,
		nil,
		win.OPEN_EXISTING,
		win.FILE_FLAG_BACKUP_SEMANTICS,
		nil,
	)
	if handle == win.INVALID_HANDLE_VALUE {
		return nil, last_error()
	}
	defer win.CloseHandle(handle)
	buffer := make([]u64, 8192, context.temp_allocator)
	for {
		if !win.GetFileInformationByHandleEx(handle, .FileIdBothDirectoryInfo, raw_data(buffer), u32(len(buffer) * 8)) {
			if win.GetLastError() != win.ERROR_NO_MORE_FILES {
				err = last_error()
			}
			return
		}
		at := uintptr(raw_data(buffer))
		for {
			info := (^FILE_DIR_INFO_DATA)(at)
			wide := ([^]u16)(at + size_of(FILE_DIR_INFO_DATA))[:info.name_bytes / 2]
			name, name_err := win.utf16_to_utf8(wide, context.allocator)
			if name_err != nil {
				err = .Other
				return
			}
			if name != "." && name != ".." {
				append(
					&entries,
					Dir_Entry {
						name = name,
						stat = {
							kind = to_stat_kind(info.attributes, info.extra_size),
							size = info.size,
							mtime = unix_nanoseconds(info.write),
							ctime = unix_nanoseconds(info.change),
							inode = info.file_id,
						},
					},
				)
			}
			if info.next_offset == 0 {
				break
			}
			at += uintptr(info.next_offset)
		}
	}
}

fs_read :: proc(path: string, allocator := context.allocator) -> (data: []u8, stat: Stat, err: Fs_Error) {
	handle := win.CreateFileW(
		wide_path(path),
		win.GENERIC_READ,
		SHARE_ALL,
		nil,
		win.OPEN_EXISTING,
		win.FILE_FLAG_SEQUENTIAL_SCAN,
		nil,
	)
	if handle == win.INVALID_HANDLE_VALUE {
		return nil, {}, last_error()
	}
	defer win.CloseHandle(handle)
	stat = handle_stat(handle) or_return
	buffer := make([dynamic]u8, int(stat.size) + 1, allocator)
	total := 0
	for {
		if total == len(buffer) {
			resize(&buffer, len(buffer) * 2)
		}
		n: u32
		if !win.ReadFile(handle, raw_data(buffer[total:]), u32(min(len(buffer) - total, 1 << 30)), &n, nil) {
			err = last_error()
			delete(buffer)
			return nil, {}, err
		}
		if n == 0 {
			break
		}
		total += int(n)
	}
	stat, err = handle_stat(handle)
	if err != .None {
		delete(buffer)
		return nil, {}, err
	}
	return buffer[:total], stat, .None
}

fs_write :: proc(path: string, data: []u8, mode: u32, sync: Sync) -> Fs_Error {
	handle := win.CreateFileW(
		wide_path(path),
		win.GENERIC_WRITE,
		0,
		nil,
		win.CREATE_ALWAYS,
		win.FILE_ATTRIBUTE_NORMAL,
		nil,
	)
	if handle == win.INVALID_HANDLE_VALUE {
		return last_error()
	}
	return finish_file(handle, data, sync)
}

// Creates a file that must not exist yet. A file that was just deleted can
// hold on to its name for a moment, so that is tried again.
fs_create :: proc(path: string, data: []u8, mode: u32, sync: Sync) -> (err: Fs_Error) {
	target := wide_path(path)
	for delay in RETRY_DELAYS {
		if delay > 0 {
			win.Sleep(delay)
		}
		handle := win.CreateFileW(
			target,
			win.GENERIC_WRITE,
			0,
			nil,
			win.CREATE_NEW,
			win.FILE_ATTRIBUTE_NORMAL,
			nil,
		)
		if handle != win.INVALID_HANDLE_VALUE {
			return finish_file(handle, data, sync)
		}
		err = last_error()
		if err != .Denied && err != .Busy {
			return
		}
	}
	return
}

// Writes over a file that exists, which is much faster than replacing it.
// Not possible when it has a second name that must keep the old content, is a
// link, or is in use. The check and the write use one open file, which nobody
// else can write to meanwhile. Opening a file is slow here, so it also saves
// time not to open it once for each.
fs_overwrite :: proc(path: string, data: []u8, expected: Stat, sync: Sync) -> (result: Overwrite, err: Fs_Error) {
	handle := win.CreateFileW(
		wide_path(path),
		win.GENERIC_WRITE | win.FILE_READ_ATTRIBUTES,
		win.FILE_SHARE_READ,
		nil,
		win.OPEN_EXISTING,
		win.FILE_FLAG_OPEN_REPARSE_POINT,
		nil,
	)
	if handle == win.INVALID_HANDLE_VALUE {
		return .Not_Possible, .None
	}
	info: win.BY_HANDLE_FILE_INFORMATION
	if !win.GetFileInformationByHandle(handle, &info) ||
	   info.nNumberOfLinks != 1 ||
	   info.dwFileAttributes & win.FILE_ATTRIBUTE_REPARSE_POINT != 0 {
		win.CloseHandle(handle)
		return .Not_Possible, .None
	}
	stat := info_stat(info)
	stat.kind = .File
	if !same_file_state(stat, expected) {
		win.CloseHandle(handle)
		return .Changed, .None
	}
	if err = write_all(handle, data); err == .None && i64(len(data)) != stat.size && !win.SetEndOfFile(handle) {
		err = last_error()
	}
	if err != .None {
		win.CloseHandle(handle)
		return .Done, err
	}
	return .Done, finish_file(handle, nil, sync)
}

// Everything but the kind and the time of the last change.
info_stat :: proc(info: win.BY_HANDLE_FILE_INFORMATION) -> Stat {
	return {
		size = i64(info.nFileSizeHigh) << 32 | i64(info.nFileSizeLow),
		mtime = unix_nanoseconds(i64(info.ftLastWriteTime.dwHighDateTime) << 32 | i64(info.ftLastWriteTime.dwLowDateTime)),
		inode = u64(info.nFileIndexHigh) << 32 | u64(info.nFileIndexLow),
	}
}

write_all :: proc(handle: win.HANDLE, data: []u8) -> Fs_Error {
	rest := data
	for len(rest) > 0 {
		chunk := rest[:min(len(rest), 1 << 30)]
		when CODELAPSE_TEST {
			chunk = rest[:min(len(rest), 700)]
			crash_point()
		}
		n: u32
		if !win.WriteFile(handle, raw_data(chunk), u32(len(chunk)), &n, nil) {
			return last_error()
		}
		rest = rest[n:]
	}
	return .None
}

finish_file :: proc(handle: win.HANDLE, data: []u8, sync: Sync) -> (err: Fs_Error) {
	err = write_all(handle, data)
	if err == .None && sync != .None {
		err = sync_open_file(handle, sync)
	}
	win.CloseHandle(handle)
	return
}

foreign import ntdll "system:ntdll.lib"

@(default_calling_convention = "system")
foreign ntdll {
	NtFlushBuffersFileEx :: proc(file: win.HANDLE, flags: u32, parameters: rawptr, parameters_size: u32, status: ^[2]uintptr) -> i32 ---
}

// Making the drive empty its own memory is the slow part of a flush, and doing
// it once covers everything sent to it before. Drives that are not NTFS may
// refuse this kind of flush and get the full one.
sync_open_file :: proc(handle: win.HANDLE, sync: Sync) -> Fs_Error {
	FLUSH_FLAGS_NO_SYNC :: 2
	if sync == .Batch {
		status: [2]uintptr
		if NtFlushBuffersFileEx(handle, FLUSH_FLAGS_NO_SYNC, nil, 0, &status) == 0 {
			return .None
		}
	}
	return .None if win.FlushFileBuffers(handle) else last_error()
}

// path names a new file on the same drive. Flushing it empties the memory of
// the drive, and with it writes out the NTFS journal, which has every folder
// change made so far.
fs_finish_batch :: proc(path: string) -> Fs_Error {
	fs_write(path, {0}, 0, .Full) or_return
	fs_remove(path)
	return .None
}

// Links are listed as skipped on Windows: creating one needs special rights.
fs_read_link :: proc(path: string) -> (target: string, err: Fs_Error) {
	return "", .Denied
}

fs_make_link :: proc(path, target: string) -> Fs_Error {
	return .Denied
}

clear_read_only :: proc(path: win.wstring) {
	attributes := win.GetFileAttributesW(path)
	if attributes != win.INVALID_FILE_ATTRIBUTES && attributes & win.FILE_ATTRIBUTE_READONLY != 0 {
		win.SetFileAttributesW(path, attributes & ~u32(win.FILE_ATTRIBUTE_READONLY))
	}
}

// Virus scanners and editors often hold a file open for a moment, so a
// refused rename or delete is tried again for about half a second.
RETRY_DELAYS := [?]u32{0, 5, 15, 40, 100, 300}

fs_rename :: proc(from, to: string) -> (err: Fs_Error) {
	source, target := wide_path(from), wide_path(to)
	for delay in RETRY_DELAYS {
		if delay > 0 {
			win.Sleep(delay)
		}
		if win.MoveFileExW(source, target, win.MOVEFILE_REPLACE_EXISTING | win.MOVEFILE_WRITE_THROUGH) {
			return .None
		}
		err = last_error()
		if err != .Denied && err != .Busy {
			return
		}
		clear_read_only(target)
	}
	return
}

fs_remove :: proc(path: string) -> (err: Fs_Error) {
	target := wide_path(path)
	for delay in RETRY_DELAYS {
		if delay > 0 {
			win.Sleep(delay)
		}
		if win.DeleteFileW(target) {
			return .None
		}
		err = last_error()
		if err != .Denied && err != .Busy {
			return
		}
		clear_read_only(target)
	}
	return
}

fs_remove_dir :: proc(path: string) -> Fs_Error {
	return .None if win.RemoveDirectoryW(wide_path(path)) else last_error()
}

fs_mkdir :: proc(path: string) -> Fs_Error {
	return .None if win.CreateDirectoryW(wide_path(path), nil) else last_error()
}

// NTFS keeps folder changes in its own journal, and renames here are written
// through.
fs_sync_dir :: proc(path: string) -> Fs_Error {
	return .None
}

fs_sync_file :: proc(path: string) -> Fs_Error {
	handle := win.CreateFileW(wide_path(path), win.GENERIC_WRITE, SHARE_ALL, nil, win.OPEN_EXISTING, 0, nil)
	if handle == win.INVALID_HANDLE_VALUE {
		return last_error()
	}
	defer win.CloseHandle(handle)
	return .None if win.FlushFileBuffers(handle) else last_error()
}

FS_CAN_SYNC_DRIVE :: false

fs_sync_drive :: proc(path: string) -> bool {
	return false
}

Lock_File :: struct {
	handle: win.HANDLE,
}

fs_open_lock :: proc(path: string, writable: bool) -> (Lock_File, Fs_Error) {
	handle := win.CreateFileW(
		wide_path(path),
		win.GENERIC_READ | (win.GENERIC_WRITE if writable else 0),
		SHARE_ALL,
		nil,
		win.OPEN_ALWAYS if writable else win.OPEN_EXISTING,
		win.FILE_ATTRIBUTE_NORMAL,
		nil,
	)
	if handle == win.INVALID_HANDLE_VALUE {
		return {}, last_error()
	}
	return {handle}, .None
}

fs_try_lock :: proc(file: Lock_File, exclusive: bool) -> bool {
	LOCKFILE_FAIL_IMMEDIATELY :: 1
	LOCKFILE_EXCLUSIVE_LOCK :: 2
	flags: u32 = LOCKFILE_FAIL_IMMEDIATELY | (LOCKFILE_EXCLUSIVE_LOCK if exclusive else 0)
	overlapped: win.OVERLAPPED
	return bool(win.LockFileEx(file.handle, flags, 0, 1, 0, &overlapped))
}

fs_close_lock :: proc(file: Lock_File) {
	win.CloseHandle(file.handle)
}

exit_now :: proc(code: int) -> ! {
	win.TerminateProcess(win.GetCurrentProcess(), u32(code))
	for {}
}

survive_closed_pipes :: proc() {}
