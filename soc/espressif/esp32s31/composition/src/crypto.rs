//! The product's crypto engines, AES, the hashes SHA-1 and SHA-256 and the curve P-256.
//!
//! AES: the one hardware AES owner, which the Wi-Fi
//! station or the library's user makes in its own place
//! and lends to each synchronous operation. Each block waits synchronously on the
//! accelerator's `STATE` flag.
use oer_ip_espressif_ecc_driver::Waits;
use oer_portable_crypto_contracts_engine::engines::Pair;
use oer_portable_machine_riscv::OnHart;
use oer_portable_time_contracts_clock::{Clock, Timer};
use oer_portable_time_values::Instant;
use oer_soc_espressif_esp32s31_hal::peripherals::aes::{AesPolled, AesSupply};
use oer_soc_espressif_esp32s31_hal::peripherals::crypto_clocks::{AesClock, ShaClock};
use oer_soc_espressif_esp32s31_hal::peripherals::ecc::{Done, EccPlacement, EccSupply, Right};
use oer_soc_espressif_esp32s31_hal::peripherals::sha::{ShaPolled, ShaSupply};
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;
use oer_soc_espressif_family_interrupt_table::signal::{ForeignContext, IrqSignal, SignalExecutor};
use oer_soc_espressif_family_interrupt_table::{Entry, Holds, Line, LineByte, Open};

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
pub type EccEngine<'h, I, const H: u8, E, T> = oer_ip_espressif_ecc_driver::EccCurve<
    'h,
    EccSupply<'h>,
    EccRight<I, H>,
    EccWaits<E, T>,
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

/// What the curve's engine waits with on the executor `E`: a timer lent to its
/// task, the signal its handler raises ([`ecc_interrupt`]) and the executor's
/// other tasks.
pub struct EccWaits<E: SignalExecutor, T> {
    signal: &'static IrqSignal<E, EccFact>,
    timer: T,
}

impl<E: SignalExecutor, T: Timer> EccWaits<E, T> {
    /// Over `signal`, which [`ecc_interrupt`] alone raises.
    pub const fn new(signal: &'static IrqSignal<E, EccFact>, timer: T) -> Self {
        Self { signal, timer }
    }
}

/// The accelerator's interrupt: clear its status and tell the end.
#[inline(always)]
pub fn ecc_interrupt<E: SignalExecutor>(
    done: &mut Done<EccPlacement>,
    signal: &'static IrqSignal<E, EccFact>,
) {
    done.acknowledge();
    signal.raise(EccFact::Ended.set());
}

oer_portable_values_bounded::members! {
    /// The one fact of the engine's signal.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum EccFact {
        /// The calculation ended.
        Ended,
    }
}

impl<E: SignalExecutor, T: Timer> Clock for EccWaits<E, T> {
    fn now(&self) -> Instant {
        self.timer.now()
    }
}

impl<E: SignalExecutor, T: Timer> Timer for EccWaits<E, T> {
    fn wait_until(&self, deadline: Instant) -> impl Future<Output = ()> {
        self.timer.wait_until(deadline)
    }
}

impl<E: SignalExecutor, T: Timer> Waits for EccWaits<E, T> {
    fn forget(&self) {
        // An end that was told is let go; a caller outside the executor has
        // none to forget.
        match self.signal.take() {
            Ok(_) | Err(ForeignContext) => {}
        }
    }

    async fn told(&self) {
        self.signal.wait().await;
    }

    fn give_way(&self) -> impl Future<Output = ()> {
        embassy_futures::yield_now()
    }
}
