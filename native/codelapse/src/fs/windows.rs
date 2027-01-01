//! Windows. Files are opened through std, with the flags this program needs;
//! what std has no function for is called directly.

use super::{
    DirEntry, Error, Expected, GitStat, Mode, Overwrite, Result, Stat, StatKind, Sync, write_all,
};
use compact_str::CompactString;
use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows_sys::Wdk::Storage::FileSystem::NtFlushBuffersFileEx;
use windows_sys::Win32::Foundation as win;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
};
use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::IO::{DeviceIoControl, IO_STATUS_BLOCK};
use windows_sys::Win32::System::Ioctl::{FSCTL_SET_COMPRESSION, FSCTL_SET_REPARSE_POINT};

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Error {
        match err.raw_os_error().unwrap_or(0) as u32 {
            win::ERROR_FILE_NOT_FOUND
            | win::ERROR_PATH_NOT_FOUND
            | win::ERROR_INVALID_NAME
            | win::ERROR_DIRECTORY => Error::NotFound,
            win::ERROR_ACCESS_DENIED | win::ERROR_WRITE_PROTECT => Error::Denied,
            win::ERROR_ALREADY_EXISTS | win::ERROR_FILE_EXISTS => Error::Exists,
            win::ERROR_DIR_NOT_EMPTY => Error::NotEmpty,
            win::ERROR_NOT_SAME_DEVICE => Error::CrossDevice,
            win::ERROR_SHARING_VIOLATION | win::ERROR_LOCK_VIOLATION => Error::Busy,
            win::ERROR_DISK_FULL | win::ERROR_HANDLE_DISK_FULL => Error::Full,
            _ => Error::Other,
        }
    }
}

fn last_error() -> Error {
    std::io::Error::last_os_error().into()
}

/// The \\?\ prefix lifts the 260 character limit and keeps names such as "aux"
/// or "file." exactly as they are. It needs backslashes and full paths, and
/// those paths must not keep `.` or `..`: Windows then looks for folders of
/// those names.
fn system_path(path: &str) -> PathBuf {
    let path = crate::path::without_dots(path).replace('/', "\\");
    match path.strip_prefix(r"\\") {
        Some(share) => format!(r"\\?\UNC\{share}").into(),
        None => format!(r"\\?\{path}").into(),
    }
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn unix_nanoseconds(ticks: i64) -> i64 {
    (ticks - 116_444_736_000_000_000) * 100
}

fn unix_time(time: win::FILETIME) -> i64 {
    unix_nanoseconds((i64::from(time.dwHighDateTime) << 32) | i64::from(time.dwLowDateTime))
}

/// Links and junctions name another place. Other reparse points, such as
/// OneDrive files, are ordinary files with extra data.
fn kind_of(attributes: u32, reparse_tag: u32) -> StatKind {
    const NAMES_ANOTHER_PLACE: u32 = 0x2000_0000;
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 && reparse_tag & NAMES_ANOTHER_PLACE != 0 {
        StatKind::Link
    } else if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
        StatKind::Dir
    } else {
        StatKind::File
    }
}

/// Structures the system fills in, for which all zeros is a valid value.
///
/// # Safety
/// Only for structures made of nothing but numbers.
unsafe trait Info: Default {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS;
}

// SAFETY: they hold numbers only.
unsafe impl Info for FILE_BASIC_INFO {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS = FileBasicInfo;
}

// SAFETY: they hold numbers only.
unsafe impl Info for FILE_ATTRIBUTE_TAG_INFO {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS = FileAttributeTagInfo;
}

fn ask<T: Info>(file: &File) -> Result<T> {
    let mut info = T::default();
    // SAFETY: the handle is open, and the system writes at most the given size
    // into info, which outlives the call.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            T::CLASS,
            (&raw mut info).cast(),
            size_of::<T>() as u32,
        )
    };
    if ok == 0 { Err(last_error()) } else { Ok(info) }
}

fn ask_basics(file: &File) -> Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is open and info outlives the call.
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
    if ok == 0 { Err(last_error()) } else { Ok(info) }
}

/// Everything but the kind and the time of the last change.
fn basic_stat(info: &BY_HANDLE_FILE_INFORMATION) -> Stat {
    Stat {
        size: (i64::from(info.nFileSizeHigh) << 32) | i64::from(info.nFileSizeLow),
        mtime: unix_time(info.ftLastWriteTime),
        inode: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        ..Stat::default()
    }
}

fn stat_file(file: &File) -> Result<Stat> {
    let info = ask_basics(file)?;
    let basic: FILE_BASIC_INFO = ask(file)?;
    let tag: FILE_ATTRIBUTE_TAG_INFO = ask(file)?;
    Ok(Stat {
        kind: kind_of(tag.FileAttributes, tag.ReparseTag),
        ctime: unix_nanoseconds(basic.ChangeTime),
        ..basic_stat(&info)
    })
}

fn open_and_stat(path: &str, flags: u32) -> Result<Stat> {
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | flags)
        .open(system_path(path))?;
    stat_file(&file)
}

/// Windows has no limit that a store could reach.
pub fn allow_many_open_files() {}

/// Looks at the path itself, not at what a link points to.
pub fn lstat(path: &str) -> Result<Stat> {
    open_and_stat(path, FILE_FLAG_OPEN_REPARSE_POINT)
}

/// Follows links.
pub fn stat(path: &str) -> Result<Stat> {
    open_and_stat(path, 0)
}

pub fn list(path: &str) -> Result<Vec<DirEntry>> {
    const NAME_AT: usize = std::mem::offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
    let dir = OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(system_path(path))?;
    let mut entries = Vec::new();
    let mut buffer = vec![0u64; 8 * 1024];
    let size = size_of_val(&buffer[..]);
    loop {
        // SAFETY: the handle is open, and the system writes at most size bytes
        // into the buffer.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                dir.as_raw_handle(),
                FileIdBothDirectoryInfo,
                buffer.as_mut_ptr().cast(),
                size as u32,
            )
        };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            return if err.raw_os_error() == Some(win::ERROR_NO_MORE_FILES as i32) {
                Ok(entries)
            } else {
                Err(err.into())
            };
        }
        let bytes: &[u8] = bytemuck::cast_slice(&buffer);
        let mut at = 0;
        loop {
            let item = &bytes[at..];
            assert!(item.len() >= size_of::<FILE_ID_BOTH_DIR_INFO>());
            // SAFETY: the length was just checked, the place does not have to
            // be aligned, and any bytes are valid for a structure of numbers.
            let info: FILE_ID_BOTH_DIR_INFO = unsafe {
                item.as_ptr()
                    .cast::<FILE_ID_BOTH_DIR_INFO>()
                    .read_unaligned()
            };
            let name = item[NAME_AT..][..info.FileNameLength as usize]
                .chunks_exact(2)
                .map(|unit| u16::from_le_bytes([unit[0], unit[1]]));
            let mut text = CompactString::default();
            let mut valid = true;
            for c in char::decode_utf16(name) {
                valid &= c.is_ok();
                text.push(c.unwrap_or(char::REPLACEMENT_CHARACTER));
            }
            if text != "." && text != ".." {
                entries.push(DirEntry {
                    name: if valid { Ok(text) } else { Err(text.into()) },
                    stat: Ok(Stat {
                        // It holds the tag when the entry is a reparse point.
                        kind: kind_of(info.FileAttributes, info.EaSize),
                        size: info.EndOfFile,
                        mtime: unix_nanoseconds(info.LastWriteTime),
                        ctime: unix_nanoseconds(info.ChangeTime),
                        inode: info.FileId as u64,
                        ..Stat::default()
                    }),
                });
            }
            if info.NextEntryOffset == 0 {
                break;
            }
            at += info.NextEntryOffset as usize;
        }
    }
}

/// Reads a file into `data`, which can be used again for the next one. Returns
/// the state of the file as it was once everything had been read.
pub fn read_into(path: &str, data: &mut Vec<u8>) -> Result<Stat> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_SEQUENTIAL_SCAN)
        .open(system_path(path))?;
    // One more than there should be, to see where it ends.
    data.resize(basic_stat(&ask_basics(&file)?).size as usize + 1, 0);
    let mut done = 0;
    loop {
        if done == data.len() {
            data.resize(done * 2, 0);
        }
        match file.read(&mut data[done..]) {
            Ok(0) => break,
            Ok(n) => done += n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err.into()),
        }
    }
    data.truncate(done);
    stat_file(&file)
}

/// Virus scanners and editors often hold a file open for a moment, so what was
/// refused is tried again for about half a second.
fn retry<T>(mut action: impl FnMut() -> Result<T>) -> Result<T> {
    for delay in [5, 15, 40, 100, 300] {
        match action() {
            Err(Error::Denied | Error::Busy) => std::thread::sleep(Duration::from_millis(delay)),
            other => return other,
        }
    }
    action()
}

/// Creates a file, or replaces all that is in it.
pub fn write(path: &str, data: &[u8], _mode: Mode, sync: Sync) -> Result<()> {
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .share_mode(0)
        .open(system_path(path))?;
    finish(&file, data, sync)
}

/// Creates a file that must not exist yet. A file that was just deleted can
/// hold on to its name for a moment, so that is tried again.
pub fn create(path: &str, data: &[u8], _mode: Mode, sync: Sync) -> Result<()> {
    let path = system_path(path);
    let file = retry(|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true).share_mode(0);
        Ok(options.open(&path)?)
    })?;
    finish(&file, data, sync)
}

/// Writes over a file that exists, which is much faster than replacing it. Not
/// possible when it has a second name that must keep the old content, is a
/// link, or is in use. Nobody else can write to the file meanwhile. Opening a
/// file is slow here, so using one open file for everything also saves time.
pub fn overwrite(path: &str, data: &[u8], expected: &Stat, sync: Sync) -> Result<Overwrite> {
    let Ok(file) = OpenOptions::new()
        .access_mode(win::GENERIC_WRITE | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(system_path(path))
    else {
        return Ok(Overwrite::NotPossible);
    };
    let Ok(info) = ask_basics(&file) else {
        return Ok(Overwrite::NotPossible);
    };
    if info.nNumberOfLinks != 1 || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Ok(Overwrite::NotPossible);
    }
    let found = Stat {
        kind: StatKind::File,
        ..basic_stat(&info)
    };
    if !found.same_state(expected) {
        return Ok(Overwrite::Changed);
    }
    write_all(&file, data)?;
    if data.len() as i64 != found.size {
        file.set_len(data.len() as u64)?;
    }
    finish(&file, &[], sync)?;
    Ok(Overwrite::Done)
}

fn finish(file: &File, data: &[u8], sync: Sync) -> Result<()> {
    write_all(file, data)?;
    match sync {
        Sync::None => return Ok(()),
        Sync::Batch if send_to_drive(file) => return Ok(()),
        _ => {}
    }
    Ok(file.sync_all()?)
}

/// Making the drive empty its own memory is the slow part of a flush, and doing
/// it once covers everything sent to it before. Drives that are not NTFS may
/// refuse this kind of flush.
fn send_to_drive(file: &File) -> bool {
    const FLUSH_FLAGS_NO_SYNC: u32 = 2;
    let mut status = IO_STATUS_BLOCK::default();
    // SAFETY: the handle is open, there are no parameters, and status outlives
    // the call, which waits because the file was opened for waiting calls.
    let result = unsafe {
        NtFlushBuffersFileEx(
            file.as_raw_handle(),
            FLUSH_FLAGS_NO_SYNC,
            std::ptr::null(),
            0,
            &mut status,
        )
    };
    result == win::STATUS_SUCCESS
}

/// Makes a batch permanent. dir is any folder on the same drive. Flushing one
/// new file empties the memory of the drive, and with it writes out the NTFS
/// journal, which has every folder change made so far.
pub fn finish_batch(dir: &str) -> Result<()> {
    let path = super::temporary_name(dir);
    write(&path, b"x", Mode::File, Sync::Full)?;
    remove(&path)
}

/// Links are listed as skipped on Windows: creating one needs special rights.
pub fn read_link(_path: &str) -> Result<Vec<u8>> {
    Err(Error::Denied)
}

pub fn make_link(_path: &str, _target: &[u8]) -> Result<()> {
    Err(Error::Denied)
}

/// Where a link to a folder leads, as a full path. Links to files are denied: making
/// one needs special rights.
pub fn read_folder_link(path: &str) -> Result<Vec<u8>> {
    let full = system_path(path);
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&full)?;
    let tag: FILE_ATTRIBUTE_TAG_INFO = ask(&file)?;
    let is_link = kind_of(tag.FileAttributes, tag.ReparseTag) == StatKind::Link;
    if !is_link || tag.FileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err(Error::Denied);
    }
    let target = std::fs::read_link(&full)?;
    let target = target.to_str().ok_or(Error::Other)?.replace('\\', "/");
    let target = target.trim_start_matches("//?/");
    let is_full = target.as_bytes().get(1) == Some(&b':');
    if !is_full && target.starts_with('/') {
        // On another computer, or a drive without a letter.
        return Err(Error::Denied);
    }
    let mut parts: Vec<&str> = match is_full {
        true => Vec::new(),
        false => crate::path::parent(path).split('/').collect(),
    };
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => drop(parts.pop()),
            part => parts.push(part),
        }
    }
    Ok(parts.join("/").into_bytes())
}

/// Makes a junction, which leads to a folder on a drive of this computer. Unlike other
/// links, everybody may make those.
pub fn make_folder_link(path: &str, target: &[u8]) -> Result<()> {
    /// The mark of a junction.
    const JUNCTION: u32 = 0xA000_0003;
    let target = std::str::from_utf8(target).map_err(|_| Error::Other)?;
    if target.as_bytes().get(1) != Some(&b':') {
        return Err(Error::Denied);
    }
    let target = target.replace('/', "\\");
    let zero_ended = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };
    let (real, shown) = (zero_ended(&format!(r"\??\{target}")), zero_ended(&target));
    // Lengths are in bytes, and leave out the zero.
    let bytes = |text: &[u16]| (text.len() * 2) as u16;
    let names = [0, bytes(&real) - 2, bytes(&real), bytes(&shown) - 2];
    let names = names.iter().chain(&real).chain(&shown);
    let names: Vec<u8> = names.flat_map(|unit| unit.to_le_bytes()).collect();
    let mut data = JUNCTION.to_le_bytes().to_vec();
    data.extend((names.len() as u16).to_le_bytes());
    data.extend([0, 0]);
    data.extend(names);
    if data.len() > MAXIMUM_REPARSE_DATA_BUFFER_SIZE as usize {
        return Err(Error::Other);
    }
    mkdir(path)?;
    let made = control_folder(path, FSCTL_SET_REPARSE_POINT, &data);
    if made.is_err() {
        let _ = remove_dir(path);
    }
    made
}

/// Only the link goes, not what it leads to.
pub fn remove_folder_link(path: &str) -> Result<()> {
    remove_dir(path)
}

/// Has the drive compress each file that is made in the folder from now on. Only NTFS
/// can do that.
pub fn compress_what_comes(path: &str) -> Result<()> {
    let format = COMPRESSION_FORMAT_DEFAULT.to_le_bytes();
    control_folder(path, FSCTL_SET_COMPRESSION, &format)
}

fn control_folder(path: &str, code: u32, input: &[u8]) -> Result<()> {
    let folder = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(system_path(path))?;
    let mut length = 0;
    // SAFETY: the handle is open, the system only reads as many bytes of input as it
    // has, and nothing is written but the length, which outlives the call.
    let ok = unsafe {
        DeviceIoControl(
            folder.as_raw_handle(),
            code,
            input.as_ptr().cast(),
            input.len() as u32,
            std::ptr::null_mut(),
            0,
            &mut length,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 { Err(last_error()) } else { Ok(()) }
}

fn clear_read_only(path: &Path) {
    if let Ok(found) = std::fs::symlink_metadata(path) {
        let mut permissions = found.permissions();
        if permissions.readonly() {
            #[allow(clippy::permissions_set_readonly_false)] // There is no "everyone" here.
            permissions.set_readonly(false);
            let _ = std::fs::set_permissions(path, permissions);
        }
    }
}

/// With Sync::Full the new name is permanent once this returns.
pub fn rename(from: &str, to: &str, sync: Sync) -> Result<()> {
    let target = system_path(to);
    let (from, to) = (wide(&system_path(from)), wide(&target));
    let through = match sync {
        Sync::Full => MOVEFILE_WRITE_THROUGH,
        Sync::None | Sync::Batch => 0,
    };
    retry(|| {
        // std does not write the new name through to the drive.
        // SAFETY: both are texts that end in a zero and outlive the call.
        let ok = unsafe {
            MoveFileExW(
                from.as_ptr(),
                to.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | through,
            )
        };
        if ok != 0 {
            return Ok(());
        }
        let err = last_error();
        if matches!(err, Error::Denied | Error::Busy) {
            clear_read_only(&target);
        }
        Err(err)
    })
}

pub fn remove(path: &str) -> Result<()> {
    let path = system_path(path);
    retry(|| {
        std::fs::remove_file(&path).map_err(|err| {
            let err = Error::from(err);
            if matches!(err, Error::Denied | Error::Busy) {
                clear_read_only(&path);
            }
            err
        })
    })
}

pub fn remove_dir(path: &str) -> Result<()> {
    let path = system_path(path);
    retry(|| {
        std::fs::remove_dir(&path).map_err(|err| {
            let err = Error::from(err);
            if matches!(err, Error::Denied | Error::Busy) {
                clear_read_only(&path);
            }
            err
        })
    })
}

pub fn mkdir(path: &str) -> Result<()> {
    Ok(std::fs::create_dir(system_path(path))?)
}

/// NTFS keeps folder changes in its own journal, and renames here are written
/// through.
pub fn sync_dir(_path: &str) -> Result<()> {
    Ok(())
}

/// Each file has to be synced on its own.
pub const CAN_SYNC_DRIVE: bool = false;

pub fn sync_drive(_path: &str) -> Result<()> {
    Err(Error::Other)
}

pub fn read_exactly_at(file: &File, mut into: &mut [u8], mut offset: u64) -> std::io::Result<()> {
    while !into.is_empty() {
        let n = file.seek_read(into, offset)?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        into = &mut into[n..];
        offset += n as u64;
    }
    Ok(())
}

pub fn write_all_at(file: &File, mut data: &[u8], mut offset: u64) -> std::io::Result<()> {
    while !data.is_empty() {
        let n = file.seek_write(data, offset)?;
        if n == 0 {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        data = &data[n..];
        offset += n as u64;
    }
    Ok(())
}

/// A folder and its copy.
pub struct FolderPair {
    from: String,
    to: String,
}

impl FolderPair {
    pub fn open(from: &str, to: &str) -> Result<FolderPair> {
        Ok(FolderPair {
            from: from.to_owned(),
            to: to.to_owned(),
        })
    }

    /// The folder with this name in both. It is made in the copy.
    pub fn enter(&self, name: &str) -> Result<FolderPair> {
        let inside = FolderPair {
            from: format!("{}/{name}", self.from),
            to: format!("{}/{name}", self.to),
        };
        match mkdir(&inside.to) {
            Ok(()) | Err(Error::Exists) => Ok(inside),
            Err(err) => Err(err),
        }
    }

    /// Copies a file with its time of change. On a Dev Drive, new versions of
    /// Windows let both share the same place until one changes. Nothing comes
    /// back if it is not as expected, or changes meanwhile; there is no copy
    /// then.
    pub fn copy_file(
        &self,
        name: &str,
        expected: Expected,
        _mode: Mode,
        _buffer: &mut Vec<u8>,
    ) -> Result<Option<GitStat>> {
        let Expected::Seen(seen) = expected else {
            return Ok(None);
        };
        let from = format!("{}/{name}", self.from);
        let to = format!("{}/{name}", self.to);
        if exists_here(&to) {
            return Err(Error::Exists);
        }
        let copied = std::fs::copy(system_path(&from), system_path(&to)).map_err(Error::from);
        let is_same = lstat(&from).is_ok_and(|now| now.same_state(seen));
        match copied {
            Ok(_) if is_same => Ok(Some(GitStat::default())),
            other => {
                let _ = remove(&to);
                match other {
                    Ok(_) | Err(Error::NotFound) => Ok(None),
                    Err(err) => Err(err),
                }
            }
        }
    }

    /// Only for links to folders.
    pub fn copy_link(&self, name: &str, expected: Expected) -> Result<Option<GitStat>> {
        let Expected::Seen(seen) = expected else {
            return Err(Error::Denied);
        };
        let from = format!("{}/{name}", self.from);
        let target = read_folder_link(&from)?;
        if !lstat(&from).is_ok_and(|now| now.same_state(seen)) {
            return Ok(None);
        }
        make_folder_link(&format!("{}/{name}", self.to), &target)?;
        Ok(Some(GitStat::default()))
    }
}

/// Whether files are created faster by one thread than by several.
pub fn wants_one_thread(_path: &str) -> bool {
    false
}

fn exists_here(path: &str) -> bool {
    std::fs::symlink_metadata(system_path(path)).is_ok()
}

/// Whether a folder can get another name while a file in it is open by a name that is
/// elsewhere. ReFS, which Dev Drives have, refuses that. There, a copy takes no more room
/// either, in new versions of Windows.
pub fn can_move_linked_files(file: &File) -> bool {
    let mut name = [0u16; 16];
    // SAFETY: the handle is open, and the system writes at most as many characters into
    // the name as it has. The other parts are not asked for.
    let ok = unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            name.as_mut_ptr(),
            name.len() as u32,
        )
    };
    ok == 0
        || !name
            .iter()
            .copied()
            .eq("ReFS\0".encode_utf16().chain([0; 11]))
}

/// Makes the file look as if it was written now.
pub fn touch(path: &str) -> Result<()> {
    let file = OpenOptions::new().write(true).open(system_path(path))?;
    Ok(file.set_modified(std::time::SystemTime::now())?)
}

pub fn remove_all(path: &str) -> Result<()> {
    Ok(std::fs::remove_dir_all(system_path(path))?)
}

/// There are no such permissions here.
pub fn set_mode(_path: &str, _mode: u32) -> Result<()> {
    Ok(())
}

/// Makes the standard pipes of this program stay here. Windows gives every
/// inheritable handle to a child, so a program started in the background would
/// otherwise keep the pipes of a command that has already ended.
pub fn keep_own_pipes() {
    use std::os::windows::io::AsRawHandle;
    let pipes = [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ];
    for pipe in pipes {
        if pipe.is_null() {
            continue;
        }
        // SAFETY: this only changes a flag of the handle, and one that is not
        // valid is refused.
        unsafe { win::SetHandleInformation(pipe, win::HANDLE_FLAG_INHERIT, 0) };
    }
}

/// What a program that goes on after this one needs: no window, and none of
/// the pipes of this one. Whoever reads those would else wait for it too.
pub fn detach(command: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    keep_own_pipes();
    command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
}

/// The ports at which any program listens, for one address or for all of them. Trying to get
/// a port does not show that here: Windows gives it also to who wants it for this computer
/// only, and asks the user about the firewall if it is for all addresses.
pub fn ports_in_use() -> HashSet<u16> {
    // The words in a row before the one with the port, and all of them.
    let v4 = (AF_INET, 2, size_of::<MIB_TCPROW_OWNER_PID>() / 4);
    let v6 = (AF_INET6, 5, size_of::<MIB_TCP6ROW_OWNER_PID>() / 4);
    let ports = [v4, v6].map(|(family, at, width)| {
        let table = listeners(u32::from(family));
        let count = table.first().map_or(0, |count| *count as usize);
        let rows = table.get(1..).unwrap_or_default().chunks_exact(width);
        // The first two bytes of the word hold the port, the higher one first.
        let ports = rows.take(count).map(|row| u16::from_be(row[at] as u16));
        ports.collect::<Vec<_>>()
    });
    ports.into_iter().flatten().collect()
}

/// A number of rows, and the rows. Nothing if the system does not tell.
fn listeners(family: u32) -> Vec<u32> {
    let mut table: Vec<u32> = vec![0; 1024];
    // Others can start to listen between two calls.
    for _ in 0..8 {
        let mut size = size_of_val(&table[..]) as u32;
        // SAFETY: the system writes at most size bytes into the table, or says how many
        // it needs.
        let answer = unsafe {
            GetExtendedTcpTable(
                table.as_mut_ptr().cast(),
                &raw mut size,
                0,
                family,
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        match answer {
            win::NO_ERROR => return table,
            win::ERROR_INSUFFICIENT_BUFFER => table = vec![0; size as usize / 4 + 1024],
            _ => break,
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn a_port_is_in_use_as_long_as_somebody_listens() {
        for address in ["127.0.0.1:0", "[::1]:0"] {
            let Ok(listener) = TcpListener::bind(address) else {
                continue;
            };
            let port = listener.local_addr().unwrap().port();
            assert!(ports_in_use().contains(&port), "{address} {port}");
            drop(listener);
            assert!(!ports_in_use().contains(&port), "{address} {port}");
        }
    }
}
