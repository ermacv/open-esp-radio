//! The product's crypto engines, AES and the curve P-256.
//!
//! AES: the one hardware AES owner, which the Wi-Fi
//! station, the library's user or boot-smoke's hart-1 task makes in its own place
//! and lends to each synchronous operation. Each block waits synchronously on the
//! accelerator's `STATE` flag.
use oer_portable_time_contracts_clock::{Clock, Timer};
use oer_portable_time_values::Instant;
use oer_soc_espressif_esp32s31_drivers_ecc::{Places, Waits};
use oer_soc_espressif_esp32s31_hal::peripherals::aes::{AesPolled, AesRegisters};
use oer_soc_espressif_esp32s31_hal::peripherals::crypto_clocks::{AesClock, CryptoClocksPlacement};
use oer_soc_espressif_esp32s31_hal::peripherals::ecc::{Done, EccMemoriesPlacement, EccPlacement};
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;
use oer_soc_espressif_family_interrupt_table::signal::{ForeignContext, IrqSignal, SignalExecutor};

/// The accelerator as a synchronous AES-128 engine, its block settles
/// counted on the adopted CPU rate's counter.
pub type AesEngine<'a> =
    oer_soc_espressif_esp32s31_drivers_aes::AesBlocks<AesRegisters<'a>, CycleCounter>;

/// What the engine's last stop observed, its driver's record
/// ([`AesEngine`]'s `last_stop`).
pub use oer_soc_espressif_esp32s31_drivers_aes::AesStop;

/// AES as its one engine, on the clock that the owner of the crypto clocks
/// lends. The engine is made and lives in that owner's task.
pub const fn aes_engine<'a>(
    accelerator: &'a mut AesPolled,
    clock: AesClock<'a>,
    counter: CycleCounter,
) -> AesEngine<'a> {
    oer_soc_espressif_esp32s31_drivers_aes::AesBlocks::new(accelerator.on(clock), counter)
}

/// The curve's engine: the ECC accelerator, on. An operation on it is one of
/// `oer_portable_crypto_contracts_engine::curve`'s.
pub type EccEngine<'h, 's, E, T> =
    oer_soc_espressif_esp32s31_drivers_ecc::EccCurve<'h, 's, OnChip, EccWaits<E, T>, CycleCounter>;

/// What stopped the engine last, its driver's record ([`EccEngine`]'s
/// `last_stop`).
pub use oer_soc_espressif_esp32s31_drivers_ecc::{EccStop, RawStatus};

/// The chip's own words.
pub struct OnChip;

impl Places for OnChip {
    type Ecc = EccPlacement;
    type Clocks = CryptoClocksPlacement;
    type Power = EccMemoriesPlacement;
}

/// What the curve's engine waits with on the executor `E`: a timer lent to its
/// task, the signal its handler raises ([`ecc_interrupt`]) and the executor's
/// other tasks.
pub struct EccWaits<E: SignalExecutor, T> {
    signal: &'static IrqSignal<E>,
    timer: T,
}

impl<E: SignalExecutor, T: Timer> EccWaits<E, T> {
    /// Over `signal`, which [`ecc_interrupt`] alone raises.
    pub const fn new(signal: &'static IrqSignal<E>, timer: T) -> Self {
        Self { signal, timer }
    }
}

/// The accelerator's interrupt: clear its status and tell the end.
#[inline(always)]
pub fn ecc_interrupt<E: SignalExecutor>(
    done: &mut Done<'static, EccPlacement>,
    signal: &'static IrqSignal<E>,
) {
    done.acknowledge();
    signal.raise(ENDED);
}

/// The one fact of the engine's signal.
const ENDED: u32 = 1;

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

/// Outside its executor's tasks a signal tells nothing, and the engine's limit
/// ends its wait.
impl<E: SignalExecutor, T: Timer> Waits for EccWaits<E, T> {
    fn forget(&self) {
        // An end that was told is let go; a caller outside the executor has
        // none to forget.
        match self.signal.take() {
            Ok(_) | Err(ForeignContext) => {}
        }
    }

    async fn told(&self) {
        if self.signal.wait().await.is_err() {
            core::future::pending::<()>().await;
        }
    }

    fn give_way(&self) -> impl Future<Output = ()> {
        embassy_futures::yield_now()
    }
}
