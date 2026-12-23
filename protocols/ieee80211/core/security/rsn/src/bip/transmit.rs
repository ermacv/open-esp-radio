//! A sender of BIP frames for the tests of their receiver: no role sends a
//! robust group-addressed management frame.

use oer_portable_crypto_contracts_engine::block::Aes128Engine;
use oer_protocols_ieee80211_core_security_cipher::bip::{self, BipProtectError};
use oer_protocols_ieee80211_core_upper_mac::packet_number::PacketNumberFrontier;
use oer_protocols_ieee80211_wire::bip::IgtkKeyId;
use zeroize::{Zeroize, ZeroizeOnDrop};

use super::BipPacketNumber;
use crate::frames::{Igtk, RSN_IPN_LEN, RsnIgtk};

#[derive(Zeroize, ZeroizeOnDrop)]
pub struct BipTransmitter {
    /// Public: only the key material needs erasure.
    #[zeroize(skip)]
    key_id: IgtkKeyId,
    pub(super) key: Igtk,
    /// The last successfully protected IPN, kept in its bounded domain.
    #[zeroize(skip)]
    packet_numbers: PacketNumberFrontier<BipPacketNumber>,
}

/// Why a group-addressed management frame could not be protected.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BipTransmitError<S> {
    /// No larger 48-bit IPN remains; replace the IGTK before sending again.
    Exhausted,
    /// The supplied length or output capacity cannot hold the frame and MMIE.
    InvalidFrame,
    /// The AES engine refused the key or a block. The frame's first `length`
    /// bytes are unchanged; the bytes after them are not a valid MMIE.
    Engine(S),
}

impl BipTransmitter {
    /// Start with an IGTK after the IPN its KDE announces: a receiver accepts
    /// only IPNs beyond it.
    pub fn new(igtk: &RsnIgtk) -> Self {
        Self {
            key_id: igtk.key_id(),
            key: igtk.key().second_owner(),
            packet_numbers: PacketNumberFrontier::new(BipPacketNumber::from_bytes(
                igtk.packet_number(),
            )),
        }
    }

    pub fn packet_number(&self) -> [u8; RSN_IPN_LEN] {
        self.packet_numbers.highest().to_bytes()
    }

    /// Protect once on `engine` and commit its IPN only on success. Every
    /// refusal leaves the IPN frontier unchanged; every refusal but the
    /// engine's leaves the output unchanged as well.
    pub fn protect<E: Aes128Engine>(
        &mut self,
        engine: &mut E,
        frame: &mut [u8],
        length: usize,
    ) -> Result<usize, BipTransmitError<E::Stop>> {
        let candidate = self
            .packet_numbers
            .prepare_next(core::num::NonZeroU8::MIN)
            .map_err(|_| BipTransmitError::Exhausted)?;
        let protected = bip::protect(
            engine,
            self.key_id,
            self.key.aes_key(),
            candidate.packet_number().0,
            frame,
            length,
        )
        .map_err(|error| match error {
            BipProtectError::InvalidFrame => BipTransmitError::InvalidFrame,
            BipProtectError::Engine(error) => BipTransmitError::Engine(error),
        })?;
        candidate.commit();
        Ok(protected)
    }
}
