//! Removes old snapshots and content that no snapshot uses, and keeps the
//! number of packs down.

use super::{Config, Snapshot, Store, steps};
use anyhow::{Result, bail};
use hashbrown::HashSet;
use std::fmt;

/// A save normally puts the history one snapshot above the limit. When it is
/// further above, the limit itself has changed, maybe only because another branch
/// has other settings. That must not cost anybody their history, so a save does
/// not delete more than this.
const MOST_AT_ONCE: usize = 3;

/// The tag of snapshots that a timer, a rule or a git hook made.
const AUTOMATIC: &str = "auto";

/// What steps of agents that are under way need, see steps.
pub struct InUse {
    pub ids: HashSet<String>,
    /// So many more were needed until now.
    pub released: usize,
}

/// What the limits did to older snapshots.
#[derive(Default)]
pub struct Cleaned {
    pub deleted: usize,
    /// Set when they were all kept, because there were too many to delete.
    pub too_many: Option<TooMany>,
}

pub struct TooMany {
    /// For a limit of bytes this is only how many there are at least.
    pub count: usize,
    max_snapshots: usize,
    by_bytes: bool,
}

impl fmt::Display for TooMany {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if self.by_bytes {
            f.write_str("The snapshots take more space than maxSnapshotStoreBytes allows, and")?;
            write!(f, " more than {MOST_AT_ONCE} would have to go.")?;
        } else {
            write!(
                f,
                "{} snapshots are above the limit of {} (maxSnapshots).",
                self.count, self.max_snapshots
            )?;
        }
        f.write_str(" None was deleted, as the limit may have been changed by mistake.")?;
        f.write_str(
            " Raise the limit, or delete the oldest with: codelapse store cleanup --to-limit",
        )
    }
}

impl Store {
    /// Removes old snapshots above the limits after a save, unless those
    /// are too many. Favourites stay, and so do the one that was just created and
    /// the one named protect.
    pub fn prune(&mut self, config: &Config, created: &str, protect: &str) -> Result<()> {
        let released = self.in_use.as_ref().map_or(0, |in_use| in_use.released);
        let most = MOST_AT_ONCE + released;
        let old = self.above_limits(config, &[created, protect], most)?;
        let is_too_many = old.ids.len() > most;
        if is_too_many {
            self.cleaned.too_many = Some(TooMany {
                count: old.ids.len(),
                max_snapshots: config.max_snapshots,
                by_bytes: old.by_bytes,
            });
        } else {
            self.delete_all(&old.ids)?;
        }
        // At the limit every new snapshot removes one. Finding what is unused
        // means reading every listing, so that is done now and then.
        let newest = self.snapshots().last().map_or(0, |newest| newest.sequence);
        let removed = !is_too_many && !old.ids.is_empty();
        if removed && (config.max_store_bytes > 0 || newest % 8 == 0) {
            self.collect_garbage()?;
        }
        if !self.is_damaged() {
            self.objects.merge_small()?;
        }
        Ok(())
    }

    /// Removes old snapshots until the limits are kept, however many that
    /// are. Favourites and the newest stay. The content stays until the next
    /// cleanup.
    pub fn delete_above_limits(&mut self, config: &Config) -> Result<()> {
        let newest = self.snapshots().last().map(|newest| newest.id.clone());
        let keep = [newest.as_deref().unwrap_or_default()];
        let old = self.above_limits(config, &keep, usize::MAX)?;
        self.delete_all(&old.ids)
    }

    fn delete_all(&mut self, ids: &[String]) -> Result<()> {
        for id in ids {
            self.delete_record(id)?;
            self.cleaned.deleted += 1;
        }
        Ok(())
    }

    /// What has to go: first the snapshots that were made automatically, then
    /// those somebody asked for, each oldest first. Otherwise a day of automatic
    /// ones could push out everything that was saved on purpose. The limit of bytes takes long to work out,
    /// so for that it stops looking once there are more than enough.
    fn above_limits(&self, config: &Config, keep: &[&str], enough: usize) -> Result<Old> {
        let in_use = match &self.in_use {
            Some(in_use) => &in_use.ids,
            None => &steps::in_use(self),
        };
        let is_kept = |id: &String| keep.contains(&id.as_str()) || in_use.contains(id);
        let mut may_go: Vec<&Snapshot> = self
            .snapshots()
            .iter()
            .filter(|snapshot| !snapshot.is_favorite && !is_kept(&snapshot.id))
            .collect();
        may_go.sort_by_key(|snapshot| !snapshot.tags.iter().any(|tag| tag == AUTOMATIC));
        // Those in use come on top, or they would push out what may go.
        let held = self.snapshots().iter().filter(|snapshot| {
            in_use.contains(&snapshot.id) && !keep.contains(&snapshot.id.as_str())
        });
        let most = config.max_snapshots + held.count();
        let above = self.snapshots().len().saturating_sub(most);
        let by_count = above.min(may_go.len());
        let mut count = by_count;
        if config.max_store_bytes > 0 && !self.is_damaged() {
            while count < may_go.len()
                && count <= enough
                && self.used_bytes(&may_go[..count])? > config.max_store_bytes
            {
                count += 1;
            }
        }
        Ok(Old {
            ids: may_go[..count].iter().map(|old| old.id.clone()).collect(),
            by_bytes: count > by_count,
        })
    }

    /// The space taken by what some snapshot uses, once some are gone.
    fn used_bytes(&self, gone: &[&Snapshot]) -> Result<u64> {
        let live =
            self.reachable_without(|snapshot| gone.iter().any(|old| old.id == snapshot.id))?;
        let sizes = live
            .iter()
            .filter_map(|hash| self.objects.stored_bytes(hash));
        Ok(sizes.sum())
    }

    /// Frees content no snapshot uses.
    pub fn collect_garbage(&mut self) -> Result<()> {
        if let Some(path) = self.damaged().next() {
            bail!("{path} is damaged, so nothing was removed");
        }
        let live = self.reachable()?;
        self.objects.keep_only(&live)
    }
}

struct Old {
    ids: Vec<String>,
    /// Some only have to go because of the space they take.
    by_bytes: bool,
}
