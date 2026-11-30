//! The receive ring's probe: Wi-Fi brought up over the radio domain the
//! probe holds (`radio`), the ring started by the path table, then each
//! step the host's program (`hil/scenarios/radio-pair`) asks for over the
//! HIL protocol, over case C's frames from the sender
//! (`esp32s31-case-c-sender`), from which the host builds its four cases:
//!
//! - R1, singles: each lent for a spare, checked by its payload;
//! - R2, chains: joined into a long place, checked by payload and length, their
//!   continuations' control words recorded by position;
//! - R3, a stall: no serve for 100 ms, the walker's standing read, then the
//!   exit by `serve`;
//! - R4, turns: the stop in its order ending in the release, every handle
//!   back, then a cold start and receive again.
//!
//! Every window counts the sender's units and the ring's anomalies by kind;
//! the thresholds and the verdict are the host's.
use crate::case_c::{CASES, Case, byte, word_padded};
use crate::pair;
use crate::radio::{
    Brought, CooperativeTimer, Failure, Placed, Radio, RfOpen, SessionParts, TaskTimer, apart,
    begin, bring_up, phase, place, prepare, stop, track_if_due,
};
use crate::usb;
use core::mem::MaybeUninit;
use oer_chips_esp32s31_hal::{
    layouts::{DmaWindow, WifiRxDmaDescriptorControl},
    peripherals::usb_serial_jtag::ConsoleInterrupt,
    peripherals::watchdog::{ArmedRtcWatchdog, RTC_WATCHDOG_FEED_PERIOD_MS, RwdtRegisters},
    peripherals::{
        efuse::{FactoryIdentity, Interface},
        software_interrupt::FromCpu0Irq,
        system_timer::SystimerAlarm1,
        timg0_alarm::Timg0AlarmInterrupt,
    },
    radio::ieee80211::{
        client::{WifiClocked, WifiClocksOn},
        dma::{
            receive::{RxDescriptors, RxRing, RxRingParts, RxTable},
            space::ChipDma,
        },
        init::MacColdStartConfig,
        registers::{MacInterruptSeen, MacInterruptSeenSet, WifiRxDmaRegisters},
    },
    system::owner::{
        MacInterruptEnable, MacInterruptEventRegisters, MacPowerInterruptRegisters, RadioAccess,
    },
    system::root::Root,
};
use oer_chips_esp32s31_platform_board as board;
use oer_chips_esp32s31_platform_runtime::Esp32s31;
use oer_chips_esp32s31_radio_phy::{
    CalibrationThreshold, PhyCalibrationIdentity, PhyTargetObserver, RomShortDelay,
    phy_get_rf_cal_version,
};
use oer_chips_family_drivers_receive_list::{
    Anomaly, ChainFit, ChainUnit, Offered, Port, RebindBlocked, SingleUnit, Walk as Order,
};
use oer_chips_family_platform_executor::{Executor, LevelLine, LevelNotify};
use oer_hil_services_radio_pair::{self as service, ReceiverCommand, ReceiverRequest, Refusal};
use oer_portable_clock::{Clock, Timer};
use oer_portable_diagnostics::{Name, name};
use oer_portable_embassy_time::EmbassyClock;
use oer_portable_hand_over::{
    AffineSpscQueue, AffineSpscReceiver, AffineSpscSender, AffineSpscTrySendError, Latch,
    LatchRaise, LatchTake,
};
use oer_portable_memory::arena::{Arena, Handle};
use oer_portable_receive_keeper::{self as keeper, Ends, Place};
use oer_portable_settle::SettleCounter as _;
use oer_portable_time::{Duration, Instant};
use oer_protocols_ieee80211_wire::channel::Ghz2_4Channel;

/// The ring: sixteen descriptors; the arena's other sixteen buffers
/// are the spares a lent unit is exchanged for. Each buffer is 256 octets
/// with the 64-octet header below its floor: case C's 700- and 1 500-octet
/// frames are chains of three and of seven descriptors.
#[cfg(not(feature = "small-ring"))]
const RING: usize = 16;
/// Six descriptors with `small-ring`: 960 bytes above the floors, so the
/// sender's broadcast of 1 350 octets is one chain over the whole ring.
#[cfg(feature = "small-ring")]
const RING: usize = 6;
const SIZE: usize = 256;
const FLOOR: usize = 64;
const BUFFERS: usize = 32;
const SPARES: usize = BUFFERS - RING;
const BYTES: usize = BUFFERS * SIZE;
/// A long place: the longest frame joined, its FCS and padding included.
const COPY: usize = 1_600;
/// The longest unit the ring is sized for: the long place on the ring of
/// sixteen; on the ring of six, the walker's list of five but its tail above
/// the floors.
#[cfg(not(feature = "small-ring"))]
const RING_LONGEST: usize = COPY;
#[cfg(feature = "small-ring")]
const RING_LONGEST: usize = (RING - 2) * (SIZE - FLOOR);

oer_portable_memory::arena! {
    /// The ring's buffers and the spares.
    pub(crate) RingRx: window DmaWindow, count 32, size 256, floor 64,
        placed by oer_chips_esp32s31_hal::dma_static
        as oer_chips_esp32s31_hal::system::memory::dma_static::DmaStatic
        in ".dma.bss.rx_ring_probe";
}
oer_chips_esp32s31_hal::dma_static! {
    static RX_TABLE: RxDescriptors<RING> = zeroed in ".dma.bss.rx_ring_probe_table";
}
type Ring = RxRing<RingRx, BYTES, RING, WifiRxDmaRegisters>;
type Parts = RxRingParts<RingRx, BYTES, RING, WifiRxDmaRegisters>;
static RING_PLACE: static_cell::StaticCell<MaybeUninit<Ring>> = static_cell::StaticCell::new();

oer_chips_family_platform_interrupt_table::interrupt_table! {
    lines: oer_chips_family_platform_runtime::interrupts::LINES,
    handler_attributes: [];
    contexts { app: 1; radio_task: 2; radio_irq: 4; }
    wake: WakeToken = FromCpu0Irq => oer_chips_family_platform_executor::wake_handler::<Esp32s31, 0, FromCpu0Irq>, line 40, context app, hart 0, Hardware;
    radio: RadioTask = oer_chips_family_platform_interrupt_table::TaskPart => RadioLevel, line 17, context radio_task, hart 0, Task;
    radio_alarm: RadioAlarm = RadioAlarmPart => radio_alarm, with here, line 18, context radio_irq, hart 0, Hardware;
    wifi: WifiIrq = WifiPart => wifi_interrupt, line 19, context radio_irq, hart 0, Hardware;
    console_usb: ConsoleUsb = ConsoleInterrupt => crate::usb::interrupt, line 41, context app, hart 0, Hardware;
    app_alarm: AppAlarm = SystimerAlarm1 => oer_chips_family_platform_executor::alarm_interrupt::<AppTasks, 1, SystimerAlarm1>, line 42, context app, hart 0, Hardware;
}

/// The radio level's pend: by TIMG0 T0's handler above it, or by the
/// owner's task below it.
pub type RadioPend = oer_chips_family_platform_interrupt_table::Pend<
    RadioTask,
    RadioAlarm,
    WakeToken,
    oer_chips_esp32s31_hal::system::platform::LinePend<'static, 0, 17>,
    0,
>;
/// TIMG0 T0's interrupt part with the radio level's pend its handler raises.
pub type RadioAlarmPart =
    oer_chips_family_platform_interrupt_table::WithPend<Timg0AlarmInterrupt, RadioPend>;
/// The radio level's notify: a pend of its line, by the owner's task.
pub type RadioNotify = LevelNotify<
    Esp32s31,
    RadioTask,
    RadioAlarm,
    WakeToken,
    oer_chips_esp32s31_hal::system::platform::LinePend<'static, 0, 17>,
>;
/// The radio level's end of the hand-over.
pub type RadioWork = crate::radio::Work<ReceiverCommand, Outcome, RadioNotify>;

/// What the radio level's task is started with, and what its end gives
/// back whole: a second start takes exactly what the first took.
pub struct RadioStart {
    parts: SessionParts,
    ring: RingParts,
    work: RadioWork,
    reset: u32,
    alarm: RadioAlarmProgram,
}

/// TIMG0 T0 as the radio task's alarm.
pub type RadioAlarmProgram =
    oer_chips_esp32s31_platform_runtime::level_alarm::Timg0LevelAlarm<RadioAlarm>;

oer_chips_family_platform_executor::level_task! {
    RadioLevel: RadioTask, Esp32s31 {
        start: RadioStart, future: SessionRun, output: RadioStart,
    } = session_future;
}

/// The radio level's line, held in the owner's place.
type RadioLine = LevelLine<RadioLevel, oer_chips_esp32s31_hal::system::platform::TaskControl<0>>;

/// The radio task's polls: the probe's own record for the case of a
/// restart.
static POLLS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// The alarm handler's entries and the cycle counter at the last: the
/// probe's own record for the case of a wait through a pend.
static ALARMS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static ALARMED_AT: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// TIMG0 T0's handler: its alarm acknowledged, the radio task pended.
pub fn radio_alarm(
    alarm: &mut RadioAlarmPart,
    here: oer_chips_family_platform_interrupt_table::Here<'_, RadioAlarm>,
) {
    ALARMED_AT.store(
        oer_portable_riscv::cycle32(),
        core::sync::atomic::Ordering::Relaxed,
    );
    ALARMS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    if alarm.part.acknowledge().pending {
        alarm.pend.from_handler(&here);
    }
}
/// The MAC bank's events with what their handler raises: the latch of what
/// it saw and the first fatal word kept.
pub type WifiPart =
    oer_chips_family_platform_interrupt_table::WithPend<MacInterruptEventRegisters, MacRaise>;

/// What the MAC handler raises.
pub struct MacRaise {
    seen: LatchRaise<MacInterruptSeenSet>,
    fatal: AffineSpscSender<'static, u32, 1>,
}

/// What the MAC handler raised, as its reader takes it: the latch's end and
/// the kept fatal word's.
pub struct MacSeen {
    seen: LatchTake<MacInterruptSeenSet>,
    fatal: AffineSpscReceiver<'static, u32, 1>,
}

/// The latch of what the MAC handler saw, and its first fatal word: a
/// queue of depth one, which keeps the first word sent until its reader
/// takes it.
static MAC_SEEN: static_cell::ConstStaticCell<Latch<MacInterruptSeenSet>> =
    static_cell::ConstStaticCell::new(Latch::new());
static MAC_FATAL: static_cell::ConstStaticCell<AffineSpscQueue<u32, 1>> =
    static_cell::ConstStaticCell::new(AffineSpscQueue::new());

/// The MAC handler's entries and its longest run in CPU cycles, from its
/// first statement to its last: the probe's own record, taken by each
/// window.
static MAC_ENTRIES: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static MAC_LONGEST: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// The MAC bank's handler: RAW and STATUS sampled, what they hold latched,
/// the sample acknowledged. A fatal assertion's RAW word is kept (the first
/// until its reader takes it), and the RAW sample is acknowledged after it,
/// so the line goes quiet with nothing observed lost. Not established:
/// whether an acknowledged fatal cause rises again at once; if it does, this
/// handler is entered without end until the bank's enable is masked. It
/// raises no task: the radio task's window takes the latch each round.
pub fn wifi_interrupt(part: &mut WifiPart) {
    use core::sync::atomic::Ordering::Relaxed;
    let entered = oer_portable_riscv::cycle32();
    let raw = part.part.mac_interrupt_raw();
    let status = part.part.mac_interrupt_status();
    let seen = status.observation().seen();
    match raw.fatal_assertion_raw() {
        Some(word) => {
            // A reservation refused: an earlier word is kept.
            let fatal = match part.pend.fatal.try_reserve() {
                Ok(permit) => {
                    permit.send(word);
                    MacInterruptSeen::FatalAssertion.set()
                }
                Err(_) => MacInterruptSeen::FatalAssertion
                    .set()
                    .union(MacInterruptSeen::FatalWordNotKept.set()),
            };
            part.pend.seen.raise(seen.union(fatal));
            // The RAW sample holds every status bit sampled with it.
            part.part.acknowledge_mac_interrupt_raw(raw);
        }
        None => {
            part.pend.seen.raise(seen);
            part.part.acknowledge_mac_interrupts(status);
        }
    }
    MAC_ENTRIES.fetch_add(1, Relaxed);
    MAC_LONGEST.fetch_max(oer_portable_riscv::cycle32().wrapping_sub(entered), Relaxed);
}

oer_chips_family_platform_executor::tasks! {
    AppTasks: Executor<Esp32s31, 0> {
        watchdog(watchdog: ArmedRtcWatchdog<RwdtRegisters>) = feed_watchdog;
        host(host: Host) = host_task;
    }
}
oer_chips_family_platform_executor::time_driver!(Esp32s31);
oer_chips_family_platform_runtime::entry!(
    main,
    oer_chips_esp32s31_hal::system::platform::Port,
    hook = crate::diagnostic::panic,
    exception = crate::diagnostic::exception
);
fn main(
    handoff: oer_chips_family_platform_runtime::Handoff<
        oer_chips_esp32s31_hal::system::platform::Port,
    >,
) -> ! {
    let Some(root) = Root::take() else {
        fail(name!("root"; 32));
    };
    let (
        (
            reset_cause,
            runtime_efuse,
            runtime_radio,
            runtime_system_timer,
            runtime_wifi_interrupts,
            runtime_software_interrupts,
            runtime_entropy,
            runtime_watchdogs,
            runtime_cycles,
            runtime_timg0,
            runtime_pend_lines,
        ),
        _psram,
        mut adopted,
    ) = match oer_chips_family_platform_runtime::adoption::run::<
        oer_chips_esp32s31_platform_runtime::Esp32s31,
        _,
        _,
        _,
    >(
        handoff,
        root.into_runtime(),
        InterruptTable,
        board::BootstrapPsram,
        |hardware| {
            let reset_causes =
                oer_chips_esp32s31_platform_runtime::reset_causes::read(hardware.reset_cause);
            crate::diagnostic::report_previous();
            (
                reset_causes.of(oer_chips_esp32s31_hal::system::platform::BOOT_HART),
                hardware.efuse,
                hardware.radio,
                hardware.system_timer,
                hardware.wifi_interrupts,
                hardware.software_interrupts,
                hardware.entropy,
                hardware.watchdogs,
                hardware.cycles,
                hardware.timg0_alarm,
                hardware.pend_lines,
            )
        },
    ) {
        Ok(value) => value.into_parts(),
        Err(error) => fail(error.name()),
    };
    let Some(interrupts) = Interrupts::take() else {
        fail(name!("interrupts"; 32));
    };
    crate::diagnostic::phase(1);
    let factory = FactoryIdentity::read(runtime_efuse);
    let identity = PhyCalibrationIdentity {
        rf_cal_version: phy_get_rf_cal_version(),
        base_mac_address: factory.base_mac(),
        mac_extension: factory.mac_extension(),
    };
    let station = factory.address(Interface::Station);
    let ap = factory.address(Interface::AccessPoint);
    let timer = runtime_system_timer;
    // The application's executor is the time driver's writer: the radio's
    // level task has a timer of its own (TIMG0 T0).
    let timer_ready = oer_chips_family_platform_executor::init::<Esp32s31, 0, _, _, _, _>(
        oer_chips_family_platform_executor::systimer::SystemTimer {
            comparators: timer.comparators,
            counter: timer.counter,
        },
        adopted.router(),
        interrupts.app_alarm,
        timer.alarm1,
    )
    .unwrap_or_else(|failure| failure.reset());
    // No other executor binds an alarm: the readiness is not asked again.
    let _ = timer_ready;
    // The MAC bank's events bound to their handler above the radio task,
    // which is the authority of its enables; the power bank masked, no line
    // routing it.
    let oer_chips_esp32s31_hal::system::owner::WifiInterruptBanks {
        mac_enable: mut mac_masked,
        mac_events,
        power: mut power_irq,
    } = runtime_wifi_interrupts;
    mac_masked.mask_all_mac_interrupts();
    power_irq.mask_all_power_interrupts();
    let (Some(latch), Some(kept)) = (MAC_SEEN.try_take(), MAC_FATAL.try_take()) else {
        fail(name!("mac-seen"; 32));
    };
    let ((seen_raise, seen_take), (keep, fatal_take)) = (latch.split(), kept.split());
    let Ok(wifi_bound) = adopted.router().bind(
        interrupts.wifi,
        WifiPart {
            part: mac_events,
            pend: MacRaise {
                seen: seen_raise,
                fatal: keep,
            },
        },
    ) else {
        fail(name!("wifi-irq"; 32));
    };
    let mac_irq = mac_masked.with_events(&wifi_bound);
    let mac_seen = MacSeen {
        seen: seen_take,
        fatal: fatal_take,
    };
    let software = runtime_software_interrupts;
    // The radio level's task: its line bound disabled, TIMG0 T0's
    // interrupt bound to its handler above it.
    let (mut radio_line, resting, radio_bound) =
        oer_chips_family_platform_executor::level::bind::<RadioLevel, _, 0, _>(
            adopted.router(),
            interrupts.radio,
        );
    let pend_lines = runtime_pend_lines;
    let Ok(alarm_bound) = adopted.router().bind(
        interrupts.radio_alarm,
        RadioAlarmPart {
            part: runtime_timg0.interrupt,
            pend: RadioPend::of_task(&radio_bound, pend_lines.line::<17>()),
        },
    ) else {
        fail(name!("radio-alarm"; 32));
    };
    let alarm = RadioAlarmProgram::new(runtime_timg0.program, alarm_bound);
    let pend = RadioPend::of_task(&radio_bound, pend_lines.line::<17>());
    let notifies = (
        RadioNotify::new(RadioPend::of_task(&radio_bound, pend_lines.line::<17>())),
        RadioNotify::new(RadioPend::of_task(&radio_bound, pend_lines.line::<17>())),
    );
    let mut rng =
        oer_chips_esp32s31_hal::peripherals::entropy::Entropy::new(runtime_entropy, runtime_cycles);
    let (seed, boot) = match (rng.random(), rng.random(), rng.random()) {
        (Ok(seed), Ok(high), Ok(low)) => (seed, (u64::from(high) << 32) | u64::from(low)),
        _ => fail(name!("entropy"; 32)),
    };
    let parts = SessionParts {
        radio: runtime_radio,
        identity,
        mac_irq,
        power_irq,
        seed,
        station,
        ap,
        cycles: runtime_cycles,
    };
    let (console, pads) = match usb::open(adopted.router(), interrupts.console_usb) {
        Ok(value) => value,
        Err(error) => fail(error.reason()),
    };
    // The probe reads no previous boot's panic or exception record: its
    // diagnostic hook keeps its own (`diagnostic::report_previous`).
    // The pads stay held by `main`, which never returns, so that nothing
    // switches them off: `pads` lives to the end of `main`.
    // The adopted rate's cycles of one microsecond, for the hand-over's
    // answer.
    let Some(micro) =
        oer_portable_settle::SettleLimit::new(oer_portable_time::Duration::from_micros(1))
    else {
        fail(name!("settle-limit"; 32));
    };
    let cycles_per_micro = runtime_cycles.cycles(micro);
    // The owner's cold snapshot, read before the radio's parts go to the
    // radio level's task.
    let observing = Observing {
        cold: {
            let observed = parts.radio.observe_power();
            let platform = parts.radio.observe_platform_clocks(&observed.1);
            pair::cold(
                u32::from(reset_cause.code()),
                observed,
                platform,
                pads.received(),
                pair::debugger_attached(),
            )
        },
    };
    let Some(handover) = RADIO.try_init(crate::radio::handover(notifies.0, notifies.1)) else {
        fail(name!("radio-handover"; 32));
    };
    let (commands, work) = handover.split();
    let Ok(on_hart) = oer_portable_riscv::OnHart::<0>::check() else {
        fail(name!("hart"; 32));
    };
    // The ring's parts, claimed once: they ride in the start and come back
    // with the task's end.
    let ring = match RingParts::claim(mac_seen) {
        Ok(ring) => ring,
        Err(_) => fail(name!("ring"; 32)),
    };
    // The acceptance point: the radio level's task started, its line
    // enabled; its first entry comes once interrupts are enabled.
    radio_line.start(
        resting,
        RadioStart {
            parts,
            ring,
            work,
            reset: u32::from(reset_cause.code()),
            alarm,
        },
        &on_hart,
    );
    let Some(writer) = WRITER.try_take() else {
        fail(name!("writer"; 32));
    };
    let host = Host {
        console,
        boot,
        records: oer_hil_agent::Records {
            reset_cause,
            previous_panic: None,
            previous_exception: None,
        },
        writer,
        observing,
        owner: Owner {
            commands,
            cycles: runtime_cycles,
            cycles_per_micro,
            radio: radio_line,
            pend,
            hart: on_hart,
        },
    };
    let (mut router, hart) = match adopted.enable_interrupts() {
        Ok(value) => value,
        Err(error) => fail(error.name()),
    };
    match Executor::<Esp32s31, 0>::new(software.line0)
        .run(
            &hart,
            &mut router,
            interrupts.wake,
            software.irq0,
            (),
            (),
            move |spawner| {
                if AppTasks::watchdog(spawner, runtime_watchdogs.rtc).is_err()
                    || AppTasks::host(spawner, host).is_err()
                {
                    fail(name!("task"; 32));
                }
            },
        )
        .unwrap_or_else(|failure| failure.reset()) {}
}

fn fail<const B: usize>(reason: Name<B>) -> ! {
    oer_chips_family_platform_runtime::fatal::boot_failure::<
        oer_chips_esp32s31_hal::system::platform::Port,
    >(reason.as_str(), || {
        let _ = oer_chips_esp32s31_hal::peripherals::usb_serial_jtag::fatal_note(
            &oer_portable_diagnostics::Note::runtime_fail(reason),
        );
    })
}

async fn feed_watchdog(watchdog: ArmedRtcWatchdog<RwdtRegisters>) {
    match watchdog
        .feed_every(
            &EmbassyClock,
            Duration::from_millis(RTC_WATCHDOG_FEED_PERIOD_MS),
        )
        .await {}
}

// ---------------------------------------------------------------- counts

/// One window's counts.
#[derive(Clone, Copy, Default)]
struct Counts {
    sender: u32,
    singles: u32,
    chains: u32,
    mismatched: u32,
    lengths: u32,
    foreign: u32,
    length_anomalies: u32,
    doorbell_anomalies: u32,
    patterns: u32,
    pattern_written: u32,
    interrupts: service::Interrupts,
}

impl Counts {
    /// The counts in the service's words.
    const fn to_service(self) -> service::Counts {
        service::Counts {
            sender: self.sender,
            singles: self.singles,
            chains: self.chains,
            mismatched: self.mismatched,
            lengths: self.lengths,
            foreign: self.foreign,
            length_anomalies: self.length_anomalies,
            doorbell_anomalies: self.doorbell_anomalies,
            patterns: self.patterns,
            pattern_written: self.pattern_written,
            interrupts: self.interrupts,
        }
    }
}

/// What a window takes of the MAC handler's: each round's latch, the first
/// fatal word kept, and at its end the handler's own record.
trait TakeInterrupts {
    fn take_round(&mut self, seen: &mut MacSeen);
    fn take_record(&mut self);
}

impl TakeInterrupts for service::Interrupts {
    /// One round's take: each member it holds counted once.
    fn take_round(&mut self, seen: &mut MacSeen) {
        let taken = seen.seen.take();
        let count = |field: &mut u32, member: MacInterruptSeen| {
            *field = field.saturating_add(u32::from(taken.contains(member)));
        };
        count(&mut self.tx_complete, MacInterruptSeen::TxComplete);
        count(
            &mut self.tx_queue_collision,
            MacInterruptSeen::TxQueueCollision,
        );
        count(&mut self.rx_success, MacInterruptSeen::RxSuccess);
        count(&mut self.tx_timeout, MacInterruptSeen::TxTimeout);
        count(&mut self.auxiliary, MacInterruptSeen::Auxiliary);
        count(&mut self.unhandled, MacInterruptSeen::Unhandled);
        count(&mut self.fatal, MacInterruptSeen::FatalAssertion);
        count(
            &mut self.fatal_word_not_kept,
            MacInterruptSeen::FatalWordNotKept,
        );
        // The window keeps the first word: a later one stays in the slot,
        // and the handler tells of the next fatal sample as not kept.
        if self.fatal_word.is_none() {
            self.fatal_word = seen.fatal.try_receive().ok();
        }
    }

    /// The handler's entries and its longest run since the last take.
    fn take_record(&mut self) {
        use core::sync::atomic::Ordering::Relaxed;
        self.entries = MAC_ENTRIES.swap(0, Relaxed);
        self.longest_cycles = MAC_LONGEST.swap(0, Relaxed);
    }
}

/// The distinct non-terminal words kept for each position.
const WORDS: usize = service::WORDS;

/// R2's chains, by case.
#[derive(Clone, Copy, Default)]
struct ChainCase {
    chains: u32,
    least: u32,
    most: u32,
    mismatched: u32,
}

/// The non-terminal words seen, by position, with how many.
struct Words {
    seen: [heapless::Vec<(u32, u32), WORDS>; 2],
    /// Words past [`WORDS`] distinct ones.
    overflow: u32,
}

impl Words {
    fn add(&mut self, position: usize, word: u32) {
        let Some(list) = self.seen.get_mut(position) else {
            return;
        };
        if let Some(entry) = list.iter_mut().find(|(bits, _)| *bits == word) {
            entry.1 = entry.1.saturating_add(1);
        } else if list.push((word, 1)).is_err() {
            self.overflow = self.overflow.saturating_add(1);
        }
    }
}

/// What a window records of the chains: the cases' and the words.
struct ChainRecord {
    cases: [ChainCase; CASES.len()],
    words: Words,
}

/// What one frame is to the probe.
enum Seen {
    /// Not from the sender to the station.
    Foreign,
    /// The sender's, of this case: whether every byte and the length
    /// agreed.
    Sender {
        case: Case,
        bytes: bool,
        length: bool,
    },
    /// The sender's `single` frame: every body byte its offset's; its bytes
    /// after the header as written.
    Pattern { written: usize },
}

const RETRY: u8 = 0x08;

/// A frame of `written` octets (FCS and padding included) the walker wrote:
/// the sender's case C frame to `station`, checked by every byte the sender
/// sets and by its length, or a foreign one. The sender is the one the host
/// named ([`service::Expect`]).
fn check(frame: &[u8], written: usize, station: [u8; 6], sender: [u8; 6]) -> Seen {
    let (Some(kind), Some(flags), Some(to), Some(from)) = (
        frame.first().copied(),
        frame.get(1).copied(),
        frame.get(4..10),
        frame.get(10..16),
    ) else {
        return Seen::Foreign;
    };
    let (Ok(to), Ok(from)) = (<[u8; 6]>::try_from(to), <[u8; 6]>::try_from(from)) else {
        return Seen::Foreign;
    };
    if to != station || flags & !RETRY != 0 || !matches!(kind, 0x88 | 0x08) {
        return Seen::Foreign;
    }
    if from != sender {
        return Seen::Foreign;
    }
    // The sender's `single` frame before case C's: its body bytes may read
    // as a counter of some case.
    if let Seen::Pattern { written } = pattern(frame, written, kind) {
        return Seen::Pattern { written };
    }
    let probe = if kind == 0x88 {
        Case::Amsdu2
    } else {
        Case::Provenance700
    };
    let counter = frame
        .get(probe.counter_at()..probe.counter_at() + 4)
        .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
        .map(u32::from_le_bytes);
    let Some((case, counter)) =
        counter.and_then(|counter| Some((Case::from_counter(counter)?, counter)))
    else {
        return Seen::Foreign;
    };
    let length = case.length();
    // The bytes after the header are the MPDU without its FCS, rounded up to
    // a word. SOURCE: `HW_RX_CHAIN_LAPS_20261117` in
    // chips/esp32s31/registers/evidence/hw-rx-radio.toml.
    let length_agrees = word_padded(FLOOR + length) == FLOOR + written;
    let bytes_agree = (0..length).all(|offset| {
        // Duration and Sequence Control are the MAC's; so is the Retry flag.
        if matches!(offset, 2 | 3 | 22 | 23) {
            return true;
        }
        let expected = byte(case, sender, station, counter, offset);
        let seen = frame.get(offset).copied().unwrap_or(!expected);
        if offset == 1 {
            seen & !RETRY == expected & !RETRY
        } else {
            seen == expected
        }
    });
    Seen::Sender {
        case,
        bytes: bytes_agree,
        length: length_agrees,
    }
}

/// The sender's `single` frame, or a foreign one: a non-QoS Data frame whose
/// body bytes are each their offset's, checked up to the written bytes'
/// last word, which may be padding.
fn pattern(frame: &[u8], written: usize, kind: u8) -> Seen {
    const BODY: usize = 24;
    let checked = written.saturating_sub(3);
    let body = (BODY..checked).all(|offset| frame.get(offset) == Some(&(offset as u8)));
    if kind == 0x08 && checked > BODY && body {
        Seen::Pattern { written }
    } else {
        Seen::Foreign
    }
}

/// The descriptors a frame of `case` takes: its header and the MPDU without
/// its FCS, padded to a word, in buffers of [`SIZE`]
/// (`HW_RX_CHAIN_LAPS_20261117`).
const fn expected_descriptors(case: Case) -> usize {
    // `SIZE` is a constant above zero: the division cannot fail.
    (word_padded(FLOOR + case.length()) + (SIZE - 1)) / SIZE
}

/// What a window serves with.
struct Service<'a> {
    ring: &'a mut oer_portable_memory::Occupied<'static, Ring>,
    arena: Arena<RingRx, BYTES>,
    spares: &'a mut heapless::Vec<Handle<RingRx>, SPARES>,
    seen: &'a mut MacSeen,
    station: [u8; 6],
    sender: [u8; 6],
}

/// The long places a window's chains are joined into.
const PLACES: usize = 2;

/// Serve the ring for `millis` through the keeper: every single rebound for
/// a spare, every chain joined into a long place, each checked as it comes
/// down and its buffer or place sent back up.
async fn window(
    service: &mut Service<'_>,
    cycles: oer_chips_esp32s31_hal::system::cycles::CycleCounter,
    millis: u32,
    mut chains: Option<&mut ChainRecord>,
    timer: &CooperativeTimer<'_>,
) -> Result<Counts, Failure> {
    let end = timer
        .now()
        .checked_add(Duration::from_millis(millis))
        .ok_or((phase::RECEIVE, 0))?;
    let mut counts = Counts::default();
    let Service {
        ring,
        arena,
        spares: kept,
        seen,
        station,
        sender,
    } = service;
    let (arena, station, sender) = (*arena, *station, *sender);
    // The three queues, on this one task: the keeper's ends and the probe's.
    let mut store = [[0_u8; COPY]; PLACES];
    let mut down_queue = AffineSpscQueue::<keeper::Down<'_, Handle<RingRx>, COPY>, RING>::new();
    let mut spare_queue = AffineSpscQueue::<Handle<RingRx>, SPARES>::new();
    let mut place_queue = AffineSpscQueue::<Place<'_, COPY>, PLACES>::new();
    let (down_tx, down_rx) = down_queue.split();
    let (spares_up, spares_rx) = spare_queue.split();
    let (places_up, places_rx) = place_queue.split();
    let mut ends = Ends::<'_, '_, Handle<RingRx>, COPY, COPY, RING, SPARES, PLACES> {
        down: down_tx,
        spares: spares_rx,
        places: places_rx,
    };
    while let Some(spare) = kept.pop() {
        if let Err(AffineSpscTrySendError(spare)) = spares_up.try_send(spare) {
            // A slot for every spare: not a case. Kept at rest.
            let _ = kept.push(spare);
            break;
        }
    }
    for place in &mut store {
        if places_up.try_send(place).is_err() {
            break;
        }
    }
    while timer.now() < end {
        let mut serving = ring.service(&cycles);
        let mut walk = serving.walk();
        let served = ends.serve(&mut Recording {
            walk: &mut walk,
            record: chains.as_deref_mut(),
            station,
            sender,
        });
        // The walk's end is the order's, taken here: the walker's anomaly is
        // counted for the probe's record.
        match walk.end() {
            Ok(()) => {}
            Err(Anomaly::Length { .. }) => {
                counts.length_anomalies = counts.length_anomalies.saturating_add(1);
            }
            Err(Anomaly::DoorbellPending) => {
                counts.doorbell_anomalies = counts.doorbell_anomalies.saturating_add(1);
            }
        }
        counts.singles = counts.singles.saturating_add(served.rebound);
        counts.chains = counts
            .chains
            .saturating_add(served.joined)
            .saturating_add(served.longer);
        // Longer than a place: no frame of the sender.
        counts.foreign = counts.foreign.saturating_add(served.longer);
        while let Ok(down) = down_rx.try_receive() {
            match down {
                keeper::Down::Rebound { buffer, len } => {
                    tally(
                        check(arena.bytes(&buffer), len, station, sender),
                        &mut counts,
                    );
                    if let Err(AffineSpscTrySendError(buffer)) = spares_up.try_send(buffer) {
                        // A slot for every spare: not a case. Kept at rest.
                        let _ = kept.push(buffer);
                    }
                }
                keeper::Down::Joined { place, len } => {
                    tally(
                        check(place.get(..len).unwrap_or(&[]), len, station, sender),
                        &mut counts,
                    );
                    if places_up.try_send(place).is_err() {
                        break;
                    }
                }
            }
        }
        counts.interrupts.take_round(seen);
        wait_micros(timer, 200).await;
    }
    counts.interrupts.take_round(seen);
    counts.interrupts.take_record();
    // Every spare back at rest.
    while let Ok(spare) = ends.spares.try_receive() {
        let _ = kept.push(spare);
    }
    Ok(counts)
}

/// A frame's check, counted.
fn tally(seen: Seen, counts: &mut Counts) {
    match seen {
        Seen::Foreign => counts.foreign = counts.foreign.saturating_add(1),
        Seen::Pattern { written } => {
            counts.patterns = counts.patterns.saturating_add(1);
            counts.pattern_written = u32::try_from(written).unwrap_or(u32::MAX);
        }
        Seen::Sender { bytes, length, .. } => {
            counts.sender = counts.sender.saturating_add(1);
            counts.mismatched = counts.mismatched.saturating_add(u32::from(!bytes));
            counts.lengths = counts.lengths.saturating_add(u32::from(!length));
        }
    }
}

impl ChainRecord {
    /// A joined chain of `count` descriptors, checked as `seen`.
    fn chain(&mut self, seen: &Seen, count: u32) {
        let Seen::Sender {
            case,
            bytes,
            length,
        } = seen
        else {
            return;
        };
        let Some(per) = CASES
            .iter()
            .position(|each| each == case)
            .and_then(|at| self.cases.get_mut(at))
        else {
            return;
        };
        per.chains = per.chains.saturating_add(1);
        per.least = if per.chains == 1 {
            count
        } else {
            per.least.min(count)
        };
        per.most = per.most.max(count);
        let descriptors = expected_descriptors(*case) as u32;
        per.mismatched = per
            .mismatched
            .saturating_add(u32::from(!bytes || !length || count != descriptors));
    }
}

/// The order's walk as the keeper sees it, for the probe's record: each
/// chain's continuation words as it is offered, and its descriptors against
/// its case as it is joined, read from the place it was joined into.
struct Recording<'r, 'w, P: Port<RING>> {
    walk: &'r mut Order<'w, RING, P>,
    record: Option<&'r mut ChainRecord>,
    station: [u8; 6],
    sender: [u8; 6],
}

/// A chain of a recorded walk.
struct RecordingChain<'u, 'w, P: Port<RING>> {
    chain: ChainUnit<'u, 'w, RING, P>,
    record: Option<&'u mut ChainRecord>,
    station: [u8; 6],
    sender: [u8; 6],
}

/// A recorded chain inside the limits of its join.
struct RecordingFit<'u, 'w, P: Port<RING>, const L: usize> {
    fit: ChainFit<'u, 'w, RING, P, L>,
    count: u32,
    record: Option<&'u mut ChainRecord>,
    station: [u8; 6],
    sender: [u8; 6],
}

impl<'w, P> keeper::Walk for Recording<'_, 'w, P>
where
    P: Port<RING, Control = Option<WifiRxDmaDescriptorControl>>,
{
    type Buffer = P::Buffer;
    type Blocked = RebindBlocked;
    type Single<'u>
        = SingleUnit<'u, 'w, RING, P>
    where
        Self: 'u;
    type Chain<'u>
        = RecordingChain<'u, 'w, P>
    where
        Self: 'u;

    fn next_unit(
        &mut self,
    ) -> Option<keeper::Unit<SingleUnit<'_, 'w, RING, P>, RecordingChain<'_, 'w, P>>> {
        match self.walk.next_unit()? {
            Offered::Single(single) => Some(keeper::Unit::Single(single)),
            Offered::Chain(chain) => {
                if let Some(record) = self.record.as_deref_mut() {
                    for (position, word) in chain.continuations().enumerate() {
                        if let Some(word) = word {
                            record.words.add(usize::from(position != 0), word.bits());
                        }
                    }
                }
                Some(keeper::Unit::Chain(RecordingChain {
                    chain,
                    record: self.record.as_deref_mut(),
                    station: self.station,
                    sender: self.sender,
                }))
            }
        }
    }
}

impl<'u, 'w, P: Port<RING>> keeper::Chain for RecordingChain<'u, 'w, P> {
    type Blocked = RebindBlocked;
    type Fit<const L: usize> = RecordingFit<'u, 'w, P, L>;

    fn fit<const L: usize>(
        self,
    ) -> Result<RecordingFit<'u, 'w, P, L>, (keeper::FitRefused<RebindBlocked>, Self)> {
        let count = u32::try_from(self.chain.count()).unwrap_or(u32::MAX);
        let Self {
            chain,
            record,
            station,
            sender,
        } = self;
        match keeper::Chain::fit::<L>(chain) {
            Ok(fit) => Ok(RecordingFit {
                fit,
                count,
                record,
                station,
                sender,
            }),
            Err((refused, chain)) => Err((
                refused,
                RecordingChain {
                    chain,
                    record,
                    station,
                    sender,
                },
            )),
        }
    }

    fn discard(self) -> Result<(), (RebindBlocked, Self)> {
        let Self {
            chain,
            record,
            station,
            sender,
        } = self;
        keeper::Chain::discard(chain).map_err(|(blocked, chain)| {
            (
                blocked,
                RecordingChain {
                    chain,
                    record,
                    station,
                    sender,
                },
            )
        })
    }
}

impl<P: Port<RING>, const L: usize> keeper::Fit<L> for RecordingFit<'_, '_, P, L> {
    fn join(self, place: &mut [u8; L]) -> usize {
        let len = keeper::Fit::join(self.fit, place);
        if let Some(record) = self.record {
            let seen = check(
                place.get(..len).unwrap_or(&[]),
                len,
                self.station,
                self.sender,
            );
            record.chain(&seen, self.count);
        }
        len
    }
}

/// `request`'s waits on the radio level's timer, each read on the system
/// timer's clock and the hart's cycle counter, with the alarm handler's
/// entries over it and its last entry's cycle stamp.
async fn level_wait(
    timer: &CooperativeTimer<'_>,
    cycles: oer_chips_esp32s31_hal::system::cycles::CycleCounter,
    request: service::LevelWait,
) -> service::LevelWaited {
    use core::sync::atomic::Ordering::Relaxed;
    let cycles_per_micro = oer_portable_settle::SettleLimit::new(Duration::from_micros(1))
        .map_or(1, |micro| cycles.cycles(micro));
    let micros = u64::from(request.micros);
    let mut waits = heapless::Vec::new();
    let idle_before = idle_now();
    for _ in 0..usize::from(request.count).min(service::LEVEL_WAITS) {
        let alarms = ALARMS.load(Relaxed);
        let began = timer.now();
        let began_cycles = cycles.sample();
        let Some(full) = began.checked_add(Duration::from_micros(micros)) else {
            break;
        };
        let Some(half) = began.checked_add(Duration::from_micros(micros / 2)) else {
            break;
        };
        match request.withdraw {
            service::Withdraw::Alone => timer.wait_until(full).await,
            service::Withdraw::Kept => {
                let (mut first, mut last) = (
                    core::pin::pin!(timer.wait_until(half)),
                    core::pin::pin!(timer.wait_until(full)),
                );
                core::future::poll_fn(|cx| {
                    let first = first.as_mut().poll(cx);
                    match (first, last.as_mut().poll(cx)) {
                        (core::task::Poll::Ready(()), core::task::Poll::Ready(())) => {
                            core::task::Poll::Ready(())
                        }
                        _ => core::task::Poll::Pending,
                    }
                })
                .await;
            }
            service::Withdraw::Dropped => {
                {
                    let mut first = core::pin::pin!(timer.wait_until(half));
                    // Asked in this entry; the next entry lets it go.
                    let mut asked = false;
                    core::future::poll_fn(|cx| {
                        if asked {
                            return core::task::Poll::Ready(());
                        }
                        asked = true;
                        let _ = first.as_mut().poll(cx);
                        cx.waker().wake_by_ref();
                        core::task::Poll::Pending
                    })
                    .await;
                }
                timer.wait_until(full).await;
            }
        }
        let ended_cycles = cycles.sample();
        let ended = timer.now();
        let _ = waits.push(service::WaitSample {
            systimer_micros: u32::try_from(ended.saturating_duration_since(began).as_micros())
                .unwrap_or(u32::MAX),
            cycles: ended_cycles.wrapping_sub(began_cycles),
            alarm_to_poll_cycles: ended_cycles.wrapping_sub(ALARMED_AT.load(Relaxed)),
            alarms: ALARMS.load(Relaxed).wrapping_sub(alarms),
        });
    }
    let idle_after = idle_now();
    service::LevelWaited::Waited {
        waits,
        cycles_per_micro,
        idle: idle_before
            .zip(idle_after)
            .map(|(before, after)| service::IdleSpan {
                wakes: after.wakes.wrapping_sub(before.wakes),
                micros: u32::try_from(after.idle_us.wrapping_sub(before.idle_us))
                    .unwrap_or(u32::MAX),
            }),
    }
}

/// Hart 0's idle account now (`cpu-load`), read on hart 0, which writes it
/// with interrupts masked.
#[cfg(oer_cpu_load)]
fn idle_now() -> Option<oer_chips_family_platform_executor::IdleReading> {
    oer_chips_family_platform_executor::IDLE
        .first()
        .map(oer_chips_family_platform_executor::IdleAccount::read)
}

/// A build without the idle account (`cpu-load`) reads none.
#[cfg(not(oer_cpu_load))]
fn idle_now() -> Option<oer_chips_family_platform_executor::IdleReading> {
    None
}

/// Wait `micros` on the radio level's timer.
async fn wait_micros(timer: &impl Timer, micros: u64) {
    if let Some(at) = timer.now().checked_add(Duration::from_micros(micros)) {
        timer.wait_until(at).await;
    }
}

/// The microseconds since `since`.
fn micros_since(since: Instant) -> u32 {
    u32::try_from(
        EmbassyClock
            .now()
            .saturating_duration_since(since)
            .as_micros(),
    )
    .unwrap_or(u32::MAX)
}

// ---------------------------------------------------------------- host

oer_protocols_hil_agent::image_keys! {
    /// The receiver: the base module and the receiver's requests.
    KEYS = [ReceiverRequest]
}

/// What the receiver announces in its Hello.
const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image {
    keys: KEYS,
    maximum_payload_bytes: service::MAXIMUM_PAYLOAD_BYTES,
};

/// The console's state: only the console's task touches it.
static WRITER: static_cell::ConstStaticCell<oer_hil_agent::Writer> =
    static_cell::ConstStaticCell::new(oer_hil_agent::Writer::new());

/// What the radio level's task gives for a command: one variant an
/// endpoint's answer, a refusal included. Its copy into the hand-over's
/// place and out of it is a payload's copy.
pub(crate) enum Answer {
    SnapshotPage(service::SnapshotPage),
    BroughtUp(service::BroughtUp),
    Counters(service::Counters),
    Stopped(service::Stopped),
    Expecting(service::Expecting),
    Windowed(service::Windowed),
    Stood(service::Stood),
    Turned(service::Turned),
    HandedOver(service::HandedOver),
    TakenDown(service::TakenDown),
    Resetting(service::Resetting),
    LevelWaited(service::LevelWaited),
    LevelRestarted(service::LevelRestarted),
}

impl From<service::LevelRestarted> for Answer {
    fn from(answer: service::LevelRestarted) -> Self {
        Self::LevelRestarted(answer)
    }
}

impl From<service::LevelWaited> for Answer {
    fn from(answer: service::LevelWaited) -> Self {
        Self::LevelWaited(answer)
    }
}

impl From<service::Resetting> for Answer {
    fn from(answer: service::Resetting) -> Self {
        Self::Resetting(answer)
    }
}

impl From<service::TakenDown> for Answer {
    fn from(answer: service::TakenDown) -> Self {
        Self::TakenDown(answer)
    }
}

impl From<service::SnapshotPage> for Answer {
    fn from(answer: service::SnapshotPage) -> Self {
        Self::SnapshotPage(answer)
    }
}

impl From<service::BroughtUp> for Answer {
    fn from(answer: service::BroughtUp) -> Self {
        Self::BroughtUp(answer)
    }
}

impl From<service::Counters> for Answer {
    fn from(answer: service::Counters) -> Self {
        Self::Counters(answer)
    }
}

impl From<service::Stopped> for Answer {
    fn from(answer: service::Stopped) -> Self {
        Self::Stopped(answer)
    }
}

impl From<service::Expecting> for Answer {
    fn from(answer: service::Expecting) -> Self {
        Self::Expecting(answer)
    }
}

impl From<service::Windowed> for Answer {
    fn from(answer: service::Windowed) -> Self {
        Self::Windowed(answer)
    }
}

impl From<service::Stood> for Answer {
    fn from(answer: service::Stood) -> Self {
        Self::Stood(answer)
    }
}

impl From<service::Turned> for Answer {
    fn from(answer: service::Turned) -> Self {
        Self::Turned(answer)
    }
}

impl From<service::HandedOver> for Answer {
    fn from(answer: service::HandedOver) -> Self {
        Self::HandedOver(answer)
    }
}

/// What the radio level's task gives back for a command: its answer, or, for
/// the hand-over, its two readings of the cycle counter, which its owner
/// turns into the answer with its own two.
#[expect(
    clippy::large_enum_variant,
    reason = "the hand-over's place holds one outcome by value; its size is the largest answer's, the marks' variant rides in it"
)]
pub(crate) enum Outcome {
    Answer(Answer),
    Marks(Marks),
    /// The end asked by a restart, answered at rest: the task returns its
    /// start next.
    Ending,
}

/// The radio level's task's readings of the hart's cycle counter for one
/// hand-over: when it had taken the command, and when it answered.
pub(crate) struct Marks {
    taken: u32,
    answering: u32,
}

impl oer_hil_agent::serve::Answer for Answer {
    fn write<'f>(
        &self,
        frame: oer_hil_agent::serve::Frame<'f>,
    ) -> oer_hil_agent::serve::Written<'f> {
        match self {
            Self::SnapshotPage(answer) => frame.write(answer),
            Self::BroughtUp(answer) => frame.write(answer),
            Self::Counters(answer) => frame.write(answer),
            Self::Stopped(answer) => frame.write(answer),
            Self::Expecting(answer) => frame.write(answer),
            Self::Windowed(answer) => frame.write(answer),
            Self::Stood(answer) => frame.write(answer),
            Self::Turned(answer) => frame.write(answer),
            Self::HandedOver(answer) => frame.write(answer),
            Self::TakenDown(answer) => frame.write(answer),
            Self::Resetting(answer) => frame.write(answer),
            Self::LevelWaited(answer) => frame.write(answer),
            Self::LevelRestarted(answer) => frame.write(answer),
        }
    }
}

/// The radio's owner, running on the application's level: the console calls
/// it for each command, and it commands the radio level's task through the
/// radio's hand-over, whose asking end it holds alone.
pub(crate) struct Owner {
    commands: crate::radio::Commands<ReceiverCommand, Outcome, RadioNotify>,
    /// The radio level's task, running: its retirement is the owner's.
    radio: RadioLine,
    /// The owner's own pend of the radio level's line: a restart's late
    /// pend and its control.
    pend: RadioPend,
    /// The proof that the owner runs on hart 0, the radio level's.
    hart: oer_portable_riscv::OnHart<0>,
    /// The hart's cycle counter, a copy as the drivers have theirs: the
    /// hand-over's two ends are on this hart.
    cycles: oer_chips_esp32s31_hal::system::cycles::CycleCounter,
    /// The adopted rate's cycles of one microsecond, rounded up.
    cycles_per_micro: u32,
}

impl oer_hil_agent::serve::Run<Owner> for ReceiverCommand {
    type Answer = Answer;
    type Trap = core::convert::Infallible;
    async fn run(self, owner: &mut Owner) -> oer_hil_agent::serve::Ran<Answer, Self::Trap> {
        use oer_hil_agent::serve::{After, Unanswered};
        let restart = match self {
            ReceiverCommand::LevelRestart(request) => Some(request.disabled),
            _ => None,
        };
        // One command is in work at a time by the console's borrow of the
        // owner, so the command's place is free.
        // Asked: before the hand.
        let asked = owner.cycles.sample();
        owner.commands.hand(self).map_err(|_| Unanswered)?;
        let given = owner.commands.answered().await;
        // Answered: the answer is the owner's.
        let answered = owner.cycles.sample();
        match given {
            oer_portable_memory::Answered::Given(Outcome::Answer(answer)) => {
                Ok((answer, After::Nothing))
            }
            // The radio level's task ended at rest: the owner retires it and
            // starts it again with what it gave back.
            oer_portable_memory::Answered::Given(Outcome::Ending) => {
                let Some(disabled) = restart else {
                    return Err(Unanswered);
                };
                let pend = &owner.pend;
                let restarted = crate::radio::restart(
                    &mut owner.radio,
                    &owner.hart,
                    |hart| pend.from_task(hart),
                    &POLLS,
                    disabled,
                )
                .await;
                Ok((Answer::LevelRestarted(restarted), After::Nothing))
            }
            oer_portable_memory::Answered::Given(Outcome::Marks(Marks { taken, answering })) => {
                let spans = service::HandedOver::Spans {
                    down: taken.wrapping_sub(asked),
                    held: answering.wrapping_sub(taken),
                    up: answered.wrapping_sub(answering),
                    cycles_per_micro: owner.cycles_per_micro,
                };
                Ok((Answer::HandedOver(spans), After::Nothing))
            }
            // The radio level's task dropped its permit.
            oer_portable_memory::Answered::Unanswered => Err(Unanswered),
        }
    }
}

/// What the radio's owner gives at once: its cold snapshot, read at the
/// composition before the radio's parts went to the radio level's task.
pub(crate) struct Observing {
    cold: pair::Readings,
}

impl service::ReceiverObserver for Observing {
    fn snapshot_cold(&mut self, request: service::SnapshotCold) -> service::SnapshotPage {
        pair::page(&self.cold, request.page)
    }
}

/// The radio's hand-over between its owner and the radio level's task.
static RADIO: static_cell::StaticCell<
    crate::radio::Handover<ReceiverCommand, Outcome, RadioNotify>,
> = static_cell::StaticCell::new();

/// What the host's link takes at boot: the console, this boot's identity,
/// what the adoption read and the mailbox's console end.
pub(crate) struct Host {
    pub(crate) console: usb::Console,
    pub(crate) boot: u64,
    pub(crate) records: oer_hil_agent::Records,
    pub(crate) writer: &'static mut oer_hil_agent::Writer,
    pub(crate) observing: Observing,
    pub(crate) owner: Owner,
}

/// How the receiver's serving ends: the console's transport broke.
enum Ended {
    Console,
}

/// The application level's task: the HIL console, which hands each request
/// to the radio level's worker through the mailbox and writes the worker's
/// answers. Its own worker never ends: the receiver's work is the radio
/// level's.
async fn host_task(host: Host) {
    let Host {
        console,
        boot,
        records,
        writer,
        mut observing,
        mut owner,
    } = host;
    match oer_hil_agent::serve::<_, ReceiverRequest, _, _, _>(
        console,
        boot,
        records,
        IMAGE,
        oer_hil_agent::Mount {
            writer,
            observer: &mut observing,
            commander: &mut owner,
        },
        Ended::Console,
    )
    .await
    {
        Err(Ended::Console) => fail(name!("console"; 32)),
        Ok(never) => match never {},
    }
}

type SessionRun = impl core::future::Future<Output = RadioStart>;

/// The radio level's one task: the worker that drives the radio, each step
/// as the host asks for it, under its timer's driver, its polls counted.
/// Ended at rest by a restart, it gives its start back whole.
#[define_opaque(SessionRun)]
fn session_future(start: RadioStart) -> SessionRun {
    async move {
        let RadioStart {
            parts,
            ring,
            work,
            reset,
            mut alarm,
        } = start;
        let timer = TaskTimer::new(EmbassyClock);
        // Made in this future's own state, once: each poll counted. Its
        // borrow of the alarm ends with the block.
        let worked = {
            let mut driven = core::pin::pin!(oer_chips_family_platform_executor::level::drive(
                &timer,
                &mut alarm,
                worker(parts, ring, work, reset, &timer),
            ));
            core::future::poll_fn(|cx| {
                POLLS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
                driven.as_mut().poll(cx)
            })
            .await
        };
        match worked {
            Ok(Returned { parts, ring, work }) => RadioStart {
                parts,
                ring,
                work,
                reset,
                alarm,
            },
            Err(Ended::Console) => fail(name!("console"; 32)),
        }
    }
}

/// What the worker gives back at its end at rest: the radio reunited, the
/// ring's parts and the hand-over's end.
struct Returned {
    parts: SessionParts,
    ring: RingParts,
    work: RadioWork,
}

/// The first `N` items of `items`, or `None` when it has fewer.
fn first_of<T, const N: usize>(items: impl Iterator<Item = T>) -> Option<[T; N]> {
    let mut collected = heapless::Vec::<T, N>::new();
    for item in items.take(N) {
        collected.push(item).ok()?;
    }
    collected.into_array().ok()
}

/// A turn's failure to close RF: the phase it names.
const CLOSE: u32 = 13;
/// A turn's failure to wake RF: the phase it names.
const WAKE: u32 = 14;
/// A power turn's failure: the phase it names, its step the index.
const POWER_TURN: u32 = 15;
/// A take-down's phase.
const TAKE_DOWN: u32 = 16;

/// The receiver's power and clock words at its points: the words at each
/// point the run has reached.
#[derive(Default)]
struct PowerRecord {
    woken: Option<pair::PowerReadings>,
    first: Option<(pair::PowerReadings, pair::PowerReadings)>,
    last: Option<(pair::PowerReadings, pair::PowerReadings)>,
}

impl PowerRecord {
    /// The words kept at `which`, when the run has reached it.
    fn at<'a>(
        &'a self,
        held: &'a crate::radio::Held,
        which: service::PowerPoint,
    ) -> Option<&'a pair::PowerReadings> {
        match which {
            service::PowerPoint::BroughtPowered => Some(&held.powered),
            service::PowerPoint::Woken => self.woken.as_ref(),
            service::PowerPoint::FirstDown => self.first.as_ref().map(|(down, _)| down),
            service::PowerPoint::FirstUp => self.first.as_ref().map(|(_, up)| up),
            service::PowerPoint::LastDown => self.last.as_ref().map(|(down, _)| down),
            service::PowerPoint::LastUp => self.last.as_ref().map(|(_, up)| up),
            // The worker's, between two registrations.
            service::PowerPoint::TakenDown => None,
        }
    }

    /// A power turn's two readings: the first turn's stay, the last's are
    /// replaced.
    fn turned(&mut self, down: pair::PowerReadings, up: pair::PowerReadings) {
        if self.first.is_none() {
            self.first = Some((down.clone(), up.clone()));
        }
        self.last = Some((down, up));
    }
}

/// The radio's power and clock words as they are.
fn power_words(radio: &Radio) -> pair::PowerReadings {
    let observed = radio.observe_power();
    let platform = radio.observe_platform_clocks(&observed.1);
    pair::power_words(observed, platform)
}

/// The power words after a take-down. The last release leaves the modem's
/// register bus clock off (`tasks/474`), so the modem's words read
/// unreadable: the probe opens the clock for one more reading by its own
/// claim of the word, closes it again, and takes from that reading only the
/// words the first could not read. Every other word is the first reading's,
/// the bus clock's own among them.
fn taken_down_words(radio: &Radio) -> pair::PowerReadings {
    let mut words = power_words(radio);
    if words
        .iter()
        .all(|reading| reading.value != service::Value::Unreadable)
    {
        return words;
    }
    let mut bus = modem_bus_clock();
    bus.modify_modem_ctrl0(|w| {
        w.set_reg_modem_clk_en(
            oer_chips_esp32s31_pac::hp_sys_clkrst::modem_ctrl0::RegModemClkEn::Enabled,
        );
    });
    let opened = power_words(radio);
    bus.modify_modem_ctrl0(|w| {
        w.set_reg_modem_clk_en(
            oer_chips_esp32s31_pac::hp_sys_clkrst::modem_ctrl0::RegModemClkEn::Disabled,
        );
    });
    for reading in words.iter_mut() {
        if reading.value == service::Value::Unreadable
            && let Some(found) = opened
                .iter()
                .find(|other| other.item == reading.item && other.index == reading.index)
        {
            reading.value = found.value;
        }
    }
    words
}

/// The modem's register bus clock word, `HP_SYS_CLKRST.MODEM_CTRL0`, taken
/// by the probe to read the modem's words after a take-down: a probe's
/// means, outside every owner's contract.
fn modem_bus_clock() -> oer_chips_esp32s31_pac::hp_sys_clkrst::HpSysClkrstRadio {
    #[allow(
        unsafe_code,
        reason = "the probe opens the modem's bus clock behind the HAL to read the modem's words at rest"
    )]
    #[allow(
        clippy::disallowed_methods,
        reason = "the probe opens the modem's bus clock behind the HAL to read the modem's words at rest"
    )]
    // SAFETY: the word is the radio domain's (the modem clock accounting's
    // power state). The probe writes the bus clock's field on this one task
    // while no registration is alive, so no other code runs on the word;
    // it closes the clock again at once and lets the block go. The block is
    // a volatile access at a fixed address with no reference to memory.
    unsafe {
        oer_chips_esp32s31_pac::hp_sys_clkrst::HpSysClkrstRadio::new(
            oer_portable_mmio::assume_owned::<
                oer_chips_esp32s31_pac::hp_sys_clkrst::HpSysClkrstRadioClaim,
            >(),
        )
    }
}

/// What a power turn gives back: RF open again, the turn's times, the
/// clocked client with its block reset, and the words read after the
/// power-down and after the power-up and clocks.
struct PowerTurned<'a, 't> {
    open: RfOpen<'a, 't>,
    rf: service::TurnedRf,
    clocked: WifiClocked,
    reset: oer_chips_esp32s31_hal::radio::ieee80211::init::MacBlockReset,
    down: pair::PowerReadings,
    up: pair::PowerReadings,
}

/// A turn of power: RF closed, Wi-Fi's clocks released, coexistence left
/// and Wi-Fi powered down, the words read; Wi-Fi powered up, its clocks and
/// coexistence again, the words read; RF woken with its registration kept,
/// the tracking pass when due, the MAC's first reset.
async fn power_turn<'a, 't>(
    held: &mut crate::radio::Held,
    open: RfOpen<'a, 't>,
    access: RadioAccess,
    clocks_on: WifiClocksOn,
    timer: &CooperativeTimer<'_>,
    platform: &mut (),
) -> Result<PowerTurned<'a, 't>, Failure> {
    let began = timer.now();
    let mut closed = apart!(oer_chips_esp32s31_radio_phy::close::<_, RomShortDelay, _>(
        open, platform
    ))
    .map_err(|_| (POWER_TURN, 0))?;
    let close_micros = crate::radio::micros_between(began, timer.now());
    let began = timer.now();
    let (clocked, first, down, up) = {
        let radio = closed.radio();
        let powered = WifiClocked::from_running(access, clocks_on).release_clocks(radio);
        let absent = radio.leave_coex(held.coex.take().ok_or((POWER_TURN, 2))?);
        let cold = powered.power_down(radio, &absent);
        let down = power_words(radio);
        let powered = cold.power_up(radio);
        let (clocked, first) = powered.enable_clocks(radio);
        held.coex = Some(radio.enter_coex(absent));
        (clocked, first, down, power_words(radio))
    };
    let power_micros = crate::radio::micros_between(began, timer.now());
    let began = timer.now();
    let open = apart!(oer_chips_esp32s31_radio_phy::wake::<_, RomShortDelay>(
        closed
    ))
    .map_err(|_| (POWER_TURN, 8))?;
    let wake_micros = crate::radio::micros_between(began, timer.now());
    let mut open = apart!(track_if_due(open, timer, platform))?;
    let reset = open
        .radio()
        .reset_wifi_mac_block(clocked.clocks_on(), first, crate::radio::CBW);
    Ok(PowerTurned {
        open,
        rf: service::TurnedRf::PowerTurned {
            close_micros,
            power_micros,
            wake_micros,
        },
        clocked,
        reset,
        down,
        up,
    })
}

/// RF closed and woken again over the radio in `slot`, as the vendor's last
/// `esp_phy_disable` and next `esp_phy_enable`: RF's proof again and the
/// close's and the wake's times in microseconds.
/// The power detector's conversions a tracking pass reads.
#[derive(Default)]
struct ConversionTally(service::Conversions);

impl ConversionTally {
    const fn conversions(&self) -> service::Conversions {
        self.0
    }
}

impl PhyTargetObserver for &mut ConversionTally {
    fn tx_sar_wait(&mut self, elapsed_micros: u64, observations: u16, ready: bool) {
        let conversions = &mut self.0;
        conversions.most_observations = conversions.most_observations.max(observations);
        if !ready {
            conversions.not_ready = conversions.not_ready.saturating_add(1);
            return;
        }
        let elapsed = crate::radio::saturated(elapsed_micros);
        if conversions.ready == 0 {
            conversions.earliest_micros = elapsed;
            conversions.latest_micros = elapsed;
        } else {
            conversions.earliest_micros = conversions.earliest_micros.min(elapsed);
            conversions.latest_micros = conversions.latest_micros.max(elapsed);
        }
        conversions.ready = conversions.ready.saturating_add(1);
    }
}

/// A tracking pass now, with the calibration threshold at zero so that the
/// common and the transmit branches are due, then the vendor's threshold
/// again: the pass's conversions and its time in microseconds.
async fn track_now<'a, 't>(
    mut open: RfOpen<'a, 't>,
    timer: &CooperativeTimer<'_>,
    platform: &mut (),
) -> Result<(RfOpen<'a, 't>, u32, service::Conversions), Failure> {
    let mut tally = ConversionTally::default();
    open.set_calibration_threshold(CalibrationThreshold::Diagnostic(0));
    let began = timer.now();
    let tracked = crate::radio::track(open, platform, &mut tally).await;
    let track_micros = crate::radio::micros_between(began, timer.now());
    let mut open = tracked?;
    open.set_calibration_threshold(CalibrationThreshold::Vendor);
    Ok((open, track_micros, tally.conversions()))
}

async fn close_and_wake<'a, 't>(
    open: RfOpen<'a, 't>,
    timer: &CooperativeTimer<'_>,
    platform: &mut (),
) -> Result<(RfOpen<'a, 't>, u32, u32, pair::PowerReadings), Failure> {
    let began = timer.now();
    let closed = apart!(oer_chips_esp32s31_radio_phy::close::<_, RomShortDelay, _>(
        open, platform
    ));
    let close_micros = crate::radio::micros_between(began, timer.now());
    let closed = closed.map_err(|_| (CLOSE, 0))?;
    let began = timer.now();
    let woken = apart!(oer_chips_esp32s31_radio_phy::wake::<_, RomShortDelay>(
        closed
    ));
    let wake_micros = crate::radio::micros_between(began, timer.now());
    let mut open = woken.map_err(|_| (WAKE, 0))?;
    let words = power_words(open.radio());
    Ok((open, close_micros, wake_micros, words))
}

/// The owners a turn passes through: the radio, the running MAC with its
/// clocks' proof, the walker's interrupt banks, the cold start's inputs and
/// the registered PHY.
struct Turns<'a> {
    access: Option<(RadioAccess, WifiClocksOn)>,
    mac_irq: &'a mut MacInterruptEnable,
    power_irq: &'a mut MacPowerInterruptRegisters,
    sources: &'a mut crate::radio::Sources,
    mac: MacColdStartConfig,
    channel: Ghz2_4Channel,
}

/// The permit of one command's result: the radio level's task names no
/// part of the HIL agent, only the service's request and answer types as
/// data.
type Reply<'a> = crate::radio::Done<'a, Outcome>;

/// Gives a command's result through its permit. A function of its own, so
/// that the waker call of the hand-over keeps its inline scope and the image's
/// stack analysis resolves it to the executor's vtable (`Fact::WakerVtables`).
#[inline(never)]
fn answer(done: Reply<'_>, body: impl Into<Answer>) {
    done.answer(Outcome::Answer(body.into()));
}

/// Answer `request` with its endpoint's refusal.
fn refuse(identity: Reply<'_>, request: ReceiverCommand, refusal: Refusal) {
    match request {
        ReceiverCommand::SnapshotUp(_) => {
            answer(identity, service::SnapshotPage::Refused(refusal));
        }
        ReceiverCommand::BringUp(_) => answer(identity, service::BroughtUp::Refused(refusal)),
        ReceiverCommand::ReceiveCounters(_) => {
            answer(identity, service::Counters::Refused(refusal));
        }
        ReceiverCommand::Stop(_) => answer(identity, service::Stopped::Refused(refusal)),
        ReceiverCommand::Expect(_) => answer(identity, service::Expecting::Refused(refusal)),
        ReceiverCommand::Window(_) => answer(identity, service::Windowed::Refused(refusal)),
        ReceiverCommand::Stall(_) => answer(identity, service::Stood::Refused(refusal)),
        ReceiverCommand::Turn(_) => answer(identity, service::Turned::Refused(refusal)),
        ReceiverCommand::HandOver(_) => answer(identity, service::HandedOver::Refused(refusal)),
        ReceiverCommand::TakeDown(_) => answer(identity, service::TakenDown::Refused(refusal)),
        ReceiverCommand::WarmReset(_) => answer(identity, service::Resetting::Refused(refusal)),
        ReceiverCommand::LevelWait(_) => answer(identity, service::LevelWaited::Refused(refusal)),
        ReceiverCommand::LevelRestart(_) => {
            answer(identity, service::LevelRestarted::Refused(refusal));
        }
        ReceiverCommand::PowerWords(_) => {
            answer(identity, service::SnapshotPage::Refused(refusal));
        }
    }
}

/// After the bring-up's failure or the stop: every step is refused, until
/// the next boot; the cold snapshot is the owner's and still answers.
async fn down(mut inbox: RadioWork) -> Result<core::convert::Infallible, Ended> {
    loop {
        let (request, identity) = inbox.next().await;
        refuse(identity, request, Refusal::Down);
    }
}

/// The receiver's worker: each step the host asks for, in its order. The
/// radio is split once; each registration's life is [`registered`], after
/// which the PHY is down, its parts rest in this frame and the next
/// bring-up registers it again. A restart asked at rest (before a bring-up,
/// or after a take-down) ends the worker: the radio reunited, its parts and
/// the ring's given back.
async fn worker(
    parts: SessionParts,
    ring: RingParts,
    mut inbox: RadioWork,
    reset: u32,
    waits: &TaskTimer,
) -> Result<Returned, Ended> {
    let identity = parts.identity;
    let cycles = parts.cycles;
    let book = crate::radio::WaitBook::default();
    let timer = CooperativeTimer::counted(waits, cycles, &book);
    let mut platform = ();
    let mut radio_memory = MaybeUninit::uninit();
    let mut phy_memory = MaybeUninit::uninit();
    let Placed {
        mut radio,
        mut right,
        rest,
    } = place(parts, &mut radio_memory);
    let mut resting = Resting::of(rest, ring);
    let mut taken_down = None;
    loop {
        let life = registered(
            Session {
                timer: &timer,
                radio: &mut radio,
                right: &mut right,
                memory: &mut phy_memory,
                platform: &mut platform,
                inbox: &mut inbox,
                taken_down: taken_down.as_ref(),
                cycles,
                identity,
                reset,
            },
            resting,
        )
        .await;
        match life {
            Err(Down) => return down(inbox).await.map(|never| match never {}),
            Ok(Lived::Rested(Rested {
                resting: next,
                words,
            })) => {
                resting = next;
                taken_down = Some(words);
            }
            Ok(Lived::Ending(at_rest)) => {
                let (rest, ring) = at_rest.into_parts();
                let parts = reunite(Placed { radio, right, rest }, cycles);
                return Ok(Returned {
                    parts,
                    ring,
                    work: inbox,
                });
            }
        }
    }
}

use oer_chips_esp32s31_radio_phy::{
    PhyState,
    owner::{ChipPhy, PhyStateRight},
};

/// The radio's parts a registration's life borrows from the worker's frame.
struct Session<'a, 't, 'i> {
    timer: &'a CooperativeTimer<'t>,
    radio: &'a mut Radio,
    right: &'a mut PhyStateRight<ChipPhy>,
    memory: &'a mut MaybeUninit<PhyState>,
    platform: &'a mut (),
    inbox: &'i mut RadioWork,
    /// The words read after the last take-down, before this registration.
    taken_down: Option<&'i pair::PowerReadings>,
    cycles: oer_chips_esp32s31_hal::system::cycles::CycleCounter,
    identity: oer_chips_esp32s31_radio_phy::PhyCalibrationIdentity,
    reset: u32,
}

/// The radio reunited from what `place` split, its place emptied: the
/// session's parts again. No register is written; it cannot refuse.
fn reunite(
    placed: Placed<'_>,
    cycles: oer_chips_esp32s31_hal::system::cycles::CycleCounter,
) -> SessionParts {
    let Placed { radio, right, rest } = placed;
    let crate::radio::Rest {
        wifi,
        coex,
        identity,
        mac_irq,
        power_irq,
        seed,
        station,
        ap,
    } = rest;
    SessionParts {
        radio: oer_chips_esp32s31_hal::system::root::RadioHardware::reunite(
            radio,
            oer_chips_esp32s31_hal::system::root::ProtocolPartitions {
                wifi,
                wifi_coex: coex,
                phy: right,
            },
        ),
        identity,
        mac_irq,
        power_irq,
        seed,
        station,
        ap,
        cycles,
    }
}

/// The ring's parts, claimed once at the composition: they ride in the
/// radio level's start and come back with its end (the table holds its
/// descriptors exclusively, so they are `Send`).
pub struct RingParts {
    table: RxTable<RING>,
    arena: Arena<RingRx, BYTES>,
    handles: [Handle<RingRx>; RING],
    spares: heapless::Vec<Handle<RingRx>, SPARES>,
    place: &'static mut MaybeUninit<Ring>,
    /// What the MAC handler raised, which each window takes.
    seen: MacSeen,
}

impl RingParts {
    /// The ring's parts, claimed once an image, with the reader's ends of
    /// what the MAC handler raises.
    fn claim(seen: MacSeen) -> Result<Self, Failure> {
        let table = RX_TABLE.take().ok_or((phase::RING, 0))?;
        let table = RxTable::place::<ChipDma>(table).map_err(|_| (phase::RING, 1))?;
        let (arena, mut fresh) = Arena::<RingRx, BYTES>::claim().ok_or((phase::RING, 2))?;
        let handles: [Handle<RingRx>; RING] = first_of(&mut fresh).ok_or((phase::RING, 3))?;
        let mut spares = heapless::Vec::<Handle<RingRx>, SPARES>::new();
        for spare in fresh {
            spares.push(spare).map_err(|_| (phase::RING, 5))?;
        }
        if spares.len() != SPARES {
            return Err((phase::RING, 5));
        }
        let place = RING_PLACE
            .try_init(MaybeUninit::uninit())
            .ok_or((phase::RING, 6))?;
        Ok(Self {
            table,
            arena,
            handles,
            spares,
            place,
            seen,
        })
    }
}

/// What rests between two registrations' lives: the bring-up's parts and
/// the ring's.
struct Resting {
    rest: crate::radio::Rest,
    table: RxTable<RING>,
    arena: Arena<RingRx, BYTES>,
    handles: [Handle<RingRx>; RING],
    spares: heapless::Vec<Handle<RingRx>, SPARES>,
    place: &'static mut MaybeUninit<Ring>,
    seen: MacSeen,
}

impl Resting {
    /// The bring-up's parts and the ring's, at rest.
    fn of(rest: crate::radio::Rest, ring: RingParts) -> Self {
        let RingParts {
            table,
            arena,
            handles,
            spares,
            place,
            seen,
        } = ring;
        Self {
            rest,
            table,
            arena,
            handles,
            spares,
            place,
            seen,
        }
    }

    /// The bring-up's parts and the ring's, apart again.
    fn into_parts(self) -> (crate::radio::Rest, RingParts) {
        let Self {
            rest,
            table,
            arena,
            handles,
            spares,
            place,
            seen,
        } = self;
        (
            rest,
            RingParts {
                table,
                arena,
                handles,
                spares,
                place,
                seen,
            },
        )
    }
}

/// How a registration's life ended: taken down and answered, ended at rest
/// by a restart, or [`Down`].
type Life = Result<Lived, Down>;

/// A life that left the parts at rest.
#[expect(
    clippy::large_enum_variant,
    reason = "a state is a sum: the parts at rest lie in the worker's frame either way"
)]
enum Lived {
    /// Taken down and answered: the next life follows.
    Rested(Rested),
    /// Ended at rest by a restart: the worker ends.
    Ending(Resting),
}

/// A life taken down and answered: the parts at rest and the words read
/// after the take-down.
struct Rested {
    resting: Resting,
    words: pair::PowerReadings,
}

/// A life stopped or failed: nothing runs until the next boot.
struct Down;

/// What a take-down did, or the registration to make after it, with the
/// guard gone.
enum Taken {
    Done {
        cycles: u32,
        polls: u32,
        finished: bool,
    },
    /// A registration to let go after `polls` polls.
    Registration { polls: u32 },
}

/// The record of the domain's last take-down, for the host.
fn record_of(
    record: oer_chips_esp32s31_hal::radio::domain::PhyTakeDown,
) -> service::TakeDownRecord {
    use oer_chips_esp32s31_hal::radio::domain::Written;
    let written = |written: Written| match written {
        Written::NotNeeded => service::Written::NotNeeded,
        Written::Made => service::Written::Made,
        Written::Missed => service::Written::Missed,
    };
    service::TakeDownRecord {
        close_control: written(record.close_control),
        bluetooth_restore: written(record.bluetooth_restore),
    }
}

/// One registration's life: the bring-up, the ring and the steps the host
/// asks for, until a stop or a take-down.
async fn registered<'a, 't>(session: Session<'a, 't, '_>, resting: Resting) -> Life {
    let Session {
        timer,
        radio,
        right,
        memory,
        platform,
        inbox,
        taken_down,
        cycles,
        identity,
        reset,
    } = session;
    let bring = loop {
        let (request, id) = inbox.next().await;
        match request {
            ReceiverCommand::BringUp(_) => break id,
            ReceiverCommand::LevelWait(request) => {
                answer(id, level_wait(timer, cycles, request).await);
            }
            // At rest: the end, answered before the task returns.
            ReceiverCommand::LevelRestart(_) => {
                id.answer(Outcome::Ending);
                return Ok(Lived::Ending(resting));
            }
            ReceiverCommand::PowerWords(request) => match (taken_down, request.which) {
                (Some(words), service::PowerPoint::TakenDown) => {
                    answer(id, pair::page(words, request.page));
                }
                _ => answer(id, service::SnapshotPage::Refused(Refusal::NoSuchPage)),
            },
            other => refuse(id, other, Refusal::NotUp),
        }
    };
    let Resting {
        rest,
        table,
        arena,
        handles,
        mut spares,
        place,
        mut seen,
    } = resting;
    let (ap, seed) = (rest.ap, rest.seed);
    let up = async {
        let brought = apart!(bring_up(timer, radio, right, memory, rest, platform))?;
        let Brought {
            open,
            register_polls,
            register_micros,
            waits,
            mut clocked,
            first,
            mut walker,
            mut sources,
            mac,
            channel,
            mut mac_irq,
            mut power_irq,
            station,
            held,
        } = brought;
        let mut open = open;
        let reset =
            open.radio()
                .reset_wifi_mac_block(clocked.clocks_on(), first, crate::radio::CBW);
        let (prepared, open) = apart!(prepare(
            &mut clocked,
            open,
            &mut walker,
            &mut sources,
            reset,
            mac,
            channel,
            timer,
            platform,
        ))?;
        let (mut access, clocks_on) = clocked.into_running();
        let parts = RxRingParts {
            table,
            walker,
            arena,
            ring: handles,
        };
        let (ring, enabled) = begin::<_, BYTES, RING, RING_LONGEST>(
            &mut access,
            &mut mac_irq,
            &mut power_irq,
            prepared,
            place,
            parts,
        );
        Ok((
            (open, register_micros, register_polls, waits),
            access,
            clocks_on,
            ring,
            enabled,
            sources,
            mac,
            channel,
            mac_irq,
            power_irq,
            station,
            held,
        ))
    };
    let (
        (mut open, register_micros, register_polls, waits),
        access,
        clocks_on,
        ring,
        enabled,
        mut sources,
        mac,
        channel,
        mut mac_irq,
        mut power_irq,
        station,
        mut held,
    ) = match up.await {
        Ok(up) => up,
        Err((phase, index)) => {
            answer(
                bring,
                service::BroughtUp::Failed(service::Failure { phase, index }),
            );
            return Err(Down);
        }
    };
    answer(
        bring,
        service::BroughtUp::Up {
            station,
            ap,
            register_micros,
            waits,
            register_polls,
        },
    );
    let up = pair::up(reset, &mut open, identity);
    let mut turns = Turns {
        access: Some((access, clocks_on)),
        mac_irq: &mut mac_irq,
        power_irq: &mut power_irq,
        sources: &mut sources,
        mac,
        channel,
    };
    let mut sender = None;
    let mut record = PowerRecord::default();
    let mut receiving = Receiving::Up {
        ring,
        enabled,
        open,
        steps: Steps::Open,
    };
    loop {
        let (request, id) = inbox.next().await;
        // Taken: the command is this task's.
        let taken = cycles.sample();
        match request {
            ReceiverCommand::LevelWait(_) => {
                answer(id, service::LevelWaited::Refused(Refusal::AlreadyUp));
            }
            ReceiverCommand::LevelRestart(_) => {
                answer(id, service::LevelRestarted::Refused(Refusal::AlreadyUp));
            }
            ReceiverCommand::HandOver(_) => {
                // A command that does no work: its answer is the two marks.
                let answering = cycles.sample();
                id.answer(Outcome::Marks(Marks { taken, answering }));
            }
            ReceiverCommand::SnapshotUp(request) => answer(id, pair::page(&up, request.page)),
            ReceiverCommand::PowerWords(request) => match record.at(&held, request.which) {
                Some(words) => answer(id, pair::page(words, request.page)),
                None => answer(id, service::SnapshotPage::Refused(Refusal::NoSuchPage)),
            },
            ReceiverCommand::BringUp(_) => {
                answer(id, service::BroughtUp::Refused(Refusal::AlreadyUp));
            }
            ReceiverCommand::ReceiveCounters(_) => match (&mut receiving, turns.access.as_ref()) {
                (Receiving::Up { ring, .. }, Some((access, _))) => answer(
                    id,
                    pair::counters(
                        access,
                        Some(pair::ring_state(
                            ring.standing(),
                            ring.descriptor_controls(),
                        )),
                    ),
                ),
                (Receiving::Stopped, Some((access, _))) => {
                    answer(id, pair::counters(access, None));
                }
                (_, None) => answer(id, service::Counters::Refused(Refusal::Down)),
            },
            ReceiverCommand::Stop(_) => {
                let (
                    Receiving::Up {
                        ring,
                        enabled,
                        mut open,
                        ..
                    },
                    Some((mut access, clocks_on)),
                ) = (
                    core::mem::replace(&mut receiving, Receiving::Stopped),
                    turns.access.take(),
                )
                else {
                    answer(id, service::Stopped::Refused(Refusal::Down));
                    return Err(Down);
                };
                let began = EmbassyClock.now();
                let _stopped = stop(
                    open.radio(),
                    &mut access,
                    turns.mac_irq,
                    &clocks_on,
                    ring,
                    enabled,
                    cycles,
                );
                // The PHY is taken down after the MAC's stop.
                drop(open);
                answer(
                    id,
                    service::Stopped::Stopped {
                        micros: micros_since(began),
                    },
                );
                return Err(Down);
            }
            ReceiverCommand::WarmReset(request) => {
                let Receiving::Up { .. } = &receiving else {
                    answer(id, service::Resetting::Refused(Refusal::Down));
                    continue;
                };
                answer(id, service::Resetting::Resetting);
                // The answer leaves the console before the reset.
                wait_micros(timer, 20_000).await;
                warm_reset(request.kind);
            }
            ReceiverCommand::TakeDown(request) => {
                let (
                    Receiving::Up {
                        ring,
                        enabled,
                        mut open,
                        ..
                    },
                    Some((mut access, clocks_on)),
                ) = (
                    core::mem::replace(&mut receiving, Receiving::Stopped),
                    turns.access.take(),
                )
                else {
                    answer(id, service::TakenDown::Refused(Refusal::Down));
                    return Err(Down);
                };
                // The ring's state, with its guard's lifetime, ends here: the
                // PHY's parts are free again after the guard's end.
                drop(receiving);
                // The ring stopped, Wi-Fi made cold and coexistence left by
                // hand, so the PHY's take-down is the last of the radio.
                let (_reset, parts, place) = stop(
                    open.radio(),
                    &mut access,
                    turns.mac_irq,
                    &clocks_on,
                    ring,
                    enabled,
                    cycles,
                );
                let domain = open.radio();
                let powered = WifiClocked::from_running(access, clocks_on).release_clocks(domain);
                let Some(coexisting) = held.coex.take() else {
                    answer(
                        id,
                        service::TakenDown::Failed(service::Failure {
                            phase: TAKE_DOWN,
                            index: 0,
                        }),
                    );
                    return Err(Down);
                };
                let absent = domain.leave_coex(coexisting);
                let cold = powered.power_down(domain, &absent);
                let RxRingParts {
                    table,
                    walker,
                    arena,
                    ring: handles,
                } = parts;
                let wifi = cold.into_partition(walker);
                let taken = take_down(open, request.kind, platform, cycles).await;
                // A registration let go is made here, the guard gone.
                let taken = match taken {
                    Taken::Registration { polls } => {
                        let register =
                            crate::radio::register(timer, radio, right, memory, platform, identity);
                        let (ended, taken, dropped) =
                            let_go_after(register, polls, || cycles.sample()).await;
                        let finished = ended.is_some();
                        // Ended by itself: its guard, if any, is let go here.
                        let began = cycles.sample();
                        drop(ended);
                        Taken::Done {
                            cycles: dropped.wrapping_add(cycles.sample().wrapping_sub(began)),
                            polls: taken,
                            finished,
                        }
                    }
                    done @ Taken::Done { .. } => done,
                };
                let (taken_cycles, polls, finished) = match taken {
                    Taken::Done {
                        cycles,
                        polls,
                        finished,
                    } => (cycles, polls, finished),
                    Taken::Registration { polls } => (0, polls, false),
                };
                let words = taken_down_words(radio);
                answer(
                    id,
                    service::TakenDown::Down {
                        record: radio.last_phy_take_down().map(record_of),
                        cycles: taken_cycles,
                        polls,
                        finished,
                    },
                );
                return Ok(Lived::Rested(Rested {
                    words,
                    resting: Resting {
                        rest: crate::radio::Rest {
                            wifi,
                            coex: absent,
                            identity,
                            mac_irq,
                            power_irq,
                            seed,
                            station,
                            ap,
                        },
                        table,
                        arena,
                        handles,
                        spares,
                        place,
                        seen,
                    },
                }));
            }
            ReceiverCommand::Turn(request) => {
                let Some(sender) = sender else {
                    answer(id, service::Turned::Refused(Refusal::NoSender));
                    continue;
                };
                let (mut ring, enabled, mut open) =
                    match core::mem::replace(&mut receiving, Receiving::Stopped) {
                        Receiving::Up {
                            ring,
                            enabled,
                            open,
                            steps: Steps::Open,
                        } => (ring, enabled, open),
                        held => {
                            let refusal = match held {
                                Receiving::Up { .. } => Refusal::StepFailed,
                                Receiving::Stopped => Refusal::Down,
                            };
                            receiving = held;
                            answer(id, service::Turned::Refused(refusal));
                            continue;
                        }
                    };
                // A step that fails with the ring up keeps it, failed; one
                // that fails after the stop leaves the radio stopped.
                macro_rules! failed {
                    ($state:expr, $phase:expr, $index:expr) => {{
                        receiving = $state;
                        answer(
                            id,
                            service::Turned::Failed(service::Failure {
                                phase: $phase,
                                index: $index,
                            }),
                        );
                        continue;
                    }};
                }
                let before = {
                    let mut service = Service {
                        ring: &mut ring,
                        arena,
                        spares: &mut spares,
                        seen: &mut seen,
                        station,
                        sender,
                    };
                    window(&mut service, cycles, request.millis, None, timer).await
                };
                let before = match before {
                    Ok(before) => before,
                    Err((phase, index)) => failed!(
                        Receiving::Up {
                            ring,
                            enabled,
                            open,
                            steps: Steps::Failed,
                        },
                        phase,
                        index
                    ),
                };
                // T1 to T4.
                let Some((mut access, clocks_on)) = turns.access.take() else {
                    failed!(
                        Receiving::Up {
                            ring,
                            enabled,
                            open,
                            steps: Steps::Failed,
                        },
                        phase::RING,
                        0x40
                    )
                };
                let began = EmbassyClock.now();
                let (reset, parts, place) = stop(
                    open.radio(),
                    &mut access,
                    turns.mac_irq,
                    &clocks_on,
                    ring,
                    enabled,
                    cycles,
                );
                let stopped = micros_since(began);
                let handles = parts.ring.len() + spares.len();
                // A power turn, or RF closed and woken, with the tracking pass
                // when one is due, when the turn's kind asks for it.
                let (open, rf, mut clocked, reset) = if request.kind == service::TurnKind::PowerTurn
                {
                    match apart!(power_turn(
                        &mut held, open, access, clocks_on, timer, platform
                    )) {
                        Ok(turned) => {
                            // The stop's reset is spent by the turn's own.
                            let _stop_reset = reset;
                            record.turned(turned.down, turned.up);
                            (turned.open, turned.rf, turned.clocked, turned.reset)
                        }
                        Err((phase, index)) => failed!(Receiving::Stopped, phase, index),
                    }
                } else {
                    let rf = match request.kind {
                        // A power turn is the branch below.
                        service::TurnKind::PowerTurn => Err((POWER_TURN, 0x7f)),
                        service::TurnKind::Restart => Ok((open, service::TurnedRf::Kept)),
                        service::TurnKind::CloseAndWake => {
                            match apart!(close_and_wake(open, timer, platform)) {
                                Ok((open, close_micros, wake_micros, woken)) => {
                                    record.woken = Some(woken);
                                    apart!(track_if_due(open, timer, platform)).map(|open| {
                                        (
                                            open,
                                            service::TurnedRf::ClosedAndWoken {
                                                close_micros,
                                                wake_micros,
                                            },
                                        )
                                    })
                                }
                                Err(failure) => Err(failure),
                            }
                        }
                        service::TurnKind::CloseWakeAndTrack => {
                            match apart!(close_and_wake(open, timer, platform)) {
                                Ok((open, close_micros, wake_micros, woken)) => {
                                    record.woken = Some(woken);
                                    apart!(track_now(open, timer, platform)).map(
                                        |(open, track_micros, conversions)| {
                                            (
                                                open,
                                                service::TurnedRf::Tracked {
                                                    close_micros,
                                                    wake_micros,
                                                    track_micros,
                                                    conversions,
                                                },
                                            )
                                        },
                                    )
                                }
                                Err(failure) => Err(failure),
                            }
                        }
                    };
                    let (open, rf, clocked, reset) = match rf {
                        Ok((open, rf)) => (
                            open,
                            rf,
                            WifiClocked::from_running(access, clocks_on),
                            reset,
                        ),
                        Err((phase, index)) => {
                            turns.access = Some((access, clocks_on));
                            failed!(Receiving::Stopped, phase, index)
                        }
                    };
                    (open, rf, clocked, reset)
                };
                // T5: the next start from the cold preparation.
                let began = EmbassyClock.now();
                let mut walker = parts.walker;
                let prepared = apart!(prepare(
                    &mut clocked,
                    open,
                    &mut walker,
                    turns.sources,
                    reset,
                    turns.mac,
                    turns.channel,
                    timer,
                    platform,
                ));
                let (prepared, open) = match prepared {
                    Ok(prepared) => prepared,
                    Err((phase, index)) => {
                        turns.access = Some(clocked.into_running());
                        failed!(Receiving::Stopped, phase, index)
                    }
                };
                let (mut access, clocks_on) = clocked.into_running();
                let parts = Parts { walker, ..parts };
                let (mut ring, enabled) = begin::<_, BYTES, RING, RING_LONGEST>(
                    &mut access,
                    turns.mac_irq,
                    turns.power_irq,
                    prepared,
                    place,
                    parts,
                );
                let started = micros_since(began);
                turns.access = Some((access, clocks_on));
                let after = {
                    let mut service = Service {
                        ring: &mut ring,
                        arena,
                        spares: &mut spares,
                        seen: &mut seen,
                        station,
                        sender,
                    };
                    window(&mut service, cycles, request.millis, None, timer).await
                };
                let after = match after {
                    Ok(after) => after,
                    Err((phase, index)) => failed!(
                        Receiving::Up {
                            ring,
                            enabled,
                            open,
                            steps: Steps::Failed,
                        },
                        phase,
                        index
                    ),
                };
                receiving = Receiving::Up {
                    ring,
                    enabled,
                    open,
                    steps: Steps::Open,
                };
                answer(
                    id,
                    service::Turned::Turned {
                        before: before.to_service(),
                        after: after.to_service(),
                        handles: u8::try_from(handles).unwrap_or(u8::MAX),
                        stop_micros: stopped,
                        rf,
                        start_micros: started,
                    },
                );
            }
            other => {
                // The other steps run only while the ring is up and no step
                // failed.
                let ring = match &mut receiving {
                    Receiving::Up {
                        ring,
                        steps: Steps::Open,
                        ..
                    } => ring,
                    Receiving::Up { .. } => {
                        refuse(id, other, Refusal::StepFailed);
                        continue;
                    }
                    Receiving::Stopped => {
                        refuse(id, other, Refusal::Down);
                        continue;
                    }
                };
                match other {
                    ReceiverCommand::Expect(expect) => {
                        sender = Some(expect.sender);
                        answer(id, service::Expecting::Expecting);
                    }
                    ReceiverCommand::Window(request) => {
                        let Some(sender) = sender else {
                            answer(id, service::Windowed::Refused(Refusal::NoSender));
                            continue;
                        };
                        let mut record = ChainRecord {
                            cases: [ChainCase::default(); CASES.len()],
                            words: Words {
                                seen: [heapless::Vec::new(), heapless::Vec::new()],
                                overflow: 0,
                            },
                        };
                        let mut service = Service {
                            ring,
                            arena,
                            spares: &mut spares,
                            seen: &mut seen,
                            station,
                            sender,
                        };
                        let chains = match request.record {
                            service::Record::Chains => Some(&mut record),
                            service::Record::Counts => None,
                        };
                        match window(&mut service, cycles, request.millis, chains, timer).await {
                            Ok(counts) => answer(
                                id,
                                service::Windowed::Counted {
                                    counts: counts.to_service(),
                                    spares: u8::try_from(spares.len()).unwrap_or(u8::MAX),
                                    chains: CASES
                                        .iter()
                                        .zip(&record.cases)
                                        .map(|(case, per)| service::ChainCase {
                                            tag: case.tag(),
                                            chains: per.chains,
                                            least: per.least,
                                            most: per.most,
                                            expected: expected_descriptors(*case) as u32,
                                            mismatched: per.mismatched,
                                        })
                                        .collect(),
                                    words: record
                                        .words
                                        .seen
                                        .iter()
                                        .enumerate()
                                        .flat_map(|(position, list)| {
                                            list.iter().map(move |(word, seen)| service::WordSeen {
                                                position: position as u8,
                                                word: *word,
                                                seen: *seen,
                                            })
                                        })
                                        .take(service::WORDS)
                                        .collect(),
                                    words_overflow: record.words.overflow,
                                },
                            ),
                            Err((phase, index)) => {
                                answer(
                                    id,
                                    service::Windowed::Failed(service::Failure { phase, index }),
                                );
                                if let Receiving::Up { steps, .. } = &mut receiving {
                                    *steps = Steps::Failed;
                                }
                            }
                        }
                    }
                    ReceiverCommand::Stall(request) => {
                        wait_micros(timer, u64::from(request.millis) * 1_000).await;
                        answer(
                            id,
                            service::Stood::Standing(pair::standing_of(ring.standing())),
                        );
                    }
                    // Answered above.
                    ReceiverCommand::SnapshotUp(_)
                    | ReceiverCommand::BringUp(_)
                    | ReceiverCommand::ReceiveCounters(_)
                    | ReceiverCommand::Stop(_)
                    | ReceiverCommand::Turn(_)
                    | ReceiverCommand::HandOver(_)
                    | ReceiverCommand::PowerWords(_)
                    | ReceiverCommand::TakeDown(_)
                    | ReceiverCommand::WarmReset(_)
                    | ReceiverCommand::LevelWait(_)
                    | ReceiverCommand::LevelRestart(_) => {}
                }
            }
        }
    }
}

/// End the PHY's guard as `kind` asks, with the rest of the radio already
/// taken down: the cycles of the guard's drop, or the registration to make
/// after it.
async fn take_down(
    open: RfOpen<'_, '_>,
    kind: service::TakeDownKind,
    platform: &mut (),
    cycles: oer_chips_esp32s31_hal::system::cycles::CycleCounter,
) -> Taken {
    use oer_chips_esp32s31_radio_phy::close;
    match kind {
        service::TakeDownKind::FromOpen => {
            let began = cycles.sample();
            drop(open);
            Taken::Done {
                cycles: cycles.sample().wrapping_sub(began),
                polls: 0,
                finished: true,
            }
        }
        service::TakeDownKind::LetGoRegistration { polls } => {
            drop(open);
            Taken::Registration { polls }
        }
        service::TakeDownKind::FromClosed => {
            match apart!(close::<_, RomShortDelay, _>(open, platform)) {
                Ok(closed) => {
                    let began = cycles.sample();
                    drop(closed);
                    Taken::Done {
                        cycles: cycles.sample().wrapping_sub(began),
                        polls: 0,
                        finished: true,
                    }
                }
                // The close's failure took the PHY down inside it.
                Err(_) => Taken::Done {
                    cycles: 0,
                    polls: 0,
                    finished: false,
                },
            }
        }
    }
}

/// A future polled at most `polls` times: its output if it ended by then,
/// with the polls it took, and the cycles (`stamp`'s) its drop took. A
/// future not ended is let go here, with what it holds; an ended one's
/// output is the caller's to drop.
async fn let_go_after<F: core::future::Future>(
    future: F,
    polls: u32,
    stamp: impl Fn() -> u32,
) -> (Option<F::Output>, u32, u32) {
    let began;
    let (output, taken) = {
        let mut future = core::pin::pin!(future);
        let mut taken = 0u32;
        let ended = core::future::poll_fn(|context| {
            if taken >= polls {
                return core::task::Poll::Ready((None, taken));
            }
            taken = taken.saturating_add(1);
            match crate::radio::poll_apart(future.as_mut(), context) {
                core::task::Poll::Ready(output) => core::task::Poll::Ready((Some(output), taken)),
                core::task::Poll::Pending => core::task::Poll::Pending,
            }
        })
        .await;
        began = stamp();
        ended
        // The future is dropped here.
    };
    (output, taken, stamp().wrapping_sub(began))
}

/// Reset with the radio up, as `kind` asks: the fatal path's software reset
/// (`LP_SYS.SYS_CTRL.SYS_SW_RST`), or the armed watchdog left unfed: this
/// level's task keeps the CPU, so the feeding task below it never runs.
fn warm_reset(kind: service::WarmResetKind) -> ! {
    match kind {
        service::WarmResetKind::Software => {
            oer_chips_family_platform_runtime::fatal::reset_recording::<
                oer_chips_esp32s31_hal::system::platform::Port,
            >(|_, _| ())
        }
        service::WarmResetKind::Watchdog => loop {
            core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
        },
    }
}

/// The receiver's ring, while the bring-up's radio runs.
enum Receiving<'h, 'p> {
    /// The ring is up.
    Up {
        ring: oer_portable_memory::Occupied<'static, Ring>,
        enabled: oer_chips_esp32s31_hal::radio::ieee80211::dma::receive::WalkerEnabled,
        /// RF is open.
        open: RfOpen<'h, 'p>,
        steps: Steps,
    },
    /// A failed turn's stop took the ring down: the radio is stopped.
    Stopped,
}

/// Whether a step failed while the ring was up.
#[derive(Clone, Copy)]
enum Steps {
    Open,
    /// A step failed: only the counters, the snapshots and the stop answer
    /// until the next boot.
    Failed,
}
