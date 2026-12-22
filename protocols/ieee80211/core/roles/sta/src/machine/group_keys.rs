//! The group keys the station has installed: at most one of a key ID, since
//! a frame names its key by that alone. A new key of an ID takes the place
//! of the last one, which is removed first; the keys of other IDs stay, so
//! that what was sent under them before a renewal is still received, until
//! their place is needed.

use super::{Ccmp128Key, GroupKeyId};

/// The key IDs a frame can name.
const IDS: usize = 4;

/// An installed group key.
struct Installed {
    key_id: GroupKeyId,
    material: Ccmp128Key,
}

/// What a group key needs next to be installed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Next {
    /// Nothing: it is installed. Installing it again would let what was
    /// received under it be received again.
    Installed,
    /// The key of this ID goes first.
    Remove(GroupKeyId),
    Install,
}

/// The installed group keys, the oldest first.
pub(super) struct GroupKeys {
    keys: heapless::Vec<Installed, IDS>,
    /// The keys the station's port holds at once, one at least
    /// ([`GroupCapacity`](super::GroupCapacity)).
    capacity: usize,
}

impl GroupKeys {
    pub(super) const fn new(capacity: usize) -> Self {
        Self {
            keys: heapless::Vec::new(),
            capacity,
        }
    }

    /// What the key `material` under `key_id` needs next.
    pub(super) fn next(&self, key_id: GroupKeyId, material: &Ccmp128Key) -> Next {
        let of_its_id = self.keys.iter().find(|key| key.key_id == key_id);
        let oldest = || {
            self.keys
                .first()
                .filter(|_| self.keys.len() >= self.capacity)
        };
        match of_its_id {
            Some(key) if key.material.as_bytes() == material.as_bytes() => Next::Installed,
            Some(_) => Next::Remove(key_id),
            None => oldest().map_or(Next::Install, |key| Next::Remove(key.key_id)),
        }
    }

    /// The station asked for `material`'s installation under `key_id`, which
    /// [`Self::next`] found free.
    pub(super) fn installed(&mut self, key_id: GroupKeyId, material: Ccmp128Key) {
        let key = Installed { key_id, material };
        // A place for each ID, and none is installed twice: it has one.
        let (Ok(()) | Err(_)) = self.keys.push(key);
    }

    /// The station asked for the removal of the key of `key_id`.
    pub(super) fn removed(&mut self, key_id: GroupKeyId) {
        self.keys.retain(|key| key.key_id != key_id);
    }

    /// The key ID of the oldest key.
    pub(super) fn oldest(&self) -> Option<GroupKeyId> {
        self.keys.first().map(|key| key.key_id)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// The port stopped: none is installed.
    pub(super) fn rest(&mut self) {
        self.keys.clear();
    }
}

#[cfg(test)]
mod tests;
