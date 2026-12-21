//! Family cold-start order. Chip bindings supply owners, profiles and leaf
//! adapters; images supply only their payload and flash-tuning resources.
use oer_chips_family_boot::{
    BootFailure,
    analog::AnalogBus,
    cache,
    drivers::{self, access_control, cores, entropy},
    flash, mmu,
    wait::{BootBudget, BootDeadline, BootWait},
};
use oer_chips_family_drivers_system_timer::LatchStuck;
use oer_chips_family_platform_layout::Layout;
use oer_chips_family_platform_port::EarlyText;
use oer_portable_clock::Clock;

/// The chip's binding to the family cold-start sequence. No method chooses
/// cross-block startup order; that order belongs to `run`.
pub trait BootProfile: Sized {
    type Port: EarlyText;
    type Root;
    type Console;
    type Timer;
    type Monotonic: Clock;
    type Soc: cores::Registers + access_control::Registers + entropy::Registers;
    type Brownout;
    /// The analog bus with its master's clock, off; the composition switches
    /// it on for each of its users and lends it to them.
    type AnalogBus: AnalogBus<Fault: Into<oer_chips_family_boot::BootFailure>>;
    type LpFast: drivers::clock::LpFastRegisters;
    /// The clock tree's boot devices: lent to the chip's CPU clock and
    /// PSRAM drivers by [`cpu_clock`](Self::cpu_clock) and
    /// [`psram`](Self::psram), and its keeper to the flash driver by
    /// [`flash_keeper`](Self::flash_keeper).
    type Clock;
    /// The keeper of the flash clock and of the flash controllers' reset,
    /// among the clock tree's devices: lent to the flash driver by
    /// [`flash_keeper`](Self::flash_keeper).
    type FlashKeeper;
    /// The PLLs' power in the PMU's active state, lent to the chip's CPU
    /// clock and PSRAM drivers.
    type Active;
    /// The PSRAM's devices: those its driver is lent, and its MMU, which
    /// the driver retires with its loan.
    type Psram;
    type Cache: cache::CacheSyncRegisters
        + cache::FetchSuspendRegisters
        + cache::SecondaryFetchRegisters;
    /// The chip's flash driver, the owner of the flash's controllers
    /// and MMU.
    type Flash: flash::FlashPort + flash::FlashDriver<Self::FlashKeeper> + mmu::MmuRegisters;
    /// The flash driver's boot read, through the command port the driver
    /// lends it.
    type FlashReader: flash::FlashReader<Block = <Self::Flash as flash::FlashPort>::Block>;
    type WatchdogParts;
    /// The watchdogs as the bootstrap takes them over.
    type Watchdogs;
    /// The watchdogs with the bootstrap's own RTC backstop armed.
    type ArmedWatchdogs;
    /// The devices the chip's slow clock driver measures with.
    type SlowClock;

    const BUDGET: BootBudget;
    const LP_FAST: drivers::clock::LpFastProfile<
        <Self::LpFast as drivers::clock::LpFastRegisters>::Source,
    >;
    const ENTROPY: entropy::Profile<
        <Self::Soc as entropy::Registers>::Noise,
        <Self::Soc as entropy::Registers>::Cutoff,
    >;
    const CACHE: cache::CacheGeometry<<Self::Cache as cache::CacheSyncRegisters>::Map>;
    const CACHE_SYNC: BootWait;
    const TUNING_WAITS: flash::TuningWaits;
    /// The waits of the suspension and resumption that open a secondary
    /// hart's instruction bus.
    const SECONDARY_FETCH_WAITS: cache::SuspendWaits;
    fn timings() -> &'static [<Self::Flash as flash::FlashDriver<Self::FlashKeeper>>::Timing];
    fn flash_geometry(capacity: u32) -> flash::FlashGeometry;

    fn claim() -> Option<Self::Root>;
    fn split(root: Self::Root) -> Owners<Self>;
    /// The flash driver's keeper, among the clock tree's devices.
    fn flash_keeper(clock: &mut Self::Clock) -> &mut Self::FlashKeeper;
    fn install_console(console: Self::Console) -> Result<(), &'static str>;
    /// Open the owned timer clock, then call the family's named
    /// `Monotonic::start_initial_latch_check`, before a deadline exists.
    fn start_timer(timer: Self::Timer) -> Result<Self::Monotonic, LatchStuck>;
    fn take_watchdogs(parts: Self::WatchdogParts) -> Self::Watchdogs;
    /// The boot's last write before the jump: the RTC backstop disarmed.
    fn hand_off_watchdogs(watchdogs: Self::ArmedWatchdogs);
    /// Arm the RTC watchdog as the bootstrap's backstop, its hold counted
    /// on the slow clock measured at `rate`.
    ///
    /// # Errors
    /// [`BootFailure::RtcWatchdogHold`](oer_chips_family_boot::BootFailure::RtcWatchdogHold)
    /// when the rate gives the timeout no hold the chip's word carries;
    /// nothing is written, and the RTC watchdog stays as the loader left it.
    fn arm_rtc_watchdog(
        watchdogs: Self::Watchdogs,
        rate: oer_chips_family_boot::slow_clock::SlowClockRate,
    ) -> Result<Self::ArmedWatchdogs, oer_chips_family_boot::BootFailure>;
    /// Bring the CPU clock to the image's profile with the chip's CPU clock
    /// driver, over the devices of `clock` and `active`: the driver's word
    /// for how it started.
    ///
    /// # Errors
    /// The driver's failure, as the bootstrap reports it.
    fn cpu_clock(
        clock: &mut Self::Clock,
        active: &mut Self::Active,
        deadline: &BootDeadline<'_, Self::Monotonic>,
    ) -> Result<&'static str, BootFailure>;
    /// Measure the slow clock the RTC watchdog counts with the chip's slow
    /// clock driver, over its devices in `owner`.
    ///
    /// # Errors
    /// The driver's failure, as the bootstrap reports it.
    fn slow_clock(
        owner: &mut Self::SlowClock,
        deadline: &BootDeadline<'_, Self::Monotonic>,
    ) -> Result<oer_chips_family_boot::slow_clock::SlowClockRate, BootFailure>;
    /// Apply the brownout policy with the chip's brownout driver, its
    /// threshold written over `bus`, lent on.
    ///
    /// # Errors
    /// The driver's failure, as the bootstrap reports it.
    fn brownout(
        owner: &mut Self::Brownout,
        bus: &mut <Self::AnalogBus as AnalogBus>::On<'_>,
        deadline: &BootDeadline<'_, Self::Monotonic>,
    ) -> Result<(), BootFailure>;
    /// Bring the board's PSRAM up with the chip's PSRAM driver over
    /// `psram`'s devices, `clock`, `analog` and `active` lent, and its
    /// window's data cache dropped through `cache`: the PSRAM's bytes,
    /// lent once.
    ///
    /// # Errors
    /// The driver's failure, as the bootstrap reports it.
    fn psram(
        psram: Self::Psram,
        clock: &mut Self::Clock,
        analog: &mut Self::AnalogBus,
        active: &mut Self::Active,
        cache: &mut Self::Cache,
        deadline: &BootDeadline<'_, Self::Monotonic>,
    ) -> Result<&'static mut [u8], BootFailure>;
}

/// The root's unstarted parts. Construction itself performs no startup.
pub struct Owners<B: BootProfile> {
    pub console: B::Console,
    pub timer: B::Timer,
    pub soc: B::Soc,
    pub brownout: B::Brownout,
    pub analog: B::AnalogBus,
    pub lp_fast: B::LpFast,
    pub clock: B::Clock,
    pub active: B::Active,
    pub psram: B::Psram,
    pub cache: B::Cache,
    pub flash: B::Flash,
    pub flash_window: mmu::MmuWindow,
    pub watchdogs: B::WatchdogParts,
    pub slow_clock: B::SlowClock,
}

/// The kind the entry passes `bootstrap_main` when a PMA write did not read
/// back; zero is the chain programmed.
pub const PMA_FAILED: u32 = 1;

/// The entry's PMA outcome from the registers it passes `bootstrap_main`:
/// `kind` zero, or [`PMA_FAILED`] with the write's reported `index`, the
/// value `written` and the value `read`.
pub const fn pma_outcome(
    kind: u32,
    index: u32,
    written: u32,
    read: u32,
) -> Result<(), oer_chips_family_boot::PmaReadback> {
    match kind {
        0 => Ok(()),
        _ => Err(oer_chips_family_boot::PmaReadback {
            index,
            written,
            read,
        }),
    }
}

/// Image-owned flash payload, cold reference and fallibly claimed SRAM scratch.
///
/// The payload and the tuning reference lie in one span of the flash XIP
/// window, the reference after the payload (the bootstrap's link), which the
/// bootstrap maps itself at `flash_image` before it reads either.
pub struct Resources<'a, S> {
    pub layout: &'a Layout,
    pub payload: &'a [u8],
    pub tuning_reference: &'a [u32],
    /// The flash offset the XIP window's virtual base shows: the image's
    /// place in flash, which the image pipeline places linearly.
    pub flash_image: u32,
    pub flash_capacity: u32,
    /// What the entry's PMA program left: the chain, or the write that did
    /// not read back.
    pub pma: Result<(), oer_chips_family_boot::PmaReadback>,
    pub scratch: S,
}

/// Run the unchanged cold start through publication and the final RTC disable.
/// `HARTS` is the runtime payload's used-hart mask
/// ([`runtime_harts`](crate::runtime_harts)): after the code is published the
/// bootstrap opens each used secondary hart's instruction bus.
#[cfg(target_arch = "riscv32")]
pub fn run<B: BootProfile, const ENTRY: usize, const HARTS: u32>(
    resources: Resources<'_, impl FnOnce() -> Option<&'static mut [u32]>>,
) -> !
where
    <B::Flash as flash::FlashDriver<B::FlashKeeper>>::Timing: 'static,
{
    use crate::{fail, print};
    use oer_chips_family_platform_layout::boot_stage::BootStage;
    let root = B::claim();
    let previous = crate::start::<B::Port>();
    let root =
        root.unwrap_or_else(|| fail::<B::Port>("OER_BOOT bootstrap=FAIL reason=root-taken\r\n"));
    let Owners {
        console,
        timer,
        mut soc,
        mut brownout,
        mut analog,
        mut lp_fast,
        mut clock,
        mut active,
        psram,
        mut cache,
        mut flash,
        flash_window,
        watchdogs,
        mut slow_clock,
    } = B::split(root);
    B::install_console(console).unwrap_or_else(|reason| {
        print::<B::Port>("OER_BOOT bootstrap=FAIL reason=");
        print::<B::Port>(reason);
        fail::<B::Port>("\r\n")
    });
    crate::started::<B::Port>(previous);
    checked::<B, _>(resources.pma.map_err(Into::into));
    let monotonic = B::start_timer(timer).unwrap_or_else(|_| {
        print::<B::Port>("OER_BOOT bootstrap=FAIL reason=");
        print::<B::Port>("monotonic");
        fail::<B::Port>("\r\n")
    });
    let deadline = BootDeadline::start(&monotonic, B::BUDGET);
    checked::<B, _>(drivers::clock::select_lp_fast(
        &mut lp_fast,
        B::LP_FAST,
        &deadline,
    ));
    drivers::soc::initialize(&mut soc, &B::ENTROPY, &deadline)
        .unwrap_or_else(|_| fail::<B::Port>("OER_BOOT bootstrap=FAIL reason=soc-init\r\n"));
    let watchdogs = B::take_watchdogs(watchdogs);
    let slow_clock_rate = checked::<B, _>(B::slow_clock(&mut slow_clock, &deadline));
    crate::slow_clock_measured::<B::Port>(slow_clock_rate);
    let watchdogs = checked::<B, _>(B::arm_rtc_watchdog(watchdogs, slow_clock_rate));
    B::brownout(&mut brownout, &mut analog.on(), &deadline)
        .unwrap_or_else(|_| fail::<B::Port>("OER_BOOT bootstrap=FAIL reason=brownout-policy\r\n"));
    crate::reached::<B::Port>(BootStage::Brownout);
    // The flash leaves any PLL before the CPU clock's set-up calibrates one.
    let flash_start = checked::<B, _>(flash::take(
        flash::StartOwners {
            flash: &mut flash,
            keeper: B::flash_keeper(&mut clock),
            cache: &mut cache,
        },
        B::TUNING_WAITS.suspend,
        &deadline,
    ));
    crate::flash_started::<B::Port>(flash_start);
    let start = checked::<B, _>(B::cpu_clock(&mut clock, &mut active, &deadline));
    crate::cpu_clock_started::<B::Port>(start);
    crate::reached::<B::Port>(BootStage::Init);
    let memory = checked::<B, _>(B::psram(
        psram,
        &mut clock,
        &mut analog,
        &mut active,
        &mut cache,
        &deadline,
    ));
    let flash_image = mmu::FlashImage {
        window: flash_window,
        offset: resources.flash_image,
    };
    let span_end = resources.tuning_reference.as_ptr_range().end.addr() as u32;
    // The span stays mapped through the hand-off, as the vendor's loader
    // leaves its own entries for the same pages.
    let mapped_image = checked::<B, _>(flash_image.map(
        &mut flash,
        resources.payload.as_ptr().addr() as u32,
        span_end,
    ));
    if memory.as_ptr() as usize != resources.layout.psram.origin() as usize {
        fail::<B::Port>("OER_BOOT bootstrap=FAIL reason=psram-init\r\n");
    }
    let image = crate::stage(
        resources.layout,
        resources.payload,
        memory,
        &deadline,
        |progress| match progress {
            crate::StageProgress::Psram => {
                crate::reached::<B::Port>(BootStage::Psram);
                // The copy reads the payload only inside the mapped span.
                if let Err(failure) = mapped_image.region(
                    resources.payload.as_ptr().addr() as u32,
                    resources.payload.len() as u32,
                ) {
                    crate::fail_boot::<B::Port>(failure.into());
                }
            }
            crate::StageProgress::SourceCrc => crate::reached::<B::Port>(BootStage::SourceCrc),
            crate::StageProgress::DestinationCrc => {
                crate::reached::<B::Port>(BootStage::DestinationCrc)
            }
        },
    )
    .unwrap_or_else(|error| crate::fail_stage::<B::Port>(error));
    let tuning = checked::<B, _>(
        mapped_image
            .region(
                resources.tuning_reference.as_ptr().addr() as u32,
                core::mem::size_of_val(resources.tuning_reference) as u32,
            )
            .map_err(Into::into),
    );
    let scratch =
        checked::<B, _>((resources.scratch)().ok_or(flash::FlashFailure::ScratchClaimed.into()));
    let timing = checked::<B, _>(flash::tune::<B::FlashReader, _, _, _, _, _>(
        flash::TuningOwners {
            flash: &mut flash,
            keeper: B::flash_keeper(&mut clock),
            cache: &mut cache,
            xip: &Reference(resources.tuning_reference),
        },
        B::flash_geometry(resources.flash_capacity),
        flash::TuningRegion {
            physical_start: tuning.physical_start,
            virtual_start: tuning.virtual_start,
            bytes: tuning.bytes,
        },
        B::timings(),
        scratch,
        B::TUNING_WAITS,
        &deadline,
    ));
    crate::flash_tuned::<B::Port>(timing);
    crate::reached::<B::Port>(BootStage::FlashTuned);
    let published = checked::<B, _>(cache::publish_code(
        &mut cache,
        B::CACHE,
        image.load_address() as u32,
        image.payload_len() as u32,
        B::CACHE_SYNC,
        &deadline,
    ));
    checked::<B, _>(cache::open_secondary_fetch(
        &mut cache,
        HARTS,
        B::SECONDARY_FETCH_WAITS,
        &deadline,
    ));
    crate::hand_off::<B::Port, ENTRY>(image, published, || B::hand_off_watchdogs(watchdogs))
}

#[cfg(target_arch = "riscv32")]
fn checked<B: BootProfile, T>(result: Result<T, oer_chips_family_boot::BootFailure>) -> T {
    result.unwrap_or_else(|error| crate::fail_boot::<B::Port>(error))
}

#[cfg(any(test, target_arch = "riscv32"))]
struct Reference<'a>(&'a [u32]);
#[cfg(any(test, target_arch = "riscv32"))]
impl flash::XipWindow for Reference<'_> {
    fn word(&self, index: usize) -> Result<u32, flash::FlashFailure> {
        self.0
            .get(index)
            .map(oer_portable_mmio::read_volatile)
            .ok_or(flash::FlashFailure::XipOutside {
                index,
                words: self.0.len(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entry_s_pma_outcome_is_the_chain_or_the_failed_write() {
        assert_eq!(pma_outcome(0, 7, 8, 9), Ok(()));
        assert_eq!(
            pma_outcome(PMA_FAILED, 0x103, 0x0b80_0000, 0),
            Err(oer_chips_family_boot::PmaReadback {
                index: 0x103,
                written: 0x0b80_0000,
                read: 0,
            })
        );
    }
    #[test]
    fn xip_reads_return_the_exact_rejected_index_and_region_length() {
        use oer_chips_family_boot::flash::XipWindow;

        let words = [0x1234_5678, 0x89ab_cdef];
        let region = Reference(&words);
        assert_eq!(region.word(0), Ok(words[0]));
        assert_eq!(region.word(1), Ok(words[1]));
        for index in [words.len(), usize::MAX] {
            assert_eq!(
                region.word(index),
                Err(flash::FlashFailure::XipOutside {
                    index,
                    words: words.len(),
                })
            );
        }
        assert_eq!(
            Reference(&[]).word(0),
            Err(flash::FlashFailure::XipOutside { index: 0, words: 0 })
        );
    }
}
