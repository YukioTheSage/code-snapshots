//! The parts of the file system the program needs. Paths are full paths, as in
//! the Odin version, so both make the same system calls.

use compact_str::CompactString;
use rustix::fd::{AsFd, OwnedFd};
use rustix::fs::{self as sys, AtFlags, FileType, Mode, OFlags, RawDir, Stat as RawStat};
use rustix::io::Errno;
use std::mem::MaybeUninit;

pub type Fs<T> = Result<T, Errno>;

/// mode 0 means the usual permissions for a new file, MODE_EXEC the usual
/// ones for a new program.
pub const MODE_EXEC: u32 = u32::MAX;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum StatKind {
    #[default]
    None,
    File,
    Dir,
    Link,
    Other,
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Stat {
    pub kind: StatKind,
    pub exec: bool,
    pub mode: u32,
    pub size: i64,
    pub mtime: i64,
    pub ctime: i64,
    pub inode: u64,
}

impl Stat {
    pub fn same_state(&self, other: &Stat) -> bool {
        self.kind == other.kind
            && self.exec == other.exec
            && self.size == other.size
            && self.mtime == other.mtime
            && self.inode == other.inode
    }
}

impl From<RawStat> for Stat {
    fn from(st: RawStat) -> Stat {
        let kind = match FileType::from_raw_mode(st.st_mode) {
            FileType::RegularFile => StatKind::File,
            FileType::Directory => StatKind::Dir,
            FileType::Symlink => StatKind::Link,
            _ => StatKind::Other,
        };
        Stat {
            kind,
            exec: kind == StatKind::File && st.st_mode & 0o100 != 0,
            mode: st.st_mode & 0o777,
            size: st.st_size,
            mtime: st.st_mtime as i64 * 1_000_000_000 + st.st_mtime_nsec as i64,
            ctime: st.st_ctime as i64 * 1_000_000_000 + st.st_ctime_nsec as i64,
            inode: st.st_ino,
        }
    }
}

pub struct DirEntry {
    /// Err holds a name that is not valid text.
    pub name: Result<CompactString, String>,
    pub stat: Fs<Stat>,
}

pub fn missing(err: Errno) -> bool {
    err == Errno::NOENT || err == Errno::NOTDIR
}

pub fn error_text(err: Errno) -> &'static str {
    match err {
        Errno::NOENT | Errno::NOTDIR => "not found",
        Errno::ACCESS | Errno::PERM | Errno::ROFS => "permission denied",
        Errno::EXIST => "already exists",
        Errno::NOTEMPTY => "folder is not empty",
        Errno::XDEV => "on another drive",
        Errno::BUSY | Errno::TXTBSY | Errno::AGAIN => "in use by another program",
        Errno::LOOP => "is a link",
        _ => "the system reported an error",
    }
}

pub fn lstat(path: &str) -> Fs<Stat> {
    sys::lstat(path).map(Stat::from)
}

pub fn stat(path: &str) -> Fs<Stat> {
    sys::stat(path).map(Stat::from)
}

pub fn list(path: &str) -> Fs<Vec<DirEntry>> {
    let fd = sys::open(
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let mut buffer = [MaybeUninit::<u8>::uninit(); 32 * 1024];
    let mut entries = Vec::new();
    let mut dir = RawDir::new(&fd, &mut buffer);
    while let Some(item) = dir.next() {
        let item = item?;
        let raw = item.file_name();
        if raw == c"." || raw == c".." {
            continue;
        }
        entries.push(DirEntry {
            name: CompactString::from_utf8(raw.to_bytes())
                .map_err(|_| raw.to_string_lossy().into_owned()),
            stat: sys::statat(&fd, raw, AtFlags::SYMLINK_NOFOLLOW).map(Stat::from),
        });
    }
    Ok(entries)
}

/// Reads a file into `data`, which can be used again for the next one. Returns
/// the state of the file as it was once everything had been read.
pub fn read_into(path: &str, data: &mut Vec<u8>) -> Fs<Stat> {
    let fd = sys::open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    )?;
    let before = sys::fstat(&fd)?;
    if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile {
        return Err(Errno::INVAL);
    }
    data.clear();
    data.reserve(before.st_size as usize + 1);
    loop {
        if data.len() == data.capacity() {
            data.reserve(data.len());
        }
        match rustix::io::read(&fd, rustix::buffer::spare_capacity(data)) {
            Ok(0) => break,
            Ok(_) | Err(Errno::INTR) => {}
            Err(err) => return Err(err),
        }
    }
    Ok(sys::fstat(&fd)?.into())
}

pub fn read(path: &str) -> Fs<Vec<u8>> {
    let mut data = Vec::new();
    read_into(path, &mut data)?;
    Ok(data)
}

/// The trimmed text of a small file, or nothing.
pub fn read_text(path: &str) -> String {
    read(path)
        .ok()
        .and_then(|data| String::from_utf8(data).ok())
        .map(|text| text.trim().to_owned())
        .unwrap_or_default()
}

fn new_mode(mode: u32) -> Mode {
    Mode::from_raw_mode(if mode == MODE_EXEC { 0o777 } else { 0o666 })
}

pub fn write(path: &str, data: &[u8], mode: u32, sync: bool) -> Fs<()> {
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::TRUNC | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    finish(sys::open(path, flags, new_mode(mode))?, data, mode, sync)
}

/// Creates a file that must not exist yet.
pub fn create(path: &str, data: &[u8], mode: u32) -> Fs<()> {
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    finish(sys::open(path, flags, new_mode(mode))?, data, mode, false)
}

pub enum Overwrite {
    Done,
    /// The file is no longer the one that was expected. It was not touched.
    Changed,
    /// It has to be replaced instead. It was not touched.
    NotPossible,
}

/// Writes over a file that exists. Not possible when it has a second name that
/// must keep the old content, is running, or cannot be opened. The check and
/// the write use one open file, so it cannot be swapped for another in between.
pub fn overwrite(path: &str, data: &[u8], expected: &Stat) -> Fs<Overwrite> {
    let flags = OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let Ok(fd) = sys::open(path, flags, Mode::empty()) else {
        return Ok(Overwrite::NotPossible);
    };
    match sys::fstat(&fd) {
        Ok(st) if st.st_nlink == 1 && FileType::from_raw_mode(st.st_mode) == FileType::RegularFile => {
            if !Stat::from(st).same_state(expected) {
                return Ok(Overwrite::Changed);
            }
        }
        _ => return Ok(Overwrite::NotPossible),
    }
    write_all(&fd, data)?;
    sys::ftruncate(&fd, data.len() as u64)?;
    finish(fd, &[], 0, false)?;
    Ok(Overwrite::Done)
}

fn write_all(fd: &OwnedFd, mut rest: &[u8]) -> Fs<()> {
    while !rest.is_empty() {
        let mut chunk = rest;
        if cfg!(feature = "crash-test") {
            chunk = &rest[..rest.len().min(700)];
            crate::crash_point();
        }
        match rustix::io::write(fd, chunk) {
            Ok(n) => rest = &rest[n..],
            Err(Errno::INTR) => {}
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

fn finish(fd: OwnedFd, data: &[u8], mode: u32, sync: bool) -> Fs<()> {
    write_all(&fd, data)?;
    if mode != 0 && mode != MODE_EXEC {
        sys::fchmod(&fd, Mode::from_raw_mode(mode))?;
    }
    if sync {
        sys::fsync(&fd)?;
    }
    Ok(())
}

pub fn read_link(path: &str) -> Fs<Vec<u8>> {
    sys::readlink(path, Vec::new()).map(|target| target.into_bytes())
}

pub fn make_link(path: &str, target: &[u8]) -> Fs<()> {
    sys::symlink(target, path)
}

pub fn rename(from: &str, to: &str) -> Fs<()> {
    sys::rename(from, to)
}

pub fn remove(path: &str) -> Fs<()> {
    sys::unlink(path)
}

pub fn remove_dir(path: &str) -> Fs<()> {
    sys::rmdir(path)
}

pub fn mkdir(path: &str) -> Fs<()> {
    sys::mkdir(path, Mode::from_raw_mode(0o777))
}

pub fn make_dirs(path: &str) -> Fs<()> {
    if let Ok(found) = stat(path) {
        return if found.kind == StatKind::Dir { Ok(()) } else { Err(Errno::EXIST) };
    }
    let parent = parent_path(path);
    if !parent.is_empty() {
        make_dirs(parent)?;
    }
    match mkdir(path) {
        Err(Errno::EXIST) => Ok(()),
        other => other,
    }
}

pub fn sync_dir(path: &str) -> Fs<()> {
    sys::fsync(sys::open(path, OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty())?)
}

/// Makes everything on the drive that holds path permanent.
pub fn sync_drive(path: &str) -> Fs<()> {
    sys::syncfs(sys::open(path, OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty())?)
}

/// Writes a small file so that a reader sees the old or the new version, never
/// a mix, and the new version survives a power cut.
pub fn write_safely(path: &str, data: &[u8], tmp_dir: &str) -> Fs<()> {
    let tmp = format!("{tmp_dir}/{}", random_name());
    let result = write(&tmp, data, 0, true).and_then(|()| {
        crate::crash_point();
        rename(&tmp, path)
    });
    if result.is_err() {
        let _ = remove(&tmp);
        return result;
    }
    crate::crash_point();
    sync_dir(parent_path(path))
}

pub fn random_hex<const N: usize>() -> String {
    let mut bytes = [0u8; N];
    let mut done = 0;
    while done < N {
        match rustix::rand::getrandom(&mut bytes[done..], rustix::rand::GetRandomFlags::empty()) {
            Ok(n) => done += n,
            Err(Errno::INTR) => {}
            Err(err) => panic!("no random numbers: {err}"),
        }
    }
    crate::store::hex(&bytes)
}

pub fn random_name() -> String {
    format!("t-{}", random_hex::<8>())
}

pub fn try_lock(fd: impl AsFd) -> bool {
    sys::flock(fd, sys::FlockOperation::NonBlockingLockExclusive).is_ok()
}

pub fn open_lock(path: &str) -> Fs<OwnedFd> {
    let flags = OFlags::RDWR | OFlags::CREATE | OFlags::CLOEXEC | OFlags::NOFOLLOW;
    sys::open(path, flags, Mode::from_raw_mode(0o644))
}

pub fn join(a: &str, b: &str) -> String {
    if a.is_empty() || b.is_empty() {
        return [a, b].concat();
    }
    [a, "/", b].concat()
}

pub fn parent_path(path: &str) -> &str {
    path.rfind('/').map_or("", |i| &path[..i])
}

pub fn base_name(path: &str) -> &str {
    path.rfind('/').map_or(path, |i| &path[i + 1..])
}

/// Whether path is dir itself or something inside it. The empty dir is the root.
pub fn is_under(path: &str, dir: &str) -> bool {
    dir.is_empty()
        || path
            .strip_prefix(dir)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

pub fn valid_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && !name.contains(['/', '\0'])
}

pub fn is_git_name(name: &str) -> bool {
    name.eq_ignore_ascii_case(".git")
}
