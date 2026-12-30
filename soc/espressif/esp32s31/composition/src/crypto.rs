//! The product's crypto engines, AES, the hashes SHA-1 and SHA-256 and the curve P-256.
//!
//! AES: the one hardware AES owner, which the Wi-Fi
//! station or the library's user makes in its own place
//! and lends to each synchronous operation. Each block waits synchronously on the
//! accelerator's `STATE` flag.
use embassy_futures::select::{Either, select};
use oer_ip_espressif_ecc_driver::{Overdue, Waits};
use oer_portable_crypto_contracts_engine::engines::Pair;
use oer_portable_machine_riscv::OnHart;
use oer_portable_memory_hand_over::{QueueNotify, WakingLatch, WakingRaise, WakingTake};
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::Set;
use oer_soc_espressif_esp32s31_hal::peripherals::aes::{AesPolled, AesSupply};
use oer_soc_espressif_esp32s31_hal::peripherals::crypto_clocks::{AesClock, ShaClock};
use oer_soc_espressif_esp32s31_hal::peripherals::ecc::{Done, EccPlacement, EccSupply, Right};
use oer_soc_espressif_esp32s31_hal::peripherals::sha::{ShaPolled, ShaSupply};
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;
use oer_soc_espressif_family_interrupt_table::{
    Entry, Holds, Leaves, Line, LineByte, Open, WithPend,
};

/// The accelerator as a synchronous AES-128 engine, its block settles
/// counted on the adopted CPU rate's counter.
pub type AesEngine<'a> = oer_ip_espressif_aes_driver::AesBlocks<'a, AesSupply<'a>, CycleCounter>;

/// What the engine's last stop observed, its driver's record
/// ([`AesEngine`]'s `last_stop`).
pub use oer_ip_espressif_aes_driver::AesStop;

/// AES as its one engine, on the clock that the owner of the crypto clocks
/// lends. The engine is made and lives in that owner's task.
pub const fn aes_engine<'a>(
    accelerator: &'a mut AesPolled,
    clock: AesClock<'a>,
    counter: CycleCounter,
) -> AesEngine<'a> {
    oer_ip_espressif_aes_driver::AesBlocks::new(
        accelerator.accelerator(),
        AesSupply::new(clock),
        counter,
    )
}

/// The accelerator as an engine of SHA-1 and SHA-256, its block settles counted on the adopted
/// CPU rate's counter.
pub type ShaEngine<'a> = oer_ip_espressif_sha_driver::ShaBlocks<'a, ShaSupply<'a>, CycleCounter>;

/// What the engine's last stop observed, its driver's record
/// ([`ShaEngine`]'s `last_stop`).
pub use oer_ip_espressif_sha_driver::ShaStop;

/// SHA as its one engine, on the clock that the owner of the crypto clocks
/// lends. The engine is made and lives in that owner's task.
pub const fn sha_engine<'a>(
    accelerator: &'a mut ShaPolled,
    clock: ShaClock<'a>,
    counter: CycleCounter,
) -> ShaEngine<'a> {
    oer_ip_espressif_sha_driver::ShaBlocks::new(
        accelerator.accelerator(),
        ShaSupply::new(clock),
        counter,
    )
}

/// AES and SHA as the one set of engines that a step of a protocol is lent.
pub type Engines<'a> = Pair<AesEngine<'a>, ShaEngine<'a>>;

/// Both accelerators, each on the clock that the owner of the crypto clocks lends. The set is made and lives in
/// that owner's task.
pub const fn engines<'a>(
    (aes, aes_clock): (&'a mut AesPolled, AesClock<'a>),
    (sha, sha_clock): (&'a mut ShaPolled, ShaClock<'a>),
    counter: CycleCounter,
) -> Engines<'a> {
    Pair {
        aes: aes_engine(aes, aes_clock, counter),
        hash: sha_engine(sha, sha_clock, counter),
    }
}

/// The curve's engine: the ECC accelerator, on, whose handler is entry `I`'s of
/// hart `H`. An operation on it is one of
/// `oer_portable_crypto_contracts_engine::curve`'s.
pub type EccEngine<'h, I, const H: u8, N, T> = oer_ip_espressif_ecc_driver::EccCurve<
    'h,
    EccSupply<'h>,
    EccRight<I, H>,
    EccWaits<'h, N, T>,
    CycleCounter,
>;

/// What stopped the engine last, its driver's record ([`EccEngine`]'s
/// `last_stop`).
pub use oer_ip_espressif_ecc_driver::{EccStop, RawStatus};

/// The right to the accelerator's handler: the line of entry `I`, whose part
/// is the block's [`Done`], and the proof that its holder runs on its hart.
pub struct EccRight<I: Entry, const H: u8> {
    line: Line<I>,
    hart: OnHart<H>,
}

impl<I: Entry, const H: u8> EccRight<I, H>
where
    I::Part: Holds<Done<EccPlacement>>,
    I::Byte: LineByte<H>,
{
    /// Over `line`, which the bind of the entry gave.
    pub const fn new(line: Line<I>, hart: OnHart<H>) -> Self {
        Self { line, hart }
    }
}

impl<I: Entry, const H: u8> Right for EccRight<I, H>
where
    I::Part: Holds<Done<EccPlacement>>,
    I::Byte: LineByte<H>,
{
    type Open<'l>
        = Open<'l, I, H>
    where
        Self: 'l;

    fn open(&mut self) -> Self::Open<'_> {
        self.line.open(&self.hart)
    }
}

/// What the accelerator's handler tells the engine, in its one place, which the handler reaches. `N` tells the engine's
/// task.
pub type EccEvents<N> = WakingLatch<Set<EccFact>, N>;
/// The engine's end of it.
pub type EccHears<N> = WakingTake<'static, Set<EccFact>, N>;
/// The part of the accelerator's entry: its status' words, and what tells its engine of an end.
pub type EccPart<N> = WithPend<Done<EccPlacement>, WakingRaise<'static, Set<EccFact>, N>>;

/// What the curve's engine waits with: a timer lent to its
/// task, what its handler tells ([`ecc_interrupt`]) and the executor's
/// other tasks.
pub struct EccWaits<'h, N: 'static, T> {
    hears: &'h mut EccHears<N>,
    timer: T,
}

impl<'h, N: QueueNotify, T: Timer> EccWaits<'h, N, T> {
    /// Over `hears`, which [`ecc_interrupt`] alone tells.
    pub const fn new(hears: &'h mut EccHears<N>, timer: T) -> Self {
        Self { hears, timer }
    }
}

/// The accelerator's interrupt: clear its status and tell the end.
pub fn ecc_interrupt<N: QueueNotify>(part: &mut EccPart<N>) -> Leaves {
    part.part.acknowledge();
    part.pend.raise(EccFact::Ended.set());
    Leaves::Over
}

oer_portable_values_bounded::members! {
    /// The one fact that the accelerator's handler tells.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum EccFact {
        /// The calculation ended.
        Ended,
    }
}

impl<N: QueueNotify, T: Timer> Waits for EccWaits<'_, N, T> {
    fn forget(&mut self) {
        self.hears.take();
    }

    async fn told(&mut self, limit: Duration) -> Result<(), Overdue> {
        match select(self.hears.taken(), self.timer.wait_for(limit)).await {
            Either::First(_) => Ok(()),
            Either::Second(_) => Err(Overdue),
        }
    }

    fn give_way(&self) -> impl Future<Output = ()> {
        embassy_futures::yield_now()
    }
}
