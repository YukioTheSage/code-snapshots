//! Removes old snapshots and content that no snapshot uses, and keeps the
//! number of packs down.

use super::{Config, Store};
use anyhow::{Result, bail};

impl Store {
    /// Removes the oldest snapshots above the limits. Favourites stay, and so
    /// do the one that was just created and the one named protect.
    pub fn prune(&mut self, config: &Config, created: &str, protect: &str) -> Result<()> {
        let mut removed = false;
        while self.snapshots().len() > config.max_snapshots
            && self.delete_oldest(created, protect)?
        {
            removed = true;
        }
        if config.max_store_bytes > 0 && !self.is_damaged() {
            while self.used_bytes()? > config.max_store_bytes
                && self.delete_oldest(created, protect)?
            {
                removed = true;
            }
        }
        // At the limit every new snapshot removes one. Finding what is unused
        // means reading every listing, so that is done now and then.
        let newest = self.snapshots().last().map_or(0, |newest| newest.sequence);
        if removed && (config.max_store_bytes > 0 || newest % 8 == 0) {
            self.collect_garbage()?;
        }
        if !self.is_damaged() {
            self.objects.merge_small()?;
        }
        Ok(())
    }

    /// False when there is none that may go.
    fn delete_oldest(&mut self, created: &str, protect: &str) -> Result<bool> {
        let oldest = self.snapshots().iter().find(|snapshot| {
            !snapshot.is_favorite && snapshot.id != created && snapshot.id != protect
        });
        let Some(id) = oldest.map(|snapshot| snapshot.id.clone()) else {
            return Ok(false);
        };
        self.delete_record(&id)?;
        Ok(true)
    }

    /// The space taken by what some snapshot uses.
    fn used_bytes(&self) -> Result<u64> {
        let live = self.reachable()?;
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
