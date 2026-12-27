//! What npm and pnpm downloaded, which they keep in folders of the user. npm has the
//! archive of each package there, under the hash that lock files name, and pnpm each file
//! under the hash of its content. So it is known how the files of packages were.

use crate::fs;
use crate::path::join;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ring::digest::{SHA512, digest};
use std::collections::HashMap;
use std::io::Read;
use std::sync::Mutex;

/// Larger ones are left alone. The largest packages there are have a quarter of that.
const MOST: usize = 1 << 30;
/// Unpacking larger ones takes a while, and only one at a time is in memory.
const LARGE: usize = 32 << 20;
const BLOCK: usize = 512;

fn npm_folder() -> Option<String> {
    let set = std::env::var("npm_config_cache").ok();
    let set = set.filter(|path| !path.is_empty());
    let own = || match cfg!(windows) {
        true => Some(format!("{}/npm-cache", std::env::var("LOCALAPPDATA").ok()?)),
        false => Some(join(&crate::util::home()?, ".npm")),
    };
    let folder = set.or_else(own)?.replace('\\', "/");
    Some(join(&folder, "_cacache/content-v2/sha512"))
}

/// The folder with the files that pnpm made this node_modules of.
pub fn pnpm_store(node_modules: &str) -> Option<String> {
    let notes = fs::read_text(&join(node_modules, ".modules.yaml"));
    let mut lines = notes.lines().map(|line| line.trim().replace('"', ""));
    let store = lines.find_map(|line| Some(line.strip_prefix("storeDir:")?.trim().to_owned()))?;
    let store = store
        .trim_end_matches(',')
        .replace("\\\\", "/")
        .replace('\\', "/");
    let files = join(&store, "files");
    fs::exists(&files).then_some(files)
}

/// Whether pnpm has downloaded a file with this content. An edit in place also changes the
/// file in its store, but not the name of that, which is the hash that it had.
pub fn is_in_store(files: &str, path: &str) -> bool {
    let Ok(data) = fs::read(path) else {
        return false;
    };
    let hash = crate::util::hex(digest(&SHA512, &data).as_ref());
    let place = format!("{files}/{}/{}", &hash[..2], &hash[2..]);
    fs::exists(&place) || fs::exists(&format!("{place}-exec"))
}

/// Compares the files of a package with the archive that this hash belongs to. Says for
/// each file of the archive whether it is still the same here. None if there is none, or
/// if it is large and somebody waits for the answer.
pub fn compare(package: &str, integrity: &str, can_wait: bool) -> Option<HashMap<String, bool>> {
    static ONE_LARGE: Mutex<()> = Mutex::new(());
    let mut hashes = integrity.split_ascii_whitespace();
    let hash = hashes.find_map(|hash| hash.strip_prefix("sha512-"))?;
    let hash = STANDARD.decode(hash).ok().filter(|hash| hash.len() == 64)?;
    let hash = crate::util::hex(&hash);
    let packed = format!(
        "{}/{}/{}/{}",
        npm_folder()?,
        &hash[..2],
        &hash[2..4],
        &hash[4..]
    );
    let packed = fs::read(&packed).ok()?;
    // The size of what is in it is at the end.
    let size = u32::from_le_bytes(*packed.last_chunk()?) as usize;
    if size > if can_wait { MOST } else { LARGE } {
        return None;
    }
    let _alone = (size > LARGE).then(|| ONE_LARGE.lock());
    let mut archive = vec![0; size];
    let mut unpacker = libdeflater::Decompressor::new();
    let length = unpacker.gzip_decompress(&packed, &mut archive).ok()?;
    drop(packed);
    let mut files = HashMap::new();
    for (name, data) in read_tar(&archive[..length])? {
        let is_same = |name: &str| is_same(&join(package, name), data);
        // npm gives this one another name if there is no other of that name.
        if let Some(folder) = name.strip_suffix(".gitignore") {
            let other = format!("{folder}.npmignore");
            files
                .entry(other.clone())
                .or_insert_with(|| is_same(&other));
        }
        files.insert(name.clone(), is_same(&name));
    }
    Some(files)
}

fn is_same(path: &str, wanted: &[u8]) -> bool {
    let size = fs::lstat(path).ok().filter(fs::Stat::is_file);
    let size = size.map(|stat| stat.size as usize);
    if size == Some(wanted.len()) {
        return holds(path, wanted);
    }
    // npm takes the "\r" out of the first line of a program.
    let line = wanted.iter().position(|byte| *byte == b'\n');
    let line = line.filter(|at| wanted.starts_with(b"#!") && wanted[at - 1] == b'\r');
    size == Some(wanted.len().saturating_sub(1))
        && line.is_some_and(|at| holds(path, &[&wanted[..at - 1], &wanted[at..]].concat()))
}

fn holds(path: &str, mut wanted: &[u8]) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut buffer = [0; 64 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => return wanted.is_empty(),
            Ok(length) => match wanted.strip_prefix(&buffer[..length]) {
                Some(rest) => wanted = rest,
                None => return false,
            },
            Err(_) => return false,
        }
    }
}

/// The files in an archive, without the folder that all of them are in. If a name is there
/// twice, the last one counts. None if it is not complete.
fn read_tar(archive: &[u8]) -> Option<Vec<(String, &[u8])>> {
    let text = |field: &[u8]| {
        let end = field.iter().position(|byte| *byte == 0);
        String::from_utf8_lossy(&field[..end.unwrap_or(field.len())]).into_owned()
    };
    let mut files = Vec::new();
    let mut long_name = None;
    let mut at = 0;
    while let Some(head) = archive.get(at..at + BLOCK) {
        if head[0] == 0 {
            break;
        }
        let size = usize::from_str_radix(text(&head[124..136]).trim(), 8).ok()?;
        let data = archive.get(at + BLOCK..(at + BLOCK).checked_add(size)?)?;
        at += BLOCK + size.next_multiple_of(BLOCK);
        match head[156] {
            b'x' => long_name = name_in_pax(data).or(long_name),
            b'L' => long_name = Some(text(data)),
            b'0' | b'7' | 0 => {
                let name = long_name.take().unwrap_or_else(|| {
                    let folder = match &head[257..262] {
                        b"ustar" => text(&head[345..500]),
                        _ => String::new(),
                    };
                    join(&folder, &text(&head[..100]))
                });
                if let Some((_, name)) = name.split_once('/') {
                    files.push((name.to_owned(), data));
                }
            }
            b'g' => {}
            _ => long_name = None,
        }
    }
    Some(files)
}

/// Each line is its length, a name and a value: "30 path=package/lib/index.js\n".
fn name_in_pax(mut data: &[u8]) -> Option<String> {
    while let Some(space) = data.iter().position(|byte| *byte == b' ') {
        let length: usize = std::str::from_utf8(&data[..space]).ok()?.parse().ok()?;
        let line = data.get(space + 1..length.checked_sub(1)?)?;
        if let Some(name) = line.strip_prefix(b"path=") {
            return Some(String::from_utf8_lossy(name).into_owned());
        }
        data = data.get(length..)?;
    }
    None
}
