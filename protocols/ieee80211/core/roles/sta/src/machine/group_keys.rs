//! What the access point told the station of its group's keys: the last key of each ID, with the
//! packet number that came with it. The engine installs and removes them; the station tells a key
//! that is new from one that comes again.

use oer_protocols_ieee80211_core_datapath::engine::GroupWord;

use super::{Ccmp128Key, CcmpPacketNumber, GroupKeyId, NoGroupKey};
use oer_protocols_ieee80211_core_security_rsn::keys::KeyRsc;

/// The key that was told last under an ID.
enum Slot {
    Nothing,
    Told {
        material: Ccmp128Key,
        /// The highest packet number that the access point told with it.
        received: CcmpPacketNumber,
    },
}

/// The keys that were told on this link, a place for each ID that a frame can name.
///
/// One that the engine removed since, for a newer key was heard, is here yet: told again it is not
/// installed again, which would let what was received under it be received again.
pub(super) struct GroupKeys([Slot; 4]);

/// The IDs, in the order of their places.
const IDS: [GroupKeyId; 4] = {
    use oer_portable_values_bounded::bits::U8;
    [
        GroupKeyId::of(U8::constant::<0>()),
        GroupKeyId::of(U8::constant::<1>()),
        GroupKeyId::of(U8::constant::<2>()),
        GroupKeyId::of(U8::constant::<3>()),
    ]
};

impl GroupKeys {
    pub(super) const fn new() -> Self {
        Self([const { Slot::Nothing }; 4])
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
        let known = self.0.iter().zip(IDS).find_map(|(slot, id)| match slot {
            Slot::Told {
                material: told,
                received,
            } if told.is(material) => Some((id, *received)),
            Slot::Told { .. } | Slot::Nothing => None,
        });
        match (known, received) {
            (Some((id, told)), Ok(received)) if told < received => {
                Ok(Some(GroupWord::Raise(id, received)))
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
            GroupWord::Raise(key_id, number) => match key_id.select_mut(&mut self.0) {
                Slot::Told { received, .. } => *received = *number,
                Slot::Nothing => {}
            },
            GroupWord::Key(key_id, material, received) => {
                *key_id.select_mut(&mut self.0) = Slot::Told {
                    material: Ccmp128Key::new(material.as_bytes()),
                    received: *received,
                };
            }
        }
    }

    /// The link or the port's run ended.
    pub(super) fn rest(&mut self) {
        self.0 = [const { Slot::Nothing }; 4];
    }
}

#[cfg(test)]
mod tests;
