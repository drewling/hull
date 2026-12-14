//! Which transcript rows the reader has opened.

use crate::components::DisclosureState;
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
    state: DisclosureState,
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
    pub(super) fn state(&self, key: &K) -> Option<DisclosureState> {
        self.states.get(key).map(|disclosure| disclosure.state)
    }

    pub(super) fn is_open(&self, key: &K) -> bool {
        self.state(key).is_some_and(DisclosureState::is_open)
    }

    /// Toggles a row and returns the generation that must settle before another toggle can replace it.
    pub(super) fn toggle(&mut self, key: K) -> u64 {
        self.next_generation = self.next_generation.wrapping_add(1);
        let state = DisclosureState::transition(!self.is_open(&key));
        self.states.insert(
            key,
            Disclosure {
                state,
                generation: self.next_generation,
            },
        );
        self.next_generation
    }

    /// Settles the current transition, removing a closed row after its exit animation.
    pub(super) fn settle(&mut self, key: &K, generation: u64) -> bool {
        let Some(disclosure) = self.states.get_mut(key) else {
            return false;
        };
        if disclosure.generation != generation {
            return false;
        }
        if disclosure.state.is_open() {
            disclosure.state = DisclosureState::Open;
        } else {
            self.states.remove(key);
        }
        true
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
    use super::{DisclosureState, Disclosures};

    #[test]
    fn an_older_close_cannot_remove_a_newer_close() {
        let mut disclosures = Disclosures::default();
        disclosures.toggle("row");
        let first_close = disclosures.toggle("row");
        disclosures.toggle("row");
        let second_close = disclosures.toggle("row");

        disclosures.settle(&"row", first_close);
        assert_eq!(disclosures.state(&"row"), Some(DisclosureState::Closing));
        disclosures.settle(&"row", second_close);
        assert!(disclosures.is_empty());

        disclosures.toggle("row");
        let third_close = disclosures.toggle("row");
        assert_ne!(first_close, third_close);
        assert!(disclosures.settle(&"row", third_close));
    }

    #[test]
    fn an_open_disclosure_settles_before_a_virtualized_row_remounts() {
        let mut disclosures = Disclosures::default();
        let generation = disclosures.toggle("row");

        assert_eq!(disclosures.state(&"row"), Some(DisclosureState::Opening));
        assert!(disclosures.settle(&"row", generation));
        assert!(disclosures.is_open(&"row"));
        assert_eq!(disclosures.state(&"row"), Some(DisclosureState::Open));
    }
}
