//! Which `entry.added` event each recent entry came out as, so handing the
//! entry to a session can name that event as its cause. Kept in memory and
//! bounded: an entry delivered after a restart, or after many newer ones,
//! has no cause to name.

use std::{
    collections::{HashMap, VecDeque},
    sync::Mutex,
};

use ulid::Ulid;

const MAX_REMEMBERED_ENTRIES: usize = 4096;

/// A deployment's ID and an entry's ID within it.
type EntryKey = (String, i64);

#[derive(Default)]
struct Remembered {
    events: HashMap<EntryKey, Ulid>,
    oldest_first: VecDeque<EntryKey>,
}

#[derive(Default)]
pub struct AddedEvents {
    remembered: Mutex<Remembered>,
}

impl AddedEvents {
    pub fn remember(&self, deployment_id: &str, entry_id: i64, event_id: Ulid) {
        let mut remembered = self.remembered.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let key = (deployment_id.to_string(), entry_id);
        remembered.events.insert(key.clone(), event_id);
        remembered.oldest_first.push_back(key);
        while remembered.oldest_first.len() > MAX_REMEMBERED_ENTRIES {
            let Some(forgotten) = remembered.oldest_first.pop_front() else { break };
            remembered.events.remove(&forgotten);
        }
    }

    pub fn event_of(&self, deployment_id: &str, entry_id: i64) -> Option<Ulid> {
        let remembered = self.remembered.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        remembered.events.get(&(deployment_id.to_string(), entry_id)).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_is_found_by_its_deployment_and_id() {
        let added = AddedEvents::default();
        let event = Ulid::new();
        added.remember("d", 3, event);
        assert_eq!(added.event_of("d", 3), Some(event));
        assert_eq!(added.event_of("other", 3), None);
        assert_eq!(added.event_of("d", 4), None);
    }

    #[test]
    fn the_oldest_are_forgotten_past_the_cap() {
        let added = AddedEvents::default();
        (0..=MAX_REMEMBERED_ENTRIES as i64).for_each(|entry_id| added.remember("d", entry_id, Ulid::new()));
        assert_eq!(added.event_of("d", 0), None);
        assert!(added.event_of("d", 1).is_some());
        assert!(added.event_of("d", MAX_REMEMBERED_ENTRIES as i64).is_some());
    }
}
