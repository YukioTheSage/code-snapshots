//! Which files of which snapshots a search looks at.

use crate::engine::{Hash, Kind, Snapshot, Store, TreeEntry};
use crate::path::{base_name, join, parent};
use hashbrown::HashSet;

/// One state of one file.
pub struct FileState {
    pub path: String,
    pub hash: Hash,
    /// The newest snapshot that has it, as a position in the list that was
    /// given. 0 is the newest.
    pub snapshot: usize,
    /// There is a newer state of the file, or the file is gone.
    pub is_gone: bool,
    pub standing: Standing,
}

/// Every state of every file worth searching, newest first. A folder that many
/// snapshots share is read once.
pub fn list_states(store: &Store, newest_first: &[&Snapshot]) -> Vec<FileState> {
    // A snapshot of some files says nothing about the others.
    let newest_full = newest_first
        .iter()
        .position(|snapshot| !snapshot.is_selective)
        .unwrap_or(newest_first.len());
    let mut walk = Walk {
        store,
        newest_full,
        seen: HashSet::new(),
        paths: HashSet::new(),
        states: Vec::new(),
    };
    for (i, snapshot) in newest_first.iter().enumerate() {
        walk.folder(&snapshot.root, "", i);
    }
    walk.states
}

struct Walk<'a> {
    store: &'a Store,
    newest_full: usize,
    /// Files and folders, by path and hash.
    seen: HashSet<(String, Hash)>,
    /// Files that a newer state was found of.
    paths: HashSet<String>,
    states: Vec<FileState>,
}

impl Walk<'_> {
    fn folder(&mut self, hash: &Hash, path: &str, snapshot: usize) {
        if !self.seen.insert((path.to_owned(), *hash)) {
            return;
        }
        // One damaged folder does not stop the search in all others.
        let entries = self.store.read_tree(hash).unwrap_or_default();
        for entry in entries {
            let path = join(path, &entry.name);
            if entry.kind == Kind::Dir {
                self.folder(&entry.hash, &path, snapshot);
            } else if is_searched(&entry) && self.seen.insert((path.clone(), entry.hash)) {
                let is_newest = self.paths.insert(path.clone());
                self.states.push(FileState {
                    standing: Standing::of(&path),
                    is_gone: !is_newest || snapshot > self.newest_full,
                    path,
                    hash: entry.hash,
                    snapshot,
                });
            }
        }
    }
}

/// Leaves out what people do not write, so that it is not even read.
fn is_searched(entry: &TreeEntry) -> bool {
    const LARGEST: i64 = 1 << 20;
    const LOCK_FILES: [&str; 11] = [
        "package-lock.json",
        "npm-shrinkwrap.json",
        "yarn.lock",
        "pnpm-lock.yaml",
        "bun.lock",
        "cargo.lock",
        "poetry.lock",
        "uv.lock",
        "gemfile.lock",
        "composer.lock",
        "go.sum",
    ];
    const OTHER_ENDINGS: &[&str] = &[
        "png",
        "jpg",
        "jpeg",
        "gif",
        "webp",
        "ico",
        "bmp",
        "tiff",
        "avif",
        "svg",
        "pdf",
        "zip",
        "gz",
        "tgz",
        "xz",
        "zst",
        "bz2",
        "7z",
        "rar",
        "jar",
        "class",
        "exe",
        "dll",
        "so",
        "dylib",
        "a",
        "o",
        "obj",
        "lib",
        "pdb",
        "wasm",
        "node",
        "pyc",
        "woff",
        "woff2",
        "ttf",
        "otf",
        "eot",
        "mp3",
        "mp4",
        "mov",
        "avi",
        "webm",
        "wav",
        "ogg",
        "flac",
        "db",
        "sqlite",
        "vsix",
        "map",
        "snap",
        "bin",
        "dat",
        "npy",
        "onnx",
        "safetensors",
    ];
    if !entry.kind.is_regular() || entry.size > LARGEST {
        return false;
    }
    let name = entry.name.to_ascii_lowercase();
    !LOCK_FILES.contains(&name.as_str())
        && !name.contains(".min.")
        && !OTHER_ENDINGS.contains(&ending(&name))
}

/// Whether a file is there to hold passwords or keys, by its name.
pub fn may_hold_secrets(path: &str) -> bool {
    const FOLDERS: [&str; 5] = [".ssh", ".aws", ".gnupg", ".kube", ".docker"];
    const NAMES: [&str; 16] = [
        ".envrc",
        ".npmrc",
        ".yarnrc.yml",
        ".pypirc",
        ".netrc",
        "_netrc",
        ".pgpass",
        ".htpasswd",
        ".git-credentials",
        ".dockercfg",
        ".vault-token",
        "id_rsa",
        "id_dsa",
        "id_ecdsa",
        "id_ed25519",
        "kubeconfig",
    ];
    const ENDINGS: [&str; 19] = [
        "env", "pem", "key", "p8", "p12", "pfx", "ppk", "jks", "keystore", "kdbx", "asc", "gpg",
        "crt", "cer", "der", "ovpn", "tfvars", "tfstate", "secret",
    ];
    /// Of files that hold settings, where the rest of the name tells more.
    const SETTINGS: [&str; 10] = [
        "",
        "json",
        "yml",
        "yaml",
        "toml",
        "ini",
        "cfg",
        "conf",
        "properties",
        "xml",
    ];
    const WORDS: [&str; 7] = [
        "secret",
        "secrets",
        "credential",
        "credentials",
        "passwords",
        "service-account",
        "serviceaccount",
    ];
    let path = path.to_ascii_lowercase();
    let name = base_name(&path);
    if name.starts_with(".env.") {
        // These are there to be shared.
        return !matches!(ending(name), "example" | "sample" | "template");
    }
    let is_settings = SETTINGS.contains(&ending(name));
    let mut parts = name.split('.').filter(|part| !part.is_empty());
    has_folder(&path, &FOLDERS)
        || NAMES.contains(&name)
        || ENDINGS.contains(&ending(name))
        || (is_settings && parts.any(|part| WORDS.iter().any(|word| is_about(part, word))))
}

/// "client_secret" and "secrets-prod" are about secrets, "secretary" is not.
fn is_about(name: &str, word: &str) -> bool {
    let is_edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
    name.match_indices(word).any(|(at, _)| {
        is_edge(name[..at].chars().next_back()) && is_edge(name[at + word.len()..].chars().next())
    })
}

/// What is after the last dot, or nothing.
pub fn ending(path: &str) -> &str {
    let name = base_name(path);
    name.rsplit_once('.').map_or("", |(_, ending)| ending)
}

/// The language that a file is written in, by its name.
pub fn language(path: &str) -> &'static str {
    const LANGUAGES: &[(&str, &[&str])] = &[
        ("typescript", &["ts", "tsx", "mts", "cts"]),
        ("javascript", &["js", "jsx", "mjs", "cjs"]),
        ("python", &["py", "pyi", "pyw"]),
        ("rust", &["rs"]),
        ("go", &["go"]),
        ("java", &["java"]),
        ("kotlin", &["kt", "kts"]),
        ("scala", &["scala", "sc"]),
        ("csharp", &["cs"]),
        ("cpp", &["cpp", "cc", "cxx", "hpp", "hh", "hxx"]),
        ("c", &["c", "h"]),
        ("swift", &["swift"]),
        ("ruby", &["rb", "rake"]),
        ("php", &["php"]),
        ("elixir", &["ex", "exs"]),
        ("haskell", &["hs"]),
        ("lua", &["lua"]),
        ("zig", &["zig"]),
        ("dart", &["dart"]),
        ("shell", &["sh", "bash", "zsh", "fish"]),
        ("powershell", &["ps1", "psm1"]),
        ("sql", &["sql"]),
        ("vue", &["vue"]),
        ("svelte", &["svelte"]),
        ("html", &["html", "htm"]),
        ("css", &["css", "scss", "sass", "less"]),
        ("json", &["json", "jsonc"]),
        ("yaml", &["yaml", "yml"]),
        ("toml", &["toml"]),
        ("xml", &["xml"]),
        ("markdown", &["md", "mdx", "rst", "txt"]),
    ];
    let ending = ending(path).to_ascii_lowercase();
    let found = LANGUAGES
        .iter()
        .find(|(_, endings)| endings.contains(&ending.as_str()));
    found.map_or("unknown", |(name, _)| name)
}

/// Whether a file is in a language that somebody typed: "ts", ".ts" and
/// "TypeScript" are the same.
pub fn is_language(path: &str, typed: &str) -> bool {
    let typed = typed.trim_start_matches('.').to_ascii_lowercase();
    language(path) == typed
        || ending(path).eq_ignore_ascii_case(&typed)
        || (language(path) != "unknown" && language(path) == language(&format!("x.{typed}")))
        || matches!(
            (typed.as_str(), language(path)),
            ("c++", "cpp") | ("c#", "csharp") | ("golang", "go") | ("bash", "shell")
        )
}

/// How likely it is that a file is meant, by its name.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Standing(f32);

impl Standing {
    const NORMAL: f32 = 1.0;
    const DECLARATIONS: f32 = 0.7;
    const NO_CODE: f32 = 0.5;
    const TEST: f32 = 0.3;
    const COPY_OR_EXAMPLE: f32 = 0.3;

    pub fn factor(self) -> f32 {
        self.0
    }

    pub fn of(path: &str) -> Standing {
        let lower = path.to_ascii_lowercase();
        let name = base_name(&lower);
        let mut factor = Standing::NORMAL;
        if is_test(path, &lower) {
            factor *= Standing::TEST;
        }
        const SIDE_FOLDERS: [&str; 13] = [
            "compat",
            "_compat",
            "legacy",
            "deprecated",
            "example",
            "examples",
            "_examples",
            "docs_src",
            "vendor",
            "third_party",
            "node_modules",
            "dist",
            "generated",
        ];
        if has_folder(&lower, &SIDE_FOLDERS) {
            factor *= Standing::COPY_OR_EXAMPLE;
        }
        if name.ends_with(".d.ts") {
            factor *= Standing::DECLARATIONS;
        }
        let only_passes_on = matches!(name, "__init__.py" | "package-info.java");
        let no_code = matches!(
            language(&lower),
            "markdown" | "html" | "xml" | "json" | "yaml" | "toml"
        ) || matches!(ending(name), "csv" | "lock" | "cfg" | "ini" | "log");
        if only_passes_on || no_code {
            factor *= Standing::NO_CODE;
        }
        Standing(factor)
    }
}

fn has_folder(path: &str, names: &[&str]) -> bool {
    parent(path).split('/').any(|part| names.contains(&part))
}

fn is_test(path: &str, lower: &str) -> bool {
    const FOLDERS: [&str; 10] = [
        "test",
        "tests",
        "__tests__",
        "spec",
        "specs",
        "testing",
        "e2e",
        "fixtures",
        "__mocks__",
        "testdata",
    ];
    let name = base_name(lower);
    let stem = name.split('.').next().unwrap_or_default();
    // In "LatestTest.java" the capital tells, and "Latest.java" is no test.
    let written = base_name(path).split('.').next().unwrap_or_default();
    let ends = ["Test", "Tests", "Spec", "Suite"];
    has_folder(lower, &FOLDERS)
        || name.contains(".test.")
        || name.contains(".spec.")
        || stem.starts_with("test_")
        || stem.ends_with("_test")
        || stem.ends_with("_spec")
        || ends
            .iter()
            .any(|end| written.len() > end.len() && written.ends_with(end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_with_secrets_are_known_by_name() {
        for path in [
            ".env",
            "a/.env.production",
            "prod.env",
            "a/id_rsa",
            "certs/server.PEM",
            "credentials",
            "config/secrets.prod.yml",
            "client_secret.json",
            "my-service-account.json",
            ".aws/config",
            "infra/main.tfvars",
        ] {
            assert!(may_hold_secrets(path), "{path}");
        }
        for path in [
            "src/env.ts",
            ".env.example",
            "src/secrets.rs",
            "secretary.json",
            "src/credentials/form.tsx",
            "keys.json",
            "environment.yml",
        ] {
            assert!(!may_hold_secrets(path), "{path}");
        }
    }

    #[test]
    fn files_are_told_apart_by_name() {
        let factor = |path| Standing::of(path).factor();
        assert_eq!(factor("src/Latest.java"), 1.0);
        for test in [
            "src/StoreTest.java",
            "a/tests/b.rs",
            "x.test.ts",
            "store_test.go",
        ] {
            assert_eq!(factor(test), Standing::TEST, "{test}");
        }
        assert_eq!(factor("README.md"), Standing::NO_CODE);
        assert!(is_language("a/b.tsx", "ts") && is_language("a/b.tsx", "TypeScript"));
        assert!(is_language("a.hpp", "c++") && !is_language("a.rs", "ts"));
    }
}
