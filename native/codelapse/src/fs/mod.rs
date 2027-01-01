//! The parts of the file system the engine needs. unix.rs and windows.rs each
//! provide the same functions.
//!
//! Nothing here follows a link unless it says so, and every write checks and
//! changes one open file, so that nobody can swap it for another in between.

use crate::path::parent;
use crate::util::{crash_point, random_hex};
use compact_str::CompactString;
use std::fmt;
use std::fs::File;
use std::io::Write;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    NotFound,
    Denied,
    Exists,
    NotEmpty,
    CrossDevice,
    Busy,
    IsLink,
    Full,
    Other,
}

impl Error {
    pub fn text(self) -> &'static str {
        match self {
            Error::NotFound => "not found",
            Error::Denied => "permission denied",
            Error::Exists => "already exists",
            Error::NotEmpty => "folder is not empty",
            Error::CrossDevice => "on another drive",
            Error::Busy => "in use by another program",
            Error::IsLink => "is a link",
            Error::Full => "the drive is full",
            Error::Other => "the system reported an error",
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.text())
    }
}

impl std::error::Error for Error {}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum StatKind {
    File,
    Dir,
    Link,
    #[default]
    Other,
}

/// ctime is the time the system itself last recorded a change, which programs
/// cannot set back. Together with inode it catches edits that keep size and
/// mtime the same.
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
    pub fn is_dir(&self) -> bool {
        self.kind == StatKind::Dir
    }

    pub fn is_file(&self) -> bool {
        self.kind == StatKind::File
    }

    /// Whether this is still the file it was, with the same content as far as
    /// can be told without reading it.
    pub fn same_state(&self, other: &Stat) -> bool {
        self.kind == other.kind
            && self.exec == other.exec
            && self.size == other.size
            && self.mtime == other.mtime
            && self.inode == other.inode
    }
}

pub struct DirEntry {
    /// Err holds what can be shown of a name that is not valid text.
    pub name: std::result::Result<CompactString, String>,
    pub stat: Result<Stat>,
}

/// The permissions of a file that is written. Windows has none of these.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Mode {
    /// The usual ones for a new file.
    #[default]
    File,
    /// The usual ones for a new program.
    Program,
    Exact(u32),
}

/// How far written content must have got before a call returns.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sync {
    /// Wherever the system keeps it. Something else makes it permanent.
    None,
    /// On its way: sent to the drive, which may still hold it in its own
    /// memory. finish_batch then makes a whole batch permanent at once.
    Batch,
    /// Permanent.
    Full,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Overwrite {
    Done,
    /// The file is no longer the one that was expected. It was not touched.
    Changed,
    /// It has to be replaced instead. It was not touched.
    NotPossible,
}

/// What git writes down about a file, to see later whether it changed. The
/// numbers are cut to 32 bits, as git does.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct GitStat {
    /// Seconds and nanoseconds.
    pub ctime: [u32; 2],
    pub mtime: [u32; 2],
    pub inode: u32,
    pub uid: u32,
    pub gid: u32,
    pub size: u32,
    pub device: u32,
}

/// The state a file must have to be copied.
#[derive(Clone, Copy, Debug)]
pub enum Expected<'a> {
    /// On Windows no file has it: git copies those there.
    #[cfg_attr(windows, allow(dead_code))]
    Git(&'a GitStat),
    Seen(&'a Stat),
}

pub fn read(path: &str) -> Result<Vec<u8>> {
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

/// Whether there is anything at path, even a link that leads nowhere.
pub fn exists(path: &str) -> bool {
    lstat(path).is_ok()
}

/// Sends everything that was written so far to the drive, where the system can
/// do that at once. Windows only can for administrators.
pub fn sync_all(dir: &str) -> Result<()> {
    if CAN_SYNC_DRIVE {
        return sync_drive(dir);
    }
    #[cfg(target_os = "macos")]
    {
        rustix::fs::sync();
        finish_batch(dir)?;
    }
    Ok(())
}

fn write_all(mut file: &File, mut rest: &[u8]) -> Result<()> {
    while !rest.is_empty() {
        let mut chunk = rest;
        if cfg!(feature = "crash-test") {
            chunk = &rest[..rest.len().min(700)];
            crash_point();
        }
        match file.write(chunk) {
            Ok(0) => return Err(Error::Other),
            Ok(n) => rest = &rest[n..],
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err.into()),
        }
    }
    Ok(())
}

pub fn make_dirs(path: &str) -> Result<()> {
    if let Ok(found) = stat(path) {
        return if found.is_dir() {
            Ok(())
        } else {
            Err(Error::Exists)
        };
    }
    let above = parent(path);
    if !above.is_empty() {
        make_dirs(above)?;
    }
    match mkdir(path) {
        Err(Error::Exists) => Ok(()),
        other => other,
    }
}

/// Writes a small file so that a reader sees the old or the new version, never
/// a mix, and the new version survives a power cut.
pub fn write_safely(path: &str, data: &[u8], tmp_dir: &str, mode: Mode) -> Result<()> {
    replace(path, data, tmp_dir, mode, Sync::Full)?;
    crash_point();
    sync_dir(parent(path))
}

/// The same, but a power cut soon after can bring the old version back.
pub fn write_soon(path: &str, data: &[u8], tmp_dir: &str, mode: Mode) -> Result<()> {
    replace(path, data, tmp_dir, mode, Sync::Batch)
}

fn replace(path: &str, data: &[u8], tmp_dir: &str, mode: Mode, sync: Sync) -> Result<()> {
    Prepared::write(path, data, tmp_dir, mode, sync)?.put_in_place()
}

/// The new version of a small file, written but not in its place yet. If it never
/// gets there, it is deleted.
pub struct Prepared {
    tmp: String,
    path: String,
    sync: Sync,
}

impl Prepared {
    pub fn write(
        path: &str,
        data: &[u8],
        tmp_dir: &str,
        mode: Mode,
        sync: Sync,
    ) -> Result<Prepared> {
        let prepared = Prepared {
            tmp: temporary_name(tmp_dir),
            path: path.to_owned(),
            sync,
        };
        write(&prepared.tmp, data, mode, sync)?;
        Ok(prepared)
    }

    pub fn put_in_place(mut self) -> Result<()> {
        crash_point();
        rename(&self.tmp, &self.path, self.sync)?;
        self.tmp.clear();
        Ok(())
    }
}

impl Drop for Prepared {
    fn drop(&mut self) {
        if !self.tmp.is_empty() {
            let _ = remove(&self.tmp);
        }
    }
}

/// A new name in dir for a file that is not finished yet.
pub fn temporary_name(dir: &str) -> String {
    format!("{dir}/t-{}", random_hex::<8>())
}

/// Whether a file with this name is one that a stop has left behind.
pub fn is_temporary(name: &str) -> bool {
    let rest = name.strip_prefix("t-");
    rest.is_some_and(|rest| rest.len() == 16 && rest.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

/// Deletes a file, or a folder with all that is in it. Links are deleted, and never what
/// they point to.
pub fn remove_tree(path: &str) -> Result<()> {
    let is_gone = |result: Result<()>| match result {
        Err(Error::NotFound) => Ok(()),
        other => other,
    };
    match lstat(path) {
        Err(Error::NotFound) => return Ok(()),
        // A junction is a folder that only leads somewhere else. Deleting it as a
        // file is refused, and following it would delete what it leads to.
        Ok(stat) if stat.kind == StatKind::Link => {
            return is_gone(remove_folder_link(path).or_else(|_| remove(path)));
        }
        Ok(stat) if !stat.is_dir() => return remove(path),
        _ => {}
    }
    crate::util::crash_halfway(|| {
        let entries = list(path).unwrap_or_default();
        let names = entries.iter().filter_map(|entry| entry.name.as_ref().ok());
        for name in names.take(entries.len().div_ceil(2)) {
            let path = format!("{path}/{name}");
            let _ = remove_folder_link(&path)
                .or_else(|_| remove(&path))
                .or_else(|_| remove_all(&path));
        }
    });
    match is_gone(remove_all(path)) {
        Err(Error::Denied) => {
            // Some tools make their folders read-only.
            make_writable(path);
            is_gone(remove_all(path))
        }
        other => other,
    }
}

/// Whether two paths lead to one folder, maybe by way of a link.
pub fn is_same_folder(a: &str, b: &str) -> bool {
    let real = |path| std::fs::canonicalize(path).ok();
    a == b || real(a).is_some_and(|a| real(b) == Some(a))
}

/// Moves a folder. One that nobody may write to cannot be moved to another
/// place either, so that is changed.
pub fn rename_folder(from: &str, to: &str) -> Result<()> {
    match rename(from, to, Sync::None) {
        Err(Error::Denied) if cfg!(unix) => {
            let found = lstat(from)?;
            if !found.is_dir() || found.mode & 0o200 != 0 {
                return Err(Error::Denied);
            }
            set_mode(from, found.mode | 0o700)?;
            rename(from, to, Sync::None).inspect_err(|_| {
                let _ = set_mode(from, found.mode);
            })
        }
        other => other,
    }
}

fn make_writable(path: &str) {
    let _ = set_mode(path, 0o700);
    for entry in list(path).unwrap_or_default() {
        if let (Ok(name), Ok(stat)) = (entry.name, entry.stat)
            && stat.is_dir()
        {
            make_writable(&format!("{path}/{name}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDir(String);

    impl TestDir {
        fn new() -> TestDir {
            let base = std::env::temp_dir().canonicalize().unwrap();
            let base = crate::path::from_system(base.to_str().unwrap());
            let dir = temporary_name(base.trim_start_matches("//?/"));
            mkdir(&dir).unwrap();
            TestDir(dir)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn overwrite_only_touches_the_expected_file() {
        let dir = TestDir::new();
        let path = format!("{}/file", dir.0);
        create(&path, b"first version", Mode::File, Sync::None).unwrap();
        let seen = lstat(&path).unwrap();

        // Someone else saves the file after it was looked at.
        write(&path, b"an edit nobody saved", Mode::File, Sync::None).unwrap();
        let result = overwrite(&path, b"restored", &seen, Sync::Batch);
        assert_eq!(result, Ok(Overwrite::Changed));
        assert_eq!(read(&path).unwrap(), b"an edit nobody saved");

        // Shorter and longer content both replace all of the old.
        for content in ["short", "content that is longer than before", ""] {
            let seen = lstat(&path).unwrap();
            let result = overwrite(&path, content.as_bytes(), &seen, Sync::Batch);
            assert_eq!(result, Ok(Overwrite::Done));
            assert_eq!(read(&path).unwrap(), content.as_bytes());
        }
        finish_batch(&dir.0).unwrap();

        // A path with .. still names the same file.
        let through_dots = format!("{}/../{}/file", dir.0, crate::path::base_name(&dir.0));
        assert_eq!(read(&through_dots).unwrap(), b"");

        // A second name must keep the old content.
        std::fs::hard_link(&path, format!("{}/second", dir.0)).unwrap();
        let seen = lstat(&path).unwrap();
        let result = overwrite(&path, b"restored", &seen, Sync::Batch);
        assert_eq!(result, Ok(Overwrite::NotPossible));
        assert_eq!(read(&path).unwrap(), b"");
    }

    #[test]
    fn a_listing_agrees_with_looking_at_each_file() {
        let dir = TestDir::new();
        write(
            &format!("{}/a file", dir.0),
            b"12345",
            Mode::File,
            Sync::Full,
        )
        .unwrap();
        mkdir(&format!("{}/ä folder", dir.0)).unwrap();
        let mut entries = list(&dir.0).unwrap();
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(entries.len(), 2);
        for entry in entries {
            let name = entry.name.unwrap();
            let one = lstat(&format!("{}/{name}", dir.0)).unwrap();
            let listed = entry.stat.unwrap();
            assert!(
                one.same_state(&listed) || one.is_dir(),
                "{one:?} {listed:?}"
            );
            assert_eq!((one.kind, one.inode), (listed.kind, listed.inode));
        }
    }

    #[test]
    fn create_never_replaces_a_file() {
        let dir = TestDir::new();
        let path = format!("{}/file", dir.0);
        create(&path, b"one", Mode::File, Sync::None).unwrap();
        assert_eq!(
            create(&path, b"two", Mode::File, Sync::None),
            Err(Error::Exists)
        );
        assert_eq!(read(&path).unwrap(), b"one");
        assert_eq!(remove_dir(&dir.0), Err(Error::NotEmpty));
        remove(&path).unwrap();
        assert_eq!(lstat(&path).unwrap_err(), Error::NotFound);
    }
}
