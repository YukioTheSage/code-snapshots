package worktree_prototype

import "core:strings"
import win "core:sys/windows"

foreign import kernel32 "system:Kernel32.lib"

@(default_calling_convention = "system")
foreign kernel32 {
	SetFileTime :: proc(file: win.HANDLE, creation, access, write: ^win.FILETIME) -> win.BOOL ---
	GetDiskFreeSpaceW :: proc(root: win.LPCWSTR, sectors_per_cluster, bytes_per_sector, free_clusters, clusters: ^win.DWORD) -> win.BOOL ---
}

FSCTL_DUPLICATE_EXTENTS_TO_FILE :: 0x00098344

DUPLICATE_EXTENTS_DATA :: struct {
	FileHandle:       win.HANDLE,
	SourceFileOffset: i64,
	TargetFileOffset: i64,
	ByteCount:        i64,
}

Dir_Item_Kind :: enum {
	File,
	Directory,
	Symlink,
}

Dir_Item :: struct {
	name: string,
	kind: Dir_Item_Kind,
}

Path_Buffer :: [4096]u16

// The \\?\ prefix lifts the 260 character limit, and needs backslashes.
full_path :: proc(buffer: ^Path_Buffer, root, rel: string) -> win.wstring {
	utf8: [4096]u8
	prefix :: `\\?\`
	if len(prefix) + len(root) + len(rel) + 2 > len(utf8) {
		fail("path is too long: %s", rel)
	}
	n := copy(utf8[:], prefix)
	n += copy(utf8[n:], root)
	if rel != "" {
		utf8[n] = '\\'
		n += 1
		n += copy(utf8[n:], rel)
	}
	for &c in utf8[len(prefix):n] {
		if c == '/' {
			c = '\\'
		}
	}
	return win.utf8_to_wstring(buffer[:], string(utf8[:n]))
}

make_dir :: proc(root, rel: string) {
	path: Path_Buffer
	if !win.CreateDirectoryW(full_path(&path, root, rel), nil) {
		if code := win.GetLastError(); code != win.ERROR_ALREADY_EXISTS {
			fail("cannot create directory %s: Windows error %d", rel, code)
		}
	}
}

path_mtime :: proc(path: string) -> (t: Time_Stamp, ok: bool) {
	wide: Path_Buffer
	data: win.WIN32_FILE_ATTRIBUTE_DATA
	if !win.GetFileAttributesExW(full_path(&wide, path, ""), win.GetFileExInfoStandard, &data) {
		return
	}
	return to_time_stamp(data.ftLastWriteTime), true
}

list_dir :: proc(root, rel: string) -> []Dir_Item {
	path: Path_Buffer
	data: win.WIN32_FIND_DATAW
	find := win.FindFirstFileW(full_path(&path, root, strings.concatenate({rel, "/*"})), &data)
	if find == win.INVALID_HANDLE_VALUE {
		fail("cannot read directory %s: Windows error %d", rel, win.GetLastError())
	}
	defer win.FindClose(find)
	items := make([dynamic]Dir_Item)
	for {
		name, err := win.wstring_to_utf8(win.wstring(&data.cFileName[0]), -1, context.allocator)
		if err != nil {
			fail("cannot read a name in %s", rel)
		}
		if name != "." && name != ".." {
			kind := Dir_Item_Kind.File
			if data.dwFileAttributes & win.FILE_ATTRIBUTE_REPARSE_POINT != 0 {
				kind = .Symlink
			} else if data.dwFileAttributes & win.FILE_ATTRIBUTE_DIRECTORY != 0 {
				kind = .Directory
			}
			append(&items, Dir_Item{name, kind})
		}
		if !win.FindNextFileW(find, &data) {
			if code := win.GetLastError(); code != win.ERROR_NO_MORE_FILES {
				fail("cannot read directory %s: Windows error %d", rel, code)
			}
			return items[:]
		}
	}
}

// Seconds since 1970 plus 100 ns steps, as Git for Windows stores them.
to_time_stamp :: proc(t: win.FILETIME) -> Time_Stamp {
	EPOCH_DIFFERENCE :: 116444736000000000
	ticks := i64(t.dwHighDateTime) << 32 | i64(t.dwLowDateTime)
	ticks -= EPOCH_DIFFERENCE
	return {u32(ticks / 10_000_000), u32(ticks % 10_000_000) * 100}
}

// Git for Windows leaves the device, inode and owner fields at zero.
to_file_stat :: proc(info: ^win.BY_HANDLE_FILE_INFORMATION) -> File_Stat {
	return {
		ctime = to_time_stamp(info.ftCreationTime),
		mtime = to_time_stamp(info.ftLastWriteTime),
		size = info.nFileSizeLow,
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
	missing := Outcome.Failed if expected == nil else Outcome.Changed
	if kind == .Symlink {
		// Links and junctions need their target rewritten, which this
		// prototype leaves to git or reports.
		return missing, {}
	}

	src_path, dst_path: Path_Buffer
	src := win.CreateFileW(
		full_path(&src_path, src_root, rel),
		win.GENERIC_READ,
		win.FILE_SHARE_READ | win.FILE_SHARE_WRITE | win.FILE_SHARE_DELETE,
		nil,
		win.OPEN_EXISTING,
		win.FILE_FLAG_SEQUENTIAL_SCAN | win.FILE_FLAG_OPEN_REPARSE_POINT,
		nil,
	)
	if src == win.INVALID_HANDLE_VALUE {
		return missing, {}
	}
	defer win.CloseHandle(src)

	info: win.BY_HANDLE_FILE_INFORMATION
	if !win.GetFileInformationByHandle(src, &info) {
		return .Failed, {}
	}
	if info.dwFileAttributes & win.FILE_ATTRIBUTE_REPARSE_POINT != 0 {
		return missing, {}
	}
	if expected != nil && to_file_stat(&info) != expected^ {
		return .Changed, {}
	}
	size := i64(info.nFileSizeHigh) << 32 | i64(info.nFileSizeLow)
	source_mtime := info.ftLastWriteTime

	dst := win.CreateFileW(
		full_path(&dst_path, dst_root, rel),
		win.GENERIC_READ | win.GENERIC_WRITE,
		0,
		nil,
		win.CREATE_NEW,
		win.FILE_ATTRIBUTE_NORMAL,
		nil,
	)
	if dst == win.INVALID_HANDLE_VALUE {
		return .Failed, {}
	}
	defer win.CloseHandle(dst)

	outcome = .Copied
	if try_clone && size > 0 && clone_extents(src, dst, size, src_root) {
		outcome = .Cloned
	} else if !copy_bytes(src, dst, buffer) {
		return .Failed, {}
	}

	// Keep the source's modification time, so that build tools still trust
	// the artifacts that came along with it. Setting it on the handle also
	// stops Windows from updating it again when the handle closes.
	if !SetFileTime(dst, nil, nil, &source_mtime) || !win.GetFileInformationByHandle(dst, &info) {
		return .Failed, {}
	}
	return outcome, to_file_stat(&info)
}

// Works on ReFS, which includes Dev Drives. NTFS refuses the request.
clone_extents :: proc(src, dst: win.HANDLE, size: i64, root: string) -> bool {
	cluster := cluster_size(root)
	if cluster == 0 || !set_size(dst, size) {
		return false
	}
	STEP :: i64(1) << 30 // one request must stay below 4 GiB
	for offset := i64(0); offset < size; offset += STEP {
		count := min(STEP, size - offset)
		request := DUPLICATE_EXTENTS_DATA {
			FileHandle       = src,
			SourceFileOffset = offset,
			TargetFileOffset = offset,
			ByteCount        = (count + cluster - 1) / cluster * cluster,
		}
		returned: win.DWORD
		if !win.DeviceIoControl(dst, FSCTL_DUPLICATE_EXTENTS_TO_FILE, &request, size_of(request), nil, 0, &returned, nil) {
			set_size(dst, 0)
			return false
		}
	}
	return true
}

set_size :: proc(file: win.HANDLE, size: i64) -> bool {
	position := win.LARGE_INTEGER(size)
	start: win.LARGE_INTEGER
	return bool(
		win.SetFilePointerEx(file, position, nil, win.FILE_BEGIN) &&
		win.SetEndOfFile(file) &&
		win.SetFilePointerEx(file, start, nil, win.FILE_BEGIN),
	)
}

@(thread_local)
cached_cluster_size: i64

cluster_size :: proc(root: string) -> i64 {
	if cached_cluster_size == 0 {
		path: Path_Buffer
		sectors, bytes, free, total: win.DWORD
		// Any directory works here, but it must end in a backslash.
		if GetDiskFreeSpaceW(full_path(&path, strings.concatenate({root, "/"}, context.temp_allocator), ""), &sectors, &bytes, &free, &total) {
			cached_cluster_size = i64(sectors) * i64(bytes)
		}
	}
	return cached_cluster_size
}

copy_bytes :: proc(src, dst: win.HANDLE, buffer: []u8) -> bool {
	for {
		n, written: win.DWORD
		if !win.ReadFile(src, raw_data(buffer), win.DWORD(len(buffer)), &n, nil) {
			return false
		}
		if n == 0 {
			return true
		}
		if !win.WriteFile(dst, raw_data(buffer), n, &written, nil) || written != n {
			return false
		}
	}
}
