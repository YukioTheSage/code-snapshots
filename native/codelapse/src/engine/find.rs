//! Finds snapshots by what is known about them.

use super::{Snapshot, Store};

/// What a snapshot must have. Everything that is empty counts as met.
pub struct Filter {
    /// All of these.
    pub tags: Vec<String>,
    pub favorites: bool,
    pub since: i64,
    pub until: i64,
    /// This in the description, the notes or a tag, in any case.
    pub search: String,
    /// One of these.
    pub files: Vec<String>,
    pub branch: String,
}

impl Default for Filter {
    fn default() -> Filter {
        Filter {
            tags: Vec::new(),
            favorites: false,
            since: 0,
            until: i64::MAX,
            search: String::new(),
            files: Vec::new(),
            branch: String::new(),
        }
    }
}

/// Oldest first.
pub fn find<'a>(store: &'a Store, filter: &Filter) -> Vec<&'a Snapshot> {
    let search = filter.search.to_lowercase();
    let is_met = |snapshot: &&Snapshot| {
        (filter.since..=filter.until).contains(&snapshot.timestamp)
            && (snapshot.is_favorite || !filter.favorites)
            && filter.tags.iter().all(|tag| snapshot.tags.contains(tag))
            && (search.is_empty() || snapshot.mentions(&search))
            && (filter.branch.is_empty() || snapshot.git_branch == filter.branch)
            && (filter.files.is_empty() || holds_any(store, snapshot, &filter.files))
    };
    store.snapshots().iter().filter(is_met).collect()
}

fn holds_any(store: &Store, snapshot: &Snapshot, files: &[String]) -> bool {
    files
        .iter()
        .any(|file| store.find_entry(&snapshot.root, file).is_some())
}

impl Snapshot {
    /// search is in lower case.
    fn mentions(&self, search: &str) -> bool {
        let mut texts = [&self.description, &self.notes]
            .into_iter()
            .chain(&self.tags);
        texts.any(|text| text.to_lowercase().contains(search))
    }
}
