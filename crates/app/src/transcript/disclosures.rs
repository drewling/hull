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
}
