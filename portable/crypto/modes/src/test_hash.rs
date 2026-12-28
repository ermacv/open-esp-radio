//! A hash engine for the tests: the software's, counted, which stops where it is told.

use std::vec::Vec;

use oer_portable_crypto_contracts_engine::{
    block::EngineStopped,
    hash::{Hash, HashEngine, HashRun, Origin},
};
use oer_portable_crypto_software_hash::SoftwareRun;

/// What an engine was asked.
#[derive(Default)]
pub(crate) struct Counted {
    pub compressions: usize,
    /// The words of each write.
    pub writes: Vec<usize>,
    pub runs: usize,
    /// The compression at which it stops, from zero.
    pub stops_at: Option<usize>,
}

pub(crate) struct Run<'a>(SoftwareRun, &'a mut Counted);

impl<H: Hash> HashEngine<H> for Counted
where
    SoftwareRun: HashRun<H, Stop = core::convert::Infallible>,
{
    type Stop = EngineStopped;
    type Run<'a> = Run<'a>;

    fn with_run<'a, T>(
        &'a mut self,
        body: impl FnOnce(&mut Self::Run<'a>) -> T,
    ) -> Result<T, EngineStopped> {
        self.runs += 1;
        Ok(body(&mut Run(SoftwareRun::default(), self)))
    }
}

impl<H: Hash> HashRun<H> for Run<'_>
where
    SoftwareRun: HashRun<H, Stop = core::convert::Infallible>,
{
    type Stop = EngineStopped;

    fn write<const N: usize>(&mut self, first: &[u32; N]) {
        self.1.writes.push(N);
        self.0.write(first);
    }

    fn compress(
        &mut self,
        origin: Origin<'_, H::State>,
        state: &mut H::State,
    ) -> Result<(), EngineStopped> {
        let at = self.1.compressions;
        self.1.compressions += 1;
        if self.1.stops_at.is_some_and(|stop| at >= stop) {
            return Err(EngineStopped);
        }
        let Ok(()) = self.0.compress(origin, state);
        Ok(())
    }
}
