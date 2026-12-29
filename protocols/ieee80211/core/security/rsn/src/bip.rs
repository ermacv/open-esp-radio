//! BIP-CMAC-128: integrity of group-addressed robust management frames.
//!
//! A group-addressed Deauthentication, Disassociation or robust Action frame
//! of an association that protects its management frames ends with a
//! Management MIC element. Its MIC is AES-128-CMAC, truncated to 64 bits,
//! over the frame's additional authentication data and its body with the MIC
//! field zeroed, and its IGTK packet number must exceed every earlier one.
//!
//! SOURCE: IEEE 802.11-2024 12.5.3.4-.6 (BIP replay, transmission and
//! reception), 9.4.2.53 (Management MIC element, six-octet IPN).
//!
//! Received frames reach [`BipReceiver::verify`]; nothing here panics on them.

use crate::frames::{Igtk, RSN_IPN_LEN, RsnIntegrityKey};
use oer_portable_crypto_contracts_engine::block::Aes128Engine;
use oer_protocols_ieee80211_core_security_cipher::bip::{BipError, BipFrame};
use oer_protocols_ieee80211_core_upper_mac::packet_number::{PacketNumber48, PacketNumberFrontier};
use oer_protocols_ieee80211_wire::bip::BipKeyId;
use zeroize::{Zeroize, ZeroizeOnDrop};

/// A six-octet BIP IPN. This value cannot be used as a CCMP PN.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct BipPacketNumber(oer_portable_values_bounded::bits::U64<48>);

impl BipPacketNumber {
    pub const ZERO: Self = Self(oer_portable_values_bounded::bits::U64::ZERO);

    /// As an IGTK KDE and a Management MIC element have it, little-endian.
    pub const fn from_bytes(bytes: [u8; RSN_IPN_LEN]) -> Self {
        Self(oer_protocols_ieee80211_wire::bip::ipn_from_bytes(bytes))
    }

    pub const fn to_bytes(self) -> [u8; RSN_IPN_LEN] {
        oer_protocols_ieee80211_wire::bip::ipn_to_bytes(self.0)
    }
}

impl PacketNumber48 for BipPacketNumber {
    fn checked_add(self, distance: u64) -> Option<Self> {
        let next = self.0.get().checked_add(distance)?;
        oer_portable_values_bounded::bits::U64::new(next)
            .ok()
            .map(Self)
    }
}

/// The receive state of one key: its octets and the last accepted IPN.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct BipReceiver<I: BipKeyId> {
    /// Public: only the key material needs erasure.
    #[zeroize(skip)]
    key_id: I,
    key: Igtk,
    /// IPNs are public; only the key material needs erasure.
    #[zeroize(skip)]
    replay: PacketNumberFrontier<BipPacketNumber>,
}

impl<I: BipKeyId> BipReceiver<I> {
    /// Start with a key and the packet number that its KDE delivered.
    pub fn new(key: &RsnIntegrityKey<I>) -> Self {
        Self {
            key_id: key.key_id(),
            key: key.key().second_owner(),
            replay: PacketNumberFrontier::new(key.packet_number()),
        }
    }

    pub const fn key_id(&self) -> I {
        self.key_id
    }

    /// The same state for another place, whose owner lets this one go: the key that stays here is erased then.
    #[must_use]
    pub fn moved(&self) -> Self {
        Self {
            key_id: self.key_id,
            key: self.key.second_owner(),
            replay: PacketNumberFrontier::new(self.replay.highest()),
        }
    }

    /// Whether `key` is this one.
    pub fn is(&self, key: &RsnIntegrityKey<I>) -> bool {
        key.key_id() == self.key_id && key.key().same_as(&self.key)
    }

    /// Follow a group rekey: a new key replaces this one, while a repeat of
    /// this one keeps the higher of its replay states, so a retransmitted
    /// key never reopens packet numbers already accepted.
    pub fn rekey(&mut self, key: &RsnIntegrityKey<I>) {
        let delivered = key.packet_number();
        if self.is(key) {
            if let Ok(candidate) = self.replay.prepare(delivered) {
                candidate.commit();
            }
        } else {
            *self = Self::new(key);
        }
    }

    /// Verify one received group-addressed robust management frame, or a beacon, from its
    /// Frame Control field to the end of its body, and advance the replay
    /// state when it verifies. The MIC runs on `engine`.
    pub fn verify<E: Aes128Engine>(
        &mut self,
        engine: &mut E,
        frame: &[u8],
    ) -> Result<(), BipReceiveError<E::Stop>> {
        let frame = BipFrame::parse(frame, self.key_id)?;
        // BipFrame::parse decodes exactly six octets, so this is already bounded.
        let received = BipPacketNumber(frame.packet_number());
        let candidate = self
            .replay
            .prepare(received)
            .map_err(|_| BipReceiveError::Replay)?;
        frame.verify(engine, self.key.aes_key())?;
        candidate.commit();
        Ok(())
    }
}

/// Why a received group-addressed management frame is refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BipReceiveError<S> {
    /// The frame failed BIP.
    Frame(BipError<S>),
    /// The IPN does not exceed the last accepted one.
    Replay,
}

impl<S> From<BipError<S>> for BipReceiveError<S> {
    fn from(error: BipError<S>) -> Self {
        Self::Frame(error)
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) mod transmit;
