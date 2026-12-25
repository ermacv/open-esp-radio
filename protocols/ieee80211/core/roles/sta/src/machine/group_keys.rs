//! What the access point told the station of its group's keys: the last key of each ID, with the
//! packet number that came with it. The engine installs and removes them; the station tells a key
//! that is new from one that comes again.

use oer_protocols_ieee80211_core_datapath::engine::GroupWord;

use super::{Ccmp128Key, CcmpPacketNumber, GroupKeyId, KeyRsc, NoGroupKey};

/// The key IDs a frame can name.
const IDS: usize = 4;

/// The key that was told last under its ID.
struct Told {
    key_id: GroupKeyId,
    material: Ccmp128Key,
    /// The highest packet number that the access point told with it.
    received: CcmpPacketNumber,
}

/// The keys that were told on this link, one of an ID.
///
/// One that the engine removed since, for a newer key was heard, is here yet: told again it is not
/// installed again, which would let what was received under it be received again.
pub(super) struct GroupKeys(heapless::Vec<Told, IDS>);

impl GroupKeys {
    pub(super) const fn new() -> Self {
        Self(heapless::Vec::new())
    }

    /// What the engine is to be told of the key `material` under `key_id`, which came with the
    /// packet number `received`, if its Key RSC was one: nothing, when it has the key and the
    /// number.
    ///
    /// The octets are compared first, over every key that was told, whatever ID it came under. One
    /// that was told is never installed again, which would let what was received under it be
    /// received again: all that it does is raise that key's number (IEEE Std 802.11-2024,
    /// 6.5.14.1.4), and without a number it does nothing.
    ///
    /// # Errors
    ///
    /// A new key without a packet number.
    pub(super) fn word(
        &self,
        key_id: GroupKeyId,
        material: &Ccmp128Key,
        received: KeyRsc,
    ) -> Result<Option<GroupWord>, NoGroupKey> {
        let known = self
            .0
            .iter()
            .find(|told| told.material.as_bytes() == material.as_bytes());
        match (known, received) {
            (Some(told), Ok(received)) if told.received < received => {
                Ok(Some(GroupWord::Raise(told.key_id, received)))
            }
            (Some(_), _) => Ok(None),
            (None, Ok(received)) => Ok(Some(GroupWord::Key(
                key_id,
                Ccmp128Key::new(material.as_bytes()),
                received,
            ))),
            (None, Err(_)) => Err(NoGroupKey),
        }
    }

    /// `word` goes to the engine.
    pub(super) fn told(&mut self, word: &GroupWord) {
        match word {
            GroupWord::Raise(key_id, received) => {
                for told in self.0.iter_mut().filter(|told| told.key_id == *key_id) {
                    told.received = *received;
                }
            }
            GroupWord::Key(key_id, material, received) => {
                self.0.retain(|told| told.key_id != *key_id);
                let told = Told {
                    key_id: *key_id,
                    material: Ccmp128Key::new(material.as_bytes()),
                    received: *received,
                };
                // A place for each ID, and one of an ID: it has one.
                let (Ok(()) | Err(_)) = self.0.push(told);
            }
        }
    }

    /// The link or the port's run ended.
    pub(super) fn rest(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
mod tests;
