//! The group keys the station has installed: at most one of a key ID, since
//! a frame names its key by that alone. A new key of an ID takes the place
//! of the last one, which is removed first; the keys of other IDs stay, so
//! that what was sent under them before a renewal is still received, until the
//! first frame comes under a newer one (IEEE Std 802.11-2024, 12.6.19) or
//! their place is needed.

use super::{Ccmp128Key, CcmpPacketNumber, GroupKeyId};

/// The key IDs a frame can name.
const IDS: usize = 4;

/// An installed group key.
struct Installed {
    key_id: GroupKeyId,
    material: Ccmp128Key,
    /// The highest packet number that the access point told with it.
    received: CcmpPacketNumber,
    stay: Stay,
}

/// Whether an installed key goes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stay {
    Stays,
    /// A frame came under a newer one.
    Replaced,
}

/// What a group key needs next to be installed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Next {
    /// Nothing: it is installed. Installing it again would let what was
    /// received under it be received again.
    Installed,
    /// It is installed, and the access point told a higher packet number with it than before:
    /// only that is taken.
    Raise,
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

    /// What the key `material` under `key_id` needs next, told with the packet number
    /// `received`.
    pub(super) fn next(
        &self,
        key_id: GroupKeyId,
        material: &Ccmp128Key,
        received: CcmpPacketNumber,
    ) -> Next {
        let of_its_id = self.keys.iter().find(|key| key.key_id == key_id);
        let oldest = || {
            self.keys
                .first()
                .filter(|_| self.keys.len() >= self.capacity)
        };
        match of_its_id {
            Some(key) if key.material.as_bytes() == material.as_bytes() => {
                if key.received < received {
                    Next::Raise
                } else {
                    Next::Installed
                }
            }
            Some(_) => Next::Remove(key_id),
            None => oldest().map_or(Next::Install, |key| Next::Remove(key.key_id)),
        }
    }

    /// The station asked for `material`'s installation under `key_id`, which
    /// [`Self::next`] found free.
    pub(super) fn installed(
        &mut self,
        key_id: GroupKeyId,
        material: Ccmp128Key,
        received: CcmpPacketNumber,
    ) {
        let key = Installed {
            key_id,
            material,
            received,
            stay: Stay::Stays,
        };
        // A place for each ID, and none is installed twice: it has one.
        let (Ok(()) | Err(_)) = self.keys.push(key);
    }

    /// The station asked that nothing of the installed key of `key_id` at or below `received`
    /// is taken.
    pub(super) fn raised(&mut self, key_id: GroupKeyId, received: CcmpPacketNumber) {
        for key in self.keys.iter_mut().filter(|key| key.key_id == key_id) {
            key.received = received;
        }
    }

    /// A frame came under the key of `key_id`: those installed before it are replaced.
    pub(super) fn heard(&mut self, key_id: GroupKeyId) {
        let older = self.keys.iter().position(|key| key.key_id == key_id);
        for key in self.keys.iter_mut().take(older.unwrap_or(0)) {
            key.stay = Stay::Replaced;
        }
    }

    /// The ID of a replaced key, which goes.
    pub(super) fn replaced(&self) -> Option<GroupKeyId> {
        let mut keys = self.keys.iter();
        keys.find(|key| key.stay == Stay::Replaced)
            .map(|key| key.key_id)
    }

    /// The station asked for the removal of the key of `key_id`.
    pub(super) fn removed(&mut self, key_id: GroupKeyId) {
        self.keys.retain(|key| key.key_id != key_id);
    }

    pub(super) fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// The link or the port's run ended: none is installed.
    pub(super) fn rest(&mut self) {
        self.keys.clear();
    }
}

#[cfg(test)]
mod tests;
