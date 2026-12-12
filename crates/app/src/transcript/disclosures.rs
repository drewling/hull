//! Which transcript rows the reader has opened.

use std::{collections::HashMap, hash::Hash};

/// An open row maps to `true`. A row the reader closed stays as `false` so its content can finish
/// animating shut; `DisclosureReveal` unmounts it once settled.
#[derive(Clone)]
pub(super) struct Disclosures<K>(HashMap<K, bool>);

impl<K> Default for Disclosures<K> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<K: Hash + Eq> Disclosures<K> {
    /// `None` until the reader first opens the row.
    pub(super) fn state(&self, key: &K) -> Option<bool> {
        self.0.get(key).copied()
    }

    pub(super) fn is_open(&self, key: &K) -> bool {
        self.state(key) == Some(true)
    }

    pub(super) fn toggle(&mut self, key: K) {
        let open = !self.is_open(&key);
        self.0.insert(key, open);
    }

    pub(super) fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) {
        self.0.retain(|key, _| keep(key));
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}
