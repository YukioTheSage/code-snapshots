//! Linux and macOS.

use super::{
    DirEntry, Error, Expected, GitStat, Mode, Overwrite, Result, Stat, StatKind, Sync, write_all,
};
use compact_str::CompactString;
use rayon::prelude::*;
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
            Errno::NOSPC | Errno::DQUOT => Error::Full,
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

/// The permissions that the user wants no new file to have. A clone has those of
/// the original instead.
#[cfg(target_os = "macos")]
fn forbidden() -> sys::Mode {
    use std::sync::OnceLock;
    static FORBIDDEN: OnceLock<sys::Mode> = OnceLock::new();
    // It can only be asked for by setting it.
    *FORBIDDEN.get_or_init(|| {
        let mode = rustix::process::umask(sys::Mode::from_raw_mode(0o077));
        rustix::process::umask(mode);
        mode
    })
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

/// Windows treats links to folders in another way.
pub use {
    make_link as make_folder_link, read_link as read_folder_link, remove as remove_folder_link,
};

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

/// Also used by macOS, whose file systems share the data of a copy.
#[allow(clippy::unnecessary_cast)]
fn git_stat(st: &sys::Stat) -> GitStat {
    GitStat {
        ctime: [st.st_ctime as u32, st.st_ctime_nsec as u32],
        mtime: [st.st_mtime as u32, st.st_mtime_nsec as u32],
        inode: st.st_ino as u32,
        uid: st.st_uid as u32,
        gid: st.st_gid as u32,
        size: st.st_size as u32,
        device: st.st_dev as u32,
    }
}

impl Expected<'_> {
    fn is(&self, st: &sys::Stat) -> bool {
        match self {
            // The number of a drive can change when the computer starts.
            Expected::Git(seen) => {
                **seen
                    == GitStat {
                        device: seen.device,
                        ..git_stat(st)
                    }
            }
            Expected::Seen(seen) => {
                let now = Stat::from(*st);
                now.same_state(seen) && now.ctime == seen.ctime
            }
        }
    }
}

/// A folder and its copy, both open, so that the system does not have to find
/// them again for every file.
pub struct FolderPair {
    from: File,
    to: File,
}

impl FolderPair {
    pub fn open(from: &str, to: &str) -> Result<FolderPair> {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY;
        Ok(FolderPair {
            from: open(from, flags, sys::Mode::empty())?,
            to: open(to, flags, sys::Mode::empty())?,
        })
    }

    /// The folder with this name in both. It is made in the copy.
    pub fn enter(&self, name: &str) -> Result<FolderPair> {
        match sys::mkdirat(&self.to, name, sys::Mode::from_raw_mode(0o777)) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(err) => return Err(err.into()),
        }
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let open = |dir: &File| sys::openat(dir, name, flags, sys::Mode::empty());
        Ok(FolderPair {
            from: open(&self.from)?.into(),
            to: open(&self.to)?.into(),
        })
    }

    /// Copies a file with its time of change, so that build tools see that
    /// nothing is new. Nothing comes back if it is not as expected, or changes
    /// meanwhile; there is no copy then.
    pub fn copy_file(
        &self,
        name: &str,
        expected: Expected,
        mode: Mode,
        buffer: &mut Vec<u8>,
    ) -> Result<Option<GitStat>> {
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let from = match sys::openat(&self.from, name, flags, sys::Mode::empty()) {
            Ok(file) => File::from(file),
            Err(Errno::NOENT | Errno::LOOP) => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        let before = sys::fstat(&from)?;
        if !Stat::from(before).is_file() || !expected.is(&before) {
            return Ok(None);
        }
        let to = self.copy_content(&from, &before, name, mode, buffer)?;
        let finish = || {
            let times = sys::Timestamps {
                last_access: sys::Timespec {
                    tv_sec: 0,
                    tv_nsec: sys::UTIME_NOW as _,
                },
                last_modification: sys::Timespec {
                    tv_sec: before.st_mtime as _,
                    tv_nsec: before.st_mtime_nsec as _,
                },
            };
            sys::futimens(&to, &times)?;
            let after = sys::fstat(&to)?;
            let is_whole = after.st_size == before.st_size && expected.is(&sys::fstat(&from)?);
            Ok(is_whole.then(|| git_stat(&after)))
        };
        let copied = finish();
        if !matches!(copied, Ok(Some(_))) {
            let _ = sys::unlinkat(&self.to, name, AtFlags::empty());
        }
        copied
    }

    fn copy_content(
        &self,
        from: &File,
        stat: &sys::Stat,
        name: &str,
        mode: Mode,
        buffer: &mut Vec<u8>,
    ) -> Result<File> {
        #[cfg(target_os = "macos")]
        if sys::fclonefileat(from, &self.to, name, sys::CloneFlags::empty()).is_ok() {
            let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let finish = || {
                let to = File::from(sys::openat(&self.to, name, flags, sys::Mode::empty())?);
                if mode == Mode::File || mode == Mode::Program {
                    sys::fchmod(&to, new_mode(mode) & !forbidden())?;
                }
                Ok(to)
            };
            return finish().inspect_err(|_: &Error| {
                let _ = sys::unlinkat(&self.to, name, AtFlags::empty());
            });
        }
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let to = File::from(sys::openat(&self.to, name, flags, new_mode(mode))?);
        let mut fill = || {
            if stat.st_size > 0 && !share_data(from, &to, stat) {
                copy_bytes(from, &to, buffer)?;
            }
            if let Mode::Exact(mode) = mode {
                sys::fchmod(&to, sys::Mode::from_raw_mode(mode as sys::RawMode))?;
            }
            Ok(())
        };
        match fill() {
            Ok(()) => Ok(to),
            Err(err) => {
                let _ = sys::unlinkat(&self.to, name, AtFlags::empty());
                Err(err)
            }
        }
    }

    /// Copies a link as it is.
    pub fn copy_link(&self, name: &str, expected: Expected) -> Result<Option<GitStat>> {
        let look = |dir: &File| sys::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW);
        let before = match look(&self.from) {
            Ok(st) if Stat::from(st).kind == StatKind::Link && expected.is(&st) => st,
            Ok(_) | Err(Errno::NOENT) => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        let target = sys::readlinkat(&self.from, name, Vec::new())?;
        if target.as_bytes().len() as u64 != before.st_size as u64 {
            return Ok(None);
        }
        sys::symlinkat(target.as_c_str(), &self.to, name)?;
        Ok(Some(git_stat(&look(&self.to)?)))
    }
}

/// Lets the copy use the same place on the drive until one of the two changes.
/// Few file systems can. Once one refuses, no other file on it is tried.
#[cfg(target_os = "linux")]
fn share_data(from: &File, to: &File, stat: &sys::Stat) -> bool {
    use std::sync::atomic::{AtomicU64, Ordering};
    /// The number of its drive. No drive with files has 0.
    static REFUSED: AtomicU64 = AtomicU64::new(0);
    if REFUSED.load(Ordering::Relaxed) == stat.st_dev {
        return false;
    }
    let done = sys::ioctl_ficlone(to, from);
    // Between two drives it never works, which says nothing about this one.
    if done.is_err_and(|err| err != Errno::XDEV) {
        REFUSED.store(stat.st_dev, Ordering::Relaxed);
    }
    done.is_ok()
}

#[cfg(not(target_os = "linux"))]
fn share_data(_from: &File, _to: &File, _stat: &sys::Stat) -> bool {
    false
}

/// Whether files are created faster by one thread than by several. On Btrfs all
/// of them wait for the same lock: 10,000 files took 230 ms with one thread
/// and 400 ms with four.
#[cfg(target_os = "linux")]
pub fn wants_one_thread(path: &str) -> bool {
    const BTRFS: u64 = 0x9123_683e;
    // The type of this number differs between processors.
    #[allow(clippy::unnecessary_cast)]
    sys::statfs(path).is_ok_and(|found| found.f_type as u64 & 0xffff_ffff == BTRFS)
}

#[cfg(not(target_os = "linux"))]
pub fn wants_one_thread(_path: &str) -> bool {
    false
}

fn copy_bytes(mut from: &File, to: &File, buffer: &mut Vec<u8>) -> Result<()> {
    use std::io::Read;
    buffer.resize(256 * 1024, 0);
    loop {
        match from.read(buffer) {
            Ok(0) => return Ok(()),
            Ok(n) => write_all(to, &buffer[..n])?,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err.into()),
        }
    }
}

/// Whether a folder can get another name while a file in it is open by a name that is
/// elsewhere.
pub fn can_move_linked_files(_file: &File) -> bool {
    true
}

/// Makes the file look as if it was written now.
pub fn touch(path: &str) -> Result<()> {
    let file = open(path, OFlags::WRONLY | OFlags::NOFOLLOW, sys::Mode::empty())?;
    Ok(file.set_modified(std::time::SystemTime::now())?)
}

/// Deletes a folder with several threads. Each waits for the drive most of the time, so
/// there are more than cores.
pub fn remove_all(path: &str) -> Result<()> {
    if wants_one_thread(path) {
        return Ok(std::fs::remove_dir_all(path)?);
    }
    let threads = (crate::util::cores() * 2).clamp(2, 8);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build();
    let Ok(pool) = pool else {
        return Ok(std::fs::remove_dir_all(path)?);
    };
    pool.install(|| empty(open_folder(sys::CWD, path)?))?;
    Ok(sys::rmdir(path)?)
}

fn open_folder(above: impl std::os::fd::AsFd, name: impl rustix::path::Arg) -> Result<File> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    Ok(sys::openat(above, name, flags, sys::Mode::empty())?.into())
}

/// Deletes all that is in an open folder. Everything is named from there, so that nobody
/// can lead this elsewhere with a link.
fn empty(dir: File) -> Result<()> {
    let is_gone = |result: rustix::io::Result<()>| match result {
        Err(Errno::NOENT) => Ok(()),
        other => other,
    };
    let mut folders = Vec::new();
    for item in sys::Dir::read_from(&dir)? {
        let item = item?;
        let name = item.file_name();
        if name == c"." || name == c".." {
            continue;
        }
        let mut kind = item.file_type();
        if kind == FileType::Unknown {
            let stat = sys::statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
            kind = FileType::from_raw_mode(stat.st_mode);
        }
        if kind == FileType::Directory {
            folders.push(name.to_owned());
        } else {
            is_gone(sys::unlinkat(&dir, name, AtFlags::empty()))?;
        }
    }
    folders.par_iter().with_max_len(1).try_for_each(|name| {
        empty(open_folder(&dir, name)?)?;
        Ok(is_gone(sys::unlinkat(&dir, name, AtFlags::REMOVEDIR))?)
    })
}

pub fn set_mode(path: &str, mode: u32) -> Result<()> {
    Ok(sys::chmod(
        path,
        sys::Mode::from_raw_mode(mode as sys::RawMode),
    )?)
}

/// On Unix a child does not keep the pipes of this program unless it is given them.
pub fn keep_own_pipes() {}

/// What a program that goes on after this one needs: a key that stops this one
/// must not stop it.
pub fn detach(command: &mut std::process::Command) {
    std::os::unix::process::CommandExt::process_group(command, 0);
}
