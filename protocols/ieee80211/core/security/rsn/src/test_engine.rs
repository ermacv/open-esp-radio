//! The engines of the tests: the software's set, which cannot stop, and sets whose engines
//! refuse, as a failed hardware engine would.

use oer_portable_crypto_contracts_engine::{
    Aes128Key,
    block::{Aes128Engine, Block, BlockEngine, EngineStopped},
    engines::Pair,
    hash::{Hash, HashEngine, HashRun, Origin},
};
use oer_portable_crypto_software_aes::SoftwareAes128;
use oer_portable_crypto_software_hash::{SoftwareHash, SoftwareRun};

/// The software's set.
pub(crate) const fn software() -> Pair<SoftwareAes128, SoftwareHash> {
    Pair {
        aes: SoftwareAes128,
        hash: SoftwareHash,
    }
}

/// The result of what cannot stop.
pub(crate) trait Done<T> {
    fn done(self) -> T;
}

impl<T> Done<T> for Result<T, core::convert::Infallible> {
    fn done(self) -> T {
        let Ok(done) = self;
        done
    }
}

/// A set whose AES refuses, and whose hash engine takes `runs` runs before it does.
pub(crate) const fn refusing(runs: usize) -> Pair<Refusing, HashRuns> {
    Pair {
        aes: Refusing,
        hash: HashRuns(runs),
    }
}

/// The key of `password` for the network `ssid`, by the software.
pub(crate) fn password_key(password: &[u8], ssid: &[u8]) -> crate::Pmk {
    const TURN: crate::RoundsATurn =
        crate::RoundsATurn::new(core::num::NonZeroU16::new(4096).unwrap());
    let mut derivation = crate::PmkDerivation::new(password, ssid, &mut software()).unwrap();
    loop {
        match derivation.step(TURN, &mut software()).done() {
            crate::PmkProgress::Going => {}
            crate::PmkProgress::Derived(pmk) => return pmk,
            crate::PmkProgress::Over => panic!("it gives its key first"),
        }
    }
}

/// The software's hash engine, which refuses its run behind so many.
pub(crate) struct HashRuns(pub usize);

/// A run of [`HashRuns`], none of whose blocks stops.
pub(crate) struct Run(SoftwareRun);

impl<H: Hash> HashEngine<H> for HashRuns
where
    SoftwareRun: HashRun<H, Stop = core::convert::Infallible>,
{
    type Stop = EngineStopped;
    type Run<'a> = Run;

    fn with_run<'a, T>(
        &'a mut self,
        body: impl FnOnce(&mut Self::Run<'a>) -> T,
    ) -> Result<T, EngineStopped> {
        self.0 = self.0.checked_sub(1).ok_or(EngineStopped)?;
        Ok(body(&mut Run(SoftwareRun::default())))
    }
}

impl<H: Hash> HashRun<H> for Run
where
    SoftwareRun: HashRun<H, Stop = core::convert::Infallible>,
{
    type Stop = EngineStopped;

    fn write<const N: usize>(&mut self, first: &[u32; N]) {
        HashRun::<H>::write(&mut self.0, first);
    }

    fn compress(
        &mut self,
        origin: Origin<'_, H::State>,
        state: &mut H::State,
    ) -> Result<(), EngineStopped> {
        let Ok(()) = self.0.compress(origin, state);
        Ok(())
    }
}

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
