//! Linux and macOS.

use super::{DirEntry, Error, Mode, Overwrite, Result, Stat, StatKind, Sync, write_all};
use compact_str::CompactString;
use rustix::fs::{self as sys, AtFlags, FileType, OFlags};
use rustix::io::Errno;
use std::fs::File;
use std::os::unix::fs::FileExt;

impl From<Errno> for Error {
    fn from(err: Errno) -> Error {
        match err {
            Errno::NOENT | Errno::NOTDIR => Error::NotFound,
            Errno::ACCESS | Errno::PERM | Errno::ROFS => Error::Denied,
            Errno::EXIST => Error::Exists,
            Errno::NOTEMPTY => Error::NotEmpty,
            Errno::XDEV => Error::CrossDevice,
            Errno::BUSY | Errno::TXTBSY | Errno::AGAIN => Error::Busy,
            Errno::LOOP => Error::IsLink,
            _ => Error::Other,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Error {
        Errno::from_io_error(&err).map_or(Error::Other, Error::from)
    }
}

// The types of these fields differ between systems.
#[allow(clippy::unnecessary_cast)]
impl From<sys::Stat> for Stat {
    fn from(st: sys::Stat) -> Stat {
        let kind = match FileType::from_raw_mode(st.st_mode) {
            FileType::RegularFile => StatKind::File,
            FileType::Directory => StatKind::Dir,
            FileType::Symlink => StatKind::Link,
            _ => StatKind::Other,
        };
        Stat {
            kind,
            exec: kind == StatKind::File && st.st_mode & 0o100 != 0,
            mode: (st.st_mode & 0o777) as u32,
            size: st.st_size,
            mtime: st.st_mtime as i64 * 1_000_000_000 + st.st_mtime_nsec as i64,
            ctime: st.st_ctime as i64 * 1_000_000_000 + st.st_ctime_nsec as i64,
            inode: st.st_ino as u64,
        }
    }
}

/// A store keeps its packs open, and macOS lets a program open only 256 files
/// unless it asks for more.
pub fn allow_many_open_files() {
    use rustix::process::{Resource, getrlimit, setrlimit};
    // macOS refuses more than this.
    const ENOUGH: u64 = 10240;
    let mut limit = getrlimit(Resource::Nofile);
    if limit.current.is_some_and(|current| current < ENOUGH) {
        limit.current = Some(limit.maximum.map_or(ENOUGH, |most| most.min(ENOUGH)));
        let _ = setrlimit(Resource::Nofile, limit);
    }
}

/// Looks at the path itself, not at what a link points to.
pub fn lstat(path: &str) -> Result<Stat> {
    Ok(sys::lstat(path)?.into())
}

/// Follows links.
pub fn stat(path: &str) -> Result<Stat> {
    Ok(sys::stat(path)?.into())
}

fn open(path: &str, flags: OFlags, mode: sys::Mode) -> Result<File> {
    Ok(sys::open(path, flags | OFlags::CLOEXEC, mode)?.into())
}

pub fn list(path: &str) -> Result<Vec<DirEntry>> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW;
    let dir = open(path, flags, sys::Mode::empty())?;
    let mut entries = Vec::new();
    let mut add = |raw: &std::ffi::CStr| {
        if raw != c"." && raw != c".." {
            entries.push(DirEntry {
                name: CompactString::from_utf8(raw.to_bytes())
                    .map_err(|_| raw.to_string_lossy().into_owned()),
                stat: sys::statat(&dir, raw, AtFlags::SYMLINK_NOFOLLOW)
                    .map(Stat::from)
                    .map_err(Error::from),
            });
        }
    };
    #[cfg(target_os = "linux")]
    {
        let mut buffer = [std::mem::MaybeUninit::<u8>::uninit(); 32 * 1024];
        let mut items = sys::RawDir::new(&dir, &mut buffer);
        while let Some(item) = items.next() {
            add(item?.file_name());
        }
    }
    #[cfg(not(target_os = "linux"))]
    for item in sys::Dir::read_from(&dir)? {
        add(item?.file_name());
    }
    Ok(entries)
}

/// Reads a file into `data`, which can be used again for the next one. Returns
/// the state of the file as it was once everything had been read.
pub fn read_into(path: &str, data: &mut Vec<u8>) -> Result<Stat> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let file = open(path, flags, sys::Mode::empty())?;
    let before = Stat::from(sys::fstat(&file)?);
    if !before.is_file() {
        return Err(Error::Other);
    }
    data.clear();
    data.reserve(before.size as usize + 1);
    loop {
        if data.len() == data.capacity() {
            data.reserve(data.len());
        }
        match rustix::io::read(&file, rustix::buffer::spare_capacity(data)) {
            Ok(0) => break,
            Ok(_) | Err(Errno::INTR) => {}
            Err(err) => return Err(err.into()),
        }
    }
    Ok(sys::fstat(&file)?.into())
}

fn new_mode(mode: Mode) -> sys::Mode {
    sys::Mode::from_raw_mode(if mode == Mode::Program { 0o777 } else { 0o666 })
}

/// Creates a file, or replaces all that is in it.
pub fn write(path: &str, data: &[u8], mode: Mode, sync: Sync) -> Result<()> {
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::TRUNC | OFlags::NOFOLLOW;
    finish(&open(path, flags, new_mode(mode))?, data, mode, sync)
}

/// Creates a file that must not exist yet.
pub fn create(path: &str, data: &[u8], mode: Mode, sync: Sync) -> Result<()> {
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW;
    finish(&open(path, flags, new_mode(mode))?, data, mode, sync)
}

/// Writes over a file that exists, which is much faster than replacing it. Not
/// possible when it has a second name that must keep the old content, is
/// running, or cannot be opened.
pub fn overwrite(path: &str, data: &[u8], expected: &Stat, sync: Sync) -> Result<Overwrite> {
    let flags = OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let Ok(file) = open(path, flags, sys::Mode::empty()) else {
        return Ok(Overwrite::NotPossible);
    };
    let found = match sys::fstat(&file) {
        Ok(st) if st.st_nlink == 1 => Stat::from(st),
        _ => return Ok(Overwrite::NotPossible),
    };
    if !found.is_file() {
        return Ok(Overwrite::NotPossible);
    }
    if !found.same_state(expected) {
        return Ok(Overwrite::Changed);
    }
    write_all(&file, data)?;
    if data.len() as i64 != found.size {
        sys::ftruncate(&file, data.len() as u64)?;
    }
    finish(&file, &[], Mode::File, sync)?;
    Ok(Overwrite::Done)
}

fn finish(file: &File, data: &[u8], mode: Mode, sync: Sync) -> Result<()> {
    write_all(file, data)?;
    if let Mode::Exact(mode) = mode {
        sys::fchmod(file, sys::Mode::from_raw_mode(mode as sys::RawMode))?;
    }
    match sync {
        Sync::None => Ok(()),
        Sync::Batch => Ok(sys::fsync(file)?),
        // On macOS this also empties the memory of the drive.
        Sync::Full => Ok(file.sync_all()?),
    }
}

/// Makes a batch permanent. dir is any folder on the same drive.
pub fn finish_batch(dir: &str) -> Result<()> {
    if cfg!(target_os = "linux") {
        // Here every file of the batch was made permanent on its own.
        return Ok(());
    }
    let path = super::temporary_name(dir);
    write(&path, b"x", Mode::File, Sync::Full)?;
    remove(&path)
}

pub fn read_link(path: &str) -> Result<Vec<u8>> {
    Ok(sys::readlink(path, Vec::new())?.into_bytes())
}

pub fn make_link(path: &str, target: &[u8]) -> Result<()> {
    Ok(sys::symlink(target, path)?)
}

/// sync_dir makes the new name permanent.
pub fn rename(from: &str, to: &str, _sync: Sync) -> Result<()> {
    Ok(sys::rename(from, to)?)
}

pub fn remove(path: &str) -> Result<()> {
    Ok(sys::unlink(path)?)
}

pub fn remove_dir(path: &str) -> Result<()> {
    Ok(sys::rmdir(path)?)
}

pub fn mkdir(path: &str) -> Result<()> {
    Ok(sys::mkdir(path, sys::Mode::from_raw_mode(0o777))?)
}

/// Makes names that were added to or removed from a folder permanent.
pub fn sync_dir(path: &str) -> Result<()> {
    let dir = open(path, OFlags::RDONLY, sys::Mode::empty())?;
    Ok(sys::fsync(&dir)?)
}

/// Whether one call can make everything on a drive permanent. Elsewhere each
/// file has to be synced on its own.
pub const CAN_SYNC_DRIVE: bool = cfg!(target_os = "linux");

/// Makes everything on the drive that holds path permanent.
#[cfg(target_os = "linux")]
pub fn sync_drive(path: &str) -> Result<()> {
    let dir = open(path, OFlags::RDONLY, sys::Mode::empty())?;
    Ok(sys::syncfs(&dir)?)
}

#[cfg(not(target_os = "linux"))]
pub fn sync_drive(_path: &str) -> Result<()> {
    Err(Error::Other)
}

pub fn read_exactly_at(file: &File, into: &mut [u8], offset: u64) -> std::io::Result<()> {
    file.read_exact_at(into, offset)
}

pub fn write_all_at(file: &File, data: &[u8], offset: u64) -> std::io::Result<()> {
    file.write_all_at(data, offset)
}
