//! A test engine that refuses every key, as a failed hardware engine would.

use oer_portable_crypto_contracts_engine::{
    Aes128Key,
    block::{Aes128Engine, Block, BlockEngine, EngineStopped},
};

/// An engine that refuses every key.
pub(crate) struct Refusing;

impl Aes128Engine for Refusing {
    type Stop = EngineStopped;
    type Keyed<'a> = NeverKeyed;

    fn with_key<'a, T>(
        &'a mut self,
        _key: &Aes128Key,
        _body: impl FnOnce(&mut Self::Keyed<'a>) -> T,
    ) -> Result<T, EngineStopped> {
        Err(EngineStopped)
    }
}

/// The keyed half of [`Refusing`]; it is never created.
pub(crate) struct NeverKeyed;

impl BlockEngine for NeverKeyed {
    type Stop = EngineStopped;

    fn encrypt(&mut self, _block: &mut Block) -> Result<(), EngineStopped> {
        Err(EngineStopped)
    }
    fn decrypt(&mut self, _block: &mut Block) -> Result<(), EngineStopped> {
        Err(EngineStopped)
    }
}

/// A packet that a test keeps, changes and gives again.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Packet(std::vec::Vec<u8>);

impl Packet {
    pub fn of(bytes: &[u8]) -> Self {
        let packet = crate::EapolKeyFrame::parse(bytes).unwrap();
        Self(packet.bytes().to_vec())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn key_frame(&self) -> crate::EapolKeyFrame<'_> {
        crate::EapolKeyFrame::parse(&self.0).unwrap()
    }
}
