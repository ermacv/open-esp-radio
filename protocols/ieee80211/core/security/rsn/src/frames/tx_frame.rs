//! A message in an array of its own, as the tests make their peers'.

use super::transmit::{
    RsnSigned, RsnUnwritten, SecureBit, message1, message2, message3, message4, sign,
};
use super::{OwnedAssociationSecurityIes, RSN_TX_EAPOL_CAPACITY};
use crate::{Akm, EapolKeyFrame, Ptk, RsnInterface};
use oer_portable_crypto_contracts_engine::block::Aes128Engine;
use oer_portable_values_bounded::Length;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::eapol::{
    EapolEncodeError, EapolKeyFields, EapolParseError, Nonce, ReplayCounter, set_key_mic,
};

/// One message of `N` octets at most, and whom it is for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RsnTxFrame<const N: usize = RSN_TX_EAPOL_CAPACITY> {
    interface: RsnInterface,
    peer: Eui48,
    bytes: [u8; N],
    length: Length<N>,
}

impl<const N: usize> RsnTxFrame<N> {
    fn of(
        interface: RsnInterface,
        peer: Eui48,
        fields: &EapolKeyFields<'_>,
    ) -> Result<Self, EapolEncodeError> {
        let mut bytes = [0; N];
        // The message lies within its array.
        let length = Length::clamped(fields.encode(&mut bytes)?.len());
        Ok(Self {
            interface,
            peer,
            bytes,
            length,
        })
    }

    /// A Message 1 of a PSK association.
    pub fn message1(
        akm: Akm,
        peer: Eui48,
        replay_counter: ReplayCounter,
        authenticator_nonce: Nonce,
    ) -> Result<Self, EapolEncodeError> {
        let fields = message1(akm, replay_counter, authenticator_nonce, &[]);
        Self::of(RsnInterface::AccessPoint, peer, &fields)
    }

    /// A Message 2 with the association's security IEs.
    pub fn message2_with_security_ies<const R: usize>(
        akm: Akm,
        peer: Eui48,
        replay_counter: ReplayCounter,
        supplicant_nonce: Nonce,
        secure: SecureBit,
        security_ies: &OwnedAssociationSecurityIes<R>,
    ) -> Result<Self, EapolEncodeError> {
        let ies = security_ies.as_bytes();
        let fields = message2(akm, replay_counter, supplicant_nonce, secure, ies);
        Self::of(RsnInterface::Station, peer, &fields)
    }

    /// A Message 3 with wrapped key data.
    pub fn message3(
        akm: Akm,
        peer: Eui48,
        replay_counter: ReplayCounter,
        authenticator_nonce: Nonce,
        key_rsc: [u8; 8],
        encrypted_key_data: &[u8],
    ) -> Result<Self, EapolEncodeError> {
        let fields = message3(
            akm,
            replay_counter,
            authenticator_nonce,
            key_rsc,
            encrypted_key_data,
        );
        Self::of(RsnInterface::AccessPoint, peer, &fields)
    }

    /// A Message 4.
    pub fn message4(
        akm: Akm,
        peer: Eui48,
        replay_counter: ReplayCounter,
    ) -> Result<Self, EapolEncodeError> {
        Self::of(RsnInterface::Station, peer, &message4(akm, replay_counter))
    }

    /// A Group Message 1 with wrapped key data.
    pub fn group_message1(
        akm: Akm,
        peer: Eui48,
        replay_counter: ReplayCounter,
        key_rsc: [u8; 8],
        encrypted_key_data: &[u8],
    ) -> Result<Self, EapolEncodeError> {
        let mut fields = message3(
            akm,
            replay_counter,
            Nonce::ZERO,
            key_rsc,
            encrypted_key_data,
        );
        fields.fixed.key_information = fields
            .fixed
            .key_information
            .with_pairwise(false)
            .with_install(false);
        Self::of(RsnInterface::AccessPoint, peer, &fields)
    }

    /// The octets that `message` writes, and whom they are for.
    pub fn written<E: Aes128Engine>(
        peer: Eui48,
        message: &RsnSigned<'_>,
        engine: &mut E,
    ) -> Result<Self, RsnUnwritten<E::Stop>> {
        let mut bytes = [0; N];
        let length = Length::clamped(message.write(&mut bytes, engine)?.len());
        Ok(Self {
            interface: RsnInterface::Station,
            peer,
            bytes,
            length,
        })
    }

    pub const fn interface(&self) -> RsnInterface {
        self.interface
    }

    pub const fn peer(&self) -> Eui48 {
        self.peer
    }

    /// The message.
    pub fn as_bytes(&self) -> &[u8] {
        self.length.prefix(&self.bytes)
    }

    pub fn key_frame(&self) -> Result<EapolKeyFrame<'_>, EapolParseError> {
        EapolKeyFrame::parse(self.as_bytes())
    }

    /// Sign it under the confirmation key of `ptk`, which signs one that was signed again.
    pub fn authenticate<E: Aes128Engine>(
        mut self,
        ptk: &Ptk,
        engine: &mut E,
    ) -> Result<Self, E::Stop> {
        let packet = self.length.prefix_mut(&mut self.bytes);
        set_key_mic(packet, &[0; 16]);
        sign(packet, ptk.akm(), ptk.kck(), engine)?;
        Ok(self)
    }
}

impl<'k> RsnSigned<'k> {
    /// A Message 4 that `ptk` signs.
    pub fn message4_of(ptk: &'k Ptk, replay_counter: ReplayCounter) -> Self {
        Self {
            fields: message4(ptk.akm(), replay_counter),
            akm: ptk.akm(),
            kck: ptk.kck(),
        }
    }
}
