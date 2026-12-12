//! Which transcript rows the reader has opened.

use std::{collections::HashMap, hash::Hash};

/// An open row stays recorded until it closes. A closed row keeps its entry only while its content
/// finishes animating shut; each close has a generation so an earlier close cannot remove a newer
/// one after the reader quickly reopens it.
#[derive(Clone)]
pub(super) struct Disclosures<K> {
    states: HashMap<K, Disclosure>,
    next_generation: u64,
}

#[derive(Clone, Copy)]
struct Disclosure {
    open: bool,
    generation: u64,
}

impl<K> Default for Disclosures<K> {
    fn default() -> Self {
        Self {
            states: HashMap::new(),
            next_generation: 0,
        }
    }
}

impl<K: Hash + Eq> Disclosures<K> {
    /// `None` until the reader first opens the row.
    pub(super) fn state(&self, key: &K) -> Option<bool> {
        self.states.get(key).map(|disclosure| disclosure.open)
    }

    pub(super) fn is_open(&self, key: &K) -> bool {
        self.state(key) == Some(true)
    }

    /// Toggles a row and returns the generation that must still be closed before it is removed.
    pub(super) fn toggle(&mut self, key: K) -> Option<u64> {
        self.next_generation = self.next_generation.wrapping_add(1);
        let disclosure = self.states.entry(key).or_insert(Disclosure {
            open: false,
            generation: self.next_generation,
        });
        disclosure.open = !disclosure.open;
        disclosure.generation = self.next_generation;
        (!disclosure.open).then_some(disclosure.generation)
    }

    /// Drops a closed row only when `generation` belongs to its current close animation.
    pub(super) fn remove_if_closed(&mut self, key: &K, generation: u64) -> bool {
        if self
            .states
            .get(key)
            .is_some_and(|disclosure| !disclosure.open && disclosure.generation == generation)
        {
            self.states.remove(key);
            true
        } else {
            false
        }
    }

    pub(super) fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) {
        self.states.retain(|key, _| keep(key));
    }

    pub(super) fn clear(&mut self) {
        self.states.clear();
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.states.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::Disclosures;

    #[test]
    fn an_older_close_cannot_remove_a_newer_close() {
        let mut disclosures = Disclosures::default();
        assert_eq!(disclosures.toggle("row"), None);
        let first_close = disclosures.toggle("row").unwrap();
        assert_eq!(disclosures.toggle("row"), None);
        let second_close = disclosures.toggle("row").unwrap();

        disclosures.remove_if_closed(&"row", first_close);
        assert_eq!(disclosures.state(&"row"), Some(false));
        disclosures.remove_if_closed(&"row", second_close);
        assert!(disclosures.is_empty());

        assert_eq!(disclosures.toggle("row"), None);
        let third_close = disclosures.toggle("row").unwrap();
        assert_ne!(first_close, third_close);
        assert!(disclosures.remove_if_closed(&"row", third_close));
    }
}
