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
    Cold, Failure, FirstDac, Identity, On, Phy, Placed, Radio, RadioTimer, Registered,
    SessionParts, TaskTimer, TunedIn, apart, begin, phase, phy_record_of, place, prepare,
    register_observed, rf_open, stop_after_edge, track_if_due, tune_in,
};
use crate::restore::Restore as _;
use crate::usb;
use core::mem::MaybeUninit;
use oer_hil_services_radio_pair::{self as service, ReceiverCommand, ReceiverRequest, Refusal};
use oer_portable_clock::{Clock, Timer};
use oer_portable_diagnostics::{Name, name};
use oer_portable_embassy_time::EmbassyClock;
use oer_portable_hand_over::{AffineSpscQueue, Latch};
use oer_portable_memory::Occupied;
use oer_portable_memory::arena::{Arena, Handle};
use oer_portable_receive_keeper as keeper;
use oer_portable_settle::SettleCounter as _;
use oer_portable_time::{Duration, Instant};
use oer_protocols_ieee80211_wire::channel::Ghz2_4Channel;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{PhyObserver, PhyTemperatureOutcome, Rf};
use oer_soc_espressif_esp32s31_drivers_watchdog::{
    ArmedRtcWatchdog, RTC_WATCHDOG_FEED_PERIOD, feed_every,
};
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::{
    PoweredTemperature, SAR_I2C_RESET_SETTLE, SwitchedOffTemperature, TemperatureDevice,
};
use oer_soc_espressif_esp32s31_hal::{
    layouts::DmaWindow,
    peripherals::usb_serial_jtag::ConsoleInterrupt,
    peripherals::{
        efuse::{FactoryIdentity, Interface},
        software_interrupt::FromCpu0Irq,
        system_timer::SystimerAlarm1,
        timg0_alarm::Timg0AlarmInterrupt,
    },
    radio::ieee80211::{
        client::{MacAtRest, ResetMac, UnresetMac, WifiOff},
        dma::{
            receive::{RxDescriptors, RxRing, RxRingParts, RxTable, WalkerEnabled},
            space::ChipDma,
        },
        registers::{MacInterruptSeen, MacInterruptSeenSet, WifiRxDmaRegisters},
        tx_queue::TxQueues,
    },
    system::owner::{MacInterruptEnable, MacInterruptEventRegisters, MacPowerInterruptRegisters},
    system::root::Root,
};
use oer_soc_espressif_esp32s31_platform_board as board;
use oer_soc_espressif_esp32s31_platform_runtime::Esp32s31;
use oer_soc_espressif_family_platform_executor::{Executor, LevelLine, LevelNotify};

/// The ring: sixteen descriptors; the arena's other sixteen buffers
/// are the spares a lent unit is exchanged for. Each buffer is 256 octets
/// with the 64-octet header below its floor: case C's 700- and 1 500-octet
/// frames are chains of three and of seven descriptors.
#[cfg(not(any(feature = "small-ring", feature = "buffers-1664")))]
pub(crate) const RING: usize = 16;
/// Six descriptors with `small-ring`: 960 bytes above the floors, so the
/// sender's broadcast of 1 350 octets is one chain over the whole ring.
#[cfg(feature = "small-ring")]
pub(crate) const RING: usize = 6;
/// The decided geometry with `buffers-1664`: thirty-two descriptors of
/// 1 664 octets, one ordinary MPDU a buffer (1 600 octets above the floor),
/// and twenty-four spares, the probe's number for these runs.
#[cfg(feature = "buffers-1664")]
pub(crate) const RING: usize = 32;
/// The arena's geometry, from the arena itself.
const SIZE: usize = <RingRx as oer_portable_memory::arena::Brand>::SIZE;
const FLOOR: usize = <RingRx as oer_portable_memory::arena::Brand>::FLOOR;
const BUFFERS: usize = <RingRx as oer_portable_memory::arena::Brand>::COUNT;
pub(crate) const SPARES: usize = BUFFERS - RING;
pub(crate) const BYTES: usize = BUFFERS * SIZE;
/// A long place: the longest frame joined, its FCS and padding included.
pub(crate) const COPY: usize = 1_600;
/// The longest unit the ring is sized for: the long place on the ring of
/// sixteen; on the ring of six, the walker's list of five but its tail above
/// the floors.
#[cfg(not(feature = "small-ring"))]
const RING_LONGEST: usize = COPY;
#[cfg(feature = "small-ring")]
const RING_LONGEST: usize = (RING - 2) * (SIZE - FLOOR);

#[cfg(not(feature = "buffers-1664"))]
oer_portable_memory::arena! {
    /// The ring's buffers and the spares.
    pub(crate) RingRx: window DmaWindow, count 32, size 256, floor 64,
        placed by oer_soc_espressif_esp32s31_hal::dma_static
        as oer_soc_espressif_esp32s31_hal::system::memory::dma_static::DmaStatic
        in block "rx_ring_probe";
}
#[cfg(feature = "buffers-1664")]
oer_portable_memory::arena! {
    /// The ring's buffers and the spares, of the decided geometry.
    pub(crate) RingRx: window DmaWindow, count 56, size 1664, floor 64,
        placed by oer_soc_espressif_esp32s31_hal::dma_static
        as oer_soc_espressif_esp32s31_hal::system::memory::dma_static::DmaStatic
        in block "rx_ring_probe";
}
oer_soc_espressif_esp32s31_hal::dma_static! {
    static RX_TABLE: RxDescriptors<RING> = zeroed in block "rx_ring_probe_table";
}
pub(crate) type Ring = RxRing<RingRx, BYTES, RING, WifiRxDmaRegisters>;
type Parts = RxRingParts<RingRx, BYTES, RING, WifiRxDmaRegisters>;
static RING_PLACE: static_cell::StaticCell<MaybeUninit<Ring>> = static_cell::StaticCell::new();

oer_soc_espressif_family_platform_interrupt_table::interrupt_table! {
    lines: oer_soc_espressif_family_platform_runtime::interrupts::LINES,
    handler_attributes: [];
    contexts { app: 1; radio_task: 2; keeper: 3; radio_irq: 4; }
    wake: WakeToken = FromCpu0Irq => oer_soc_espressif_family_platform_executor::wake_handler::<Esp32s31, 0, FromCpu0Irq>, line 40, context app, hart 0, Hardware;
    radio: RadioTask = oer_soc_espressif_family_platform_interrupt_table::TaskPart => RadioLevel, line 17, context radio_task, hart 0, Task;
    radio_alarm: RadioAlarm = RadioAlarmPart => radio_alarm, with here, line 18, context radio_irq, hart 0, Hardware;
    wifi: WifiIrq = WifiPart => wifi_interrupt, with here, line 19, context radio_irq, hart 0, Hardware;
    keeper: KeeperTask = oer_soc_espressif_family_platform_interrupt_table::TaskPart => crate::receive::KeeperLevel, line 20, context keeper, hart 0, Task;
    console_usb: ConsoleUsb = ConsoleInterrupt => crate::usb::interrupt, line 41, context app, hart 0, Hardware;
    app_alarm: AppAlarm = SystimerAlarm1 => oer_soc_espressif_family_platform_executor::alarm_interrupt::<AppTasks, 1, SystimerAlarm1>, line 42, context app, hart 0, Hardware;
}

/// The radio level's pend: by TIMG0 T0's handler above it, or by the
/// owner's task below it.
pub type RadioPend = oer_soc_espressif_family_platform_interrupt_table::Pend<
    RadioTask,
    RadioAlarm,
    WakeToken,
    oer_soc_espressif_esp32s31_hal::system::platform::LinePend<'static, 0, 17>,
    0,
>;
/// TIMG0 T0's interrupt part with the radio level's pend its handler raises.
pub type RadioAlarmPart =
    oer_soc_espressif_family_platform_interrupt_table::WithPend<Timg0AlarmInterrupt, RadioPend>;
/// The radio level's notify: a pend of its line, by the owner's task.
pub type RadioNotify = LevelNotify<
    Esp32s31,
    RadioTask,
    RadioAlarm,
    WakeToken,
    oer_soc_espressif_esp32s31_hal::system::platform::LinePend<'static, 0, 17>,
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
    oer_soc_espressif_esp32s31_platform_runtime::level_alarm::Timg0LevelAlarm<RadioAlarm>;

oer_soc_espressif_family_platform_executor::level_task! {
    RadioLevel: RadioTask, Esp32s31 {
        start: RadioStart, future: SessionRun, output: RadioStart,
    } = session_future;
}

/// The radio level's line, held in the owner's place.
type RadioLine =
    LevelLine<RadioLevel, oer_soc_espressif_esp32s31_hal::system::platform::TaskControl<0>>;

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
    here: oer_soc_espressif_family_platform_interrupt_table::Here<'_, RadioAlarm>,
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
/// The MAC bank's events with what their handler raises: the receive
/// port's `MacRaise` over the keeper's pend.
pub type WifiPart = oer_soc_espressif_family_platform_interrupt_table::WithPend<
    MacInterruptEventRegisters,
    oer_soc_espressif_esp32s31_drivers_radio_ieee80211_port::MacRaise<
        KeeperTask,
        WifiIrq,
        RadioTask,
        oer_soc_espressif_esp32s31_hal::system::platform::LinePend<'static, 0, 20>,
    >,
>;
/// What the MAC handler raised, as the window takes it.
pub type MacSeen = oer_soc_espressif_esp32s31_drivers_radio_ieee80211_port::MacSeen;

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
/// The handler's entries whose STATUS sample held `RxSuccess`, and those
/// whose sample held `Auxiliary` without it.
static WITH_RECEIVE: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static AUXILIARY_ALONE: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// The MAC bank's events as the port's handler reads them, each STATUS
/// sample's receive causes counted: the probe's record of what each entry
/// saw, beside the latch's union of a round. An entry whose sample holds
/// `RxSuccess` stamps its first statement's cycles as a unit's cause.
struct Causes<'a> {
    events: &'a mut MacInterruptEventRegisters,
    entered: u32,
}

impl oer_soc_espressif_esp32s31_drivers_radio_ieee80211_port::MacEvents for Causes<'_> {
    type Raw =
        <MacInterruptEventRegisters as oer_soc_espressif_esp32s31_drivers_radio_ieee80211_port::MacEvents>::Raw;
    type Status =
        <MacInterruptEventRegisters as oer_soc_espressif_esp32s31_drivers_radio_ieee80211_port::MacEvents>::Status;

    fn raw(&self) -> Self::Raw {
        oer_soc_espressif_esp32s31_drivers_radio_ieee80211_port::MacEvents::raw(&*self.events)
    }

    fn status(&self) -> Self::Status {
        use core::sync::atomic::Ordering::Relaxed;
        let status = oer_soc_espressif_esp32s31_drivers_radio_ieee80211_port::MacEvents::status(
            &*self.events,
        );
        let seen = <MacInterruptEventRegisters as oer_soc_espressif_esp32s31_drivers_radio_ieee80211_port::MacEvents>::seen(&status);
        // ORDERING: Relaxed: the probe's diagnostic counts, written by this
        // handler and taken by the radio task on its hart; nothing is
        // published with them.
        let counted = if seen.contains(MacInterruptSeen::RxSuccess) {
            crate::receive::stamps::cause(self.entered);
            Some(&WITH_RECEIVE)
        } else if seen.contains(MacInterruptSeen::Auxiliary) {
            crate::receive::stamps::auxiliary(self.entered);
            Some(&AUXILIARY_ALONE)
        } else {
            // Neither receive cause: the entry's count alone.
            None
        };
        if let Some(counted) = counted {
            counted.fetch_add(1, Relaxed);
        }
        status
    }

    fn fatal_word(raw: &Self::Raw) -> Option<u32> {
        <MacInterruptEventRegisters as oer_soc_espressif_esp32s31_drivers_radio_ieee80211_port::MacEvents>::fatal_word(raw)
    }

    fn seen(status: &Self::Status) -> MacInterruptSeenSet {
        <MacInterruptEventRegisters as oer_soc_espressif_esp32s31_drivers_radio_ieee80211_port::MacEvents>::seen(
            status,
        )
    }

    fn acknowledge_raw(&mut self, raw: Self::Raw) {
        oer_soc_espressif_esp32s31_drivers_radio_ieee80211_port::MacEvents::acknowledge_raw(
            self.events,
            raw,
        );
    }

    fn acknowledge_status(&mut self, status: Self::Status) {
        oer_soc_espressif_esp32s31_drivers_radio_ieee80211_port::MacEvents::acknowledge_status(
            self.events,
            status,
        );
    }
}

/// The MAC bank's handler: the receive port's (`wifi_interrupt`), which
/// pends the keeper from this handler's witness; around it the probe's own
/// record of the handler's entries and its longest run.
pub fn wifi_interrupt(
    part: &mut WifiPart,
    here: oer_soc_espressif_family_platform_interrupt_table::Here<'_, WifiIrq>,
) {
    use core::sync::atomic::Ordering::Relaxed;
    let entered = oer_portable_riscv::cycle32();
    oer_soc_espressif_esp32s31_drivers_radio_ieee80211_port::wifi_interrupt(
        &mut Causes {
            events: &mut part.part,
            entered,
        },
        &mut part.pend,
        here,
    );
    MAC_ENTRIES.fetch_add(1, Relaxed);
    let left = oer_portable_riscv::cycle32();
    MAC_LONGEST.fetch_max(left.wrapping_sub(entered), Relaxed);
    crate::receive::stamps::exit(left);
}

oer_soc_espressif_family_platform_executor::tasks! {
    AppTasks: Executor<Esp32s31, 0> {
        watchdog(watchdog: ArmedRtcWatchdog) = feed_watchdog;
        host(host: Host) = host_task;
    }
}
oer_soc_espressif_family_platform_executor::time_driver!(Esp32s31);
oer_soc_espressif_family_platform_runtime::entry!(
    main,
    oer_soc_espressif_esp32s31_hal::system::platform::Port,
    hook = crate::diagnostic::panic,
    exception = crate::diagnostic::exception
);
fn main(
    mut handoff: oer_soc_espressif_family_platform_runtime::Handoff<
        oer_soc_espressif_esp32s31_hal::system::platform::Port,
    >,
) -> ! {
    let Some(root) = Root::take() else {
        fail(name!("root"; 32));
    };
    // The boot hart's proof, from the identity its hand-off minted.
    let on_hart = handoff.pre_admission().hart().on_hart();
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
    ) = match oer_soc_espressif_family_platform_runtime::adoption::run::<
        oer_soc_espressif_esp32s31_platform_runtime::Esp32s31,
        _,
        _,
        _,
    >(
        handoff,
        root.into_runtime(),
        InterruptTable,
        board::BootstrapPsram,
        |hardware| {
            let reset_causes = oer_soc_espressif_esp32s31_platform_runtime::reset_causes::read(
                hardware.reset_cause,
            );
            crate::diagnostic::report_previous();
            (
                reset_causes.of(oer_soc_espressif_esp32s31_hal::system::platform::BOOT_HART),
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
    let station = factory.address(Interface::Station);
    let ap = factory.address(Interface::AccessPoint);
    let timer = runtime_system_timer;
    // The application's executor is the time driver's writer: the radio's
    // level task has a timer of its own (TIMG0 T0).
    let timer_ready = oer_soc_espressif_family_platform_executor::init::<Esp32s31, 0, _, _, _, _>(
        oer_soc_espressif_family_platform_executor::systimer::SystemTimer {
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
    let oer_soc_espressif_esp32s31_hal::system::owner::WifiInterruptBanks {
        mac_enable: mut mac_masked,
        mac_events,
        power: mut power_irq,
    } = runtime_wifi_interrupts;
    mac_masked.mask_all_mac_interrupts();
    power_irq.mask_all_power_interrupts();
    let (Some(latch), Some(kept)) = (MAC_SEEN.try_take(), MAC_FATAL.try_take()) else {
        fail(name!("mac-seen"; 32));
    };
    let pend_lines = runtime_pend_lines;
    // The receive keeper's level task (P3): its line bound disabled; its
    // pend by the MAC handler above it and by the radio task below it.
    let (keeper_line, keeper_resting, keeper_bound) =
        oer_soc_espressif_family_platform_executor::level::bind::<
            crate::receive::KeeperLevel,
            _,
            0,
            _,
        >(adopted.router(), interrupts.keeper);
    let (mac_raise, mac_seen) =
        oer_soc_espressif_esp32s31_drivers_radio_ieee80211_port::mac_hand_over(
            latch,
            kept,
            crate::receive::KeeperPend::of_task(&keeper_bound, pend_lines.line::<20>()),
        );
    let Ok(wifi_bound) = adopted.router().bind(
        interrupts.wifi,
        WifiPart {
            part: mac_events,
            pend: mac_raise,
        },
    ) else {
        fail(name!("wifi-irq"; 32));
    };
    let mac_irq = mac_masked.with_events(&wifi_bound);
    let software = runtime_software_interrupts;
    // The radio level's task: its line bound disabled, TIMG0 T0's
    // interrupt bound to its handler above it.
    let (mut radio_line, resting, radio_bound) =
        oer_soc_espressif_family_platform_executor::level::bind::<RadioLevel, _, 0, _>(
            adopted.router(),
            interrupts.radio,
        );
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
    let mut rng = oer_soc_espressif_esp32s31_hal::peripherals::entropy::Entropy::new(
        runtime_entropy,
        runtime_cycles,
    );
    let (seed, boot) = match (rng.random(), rng.random(), rng.random()) {
        (Ok(seed), Ok(high), Ok(low)) => (seed, (u64::from(high) << 32) | u64::from(low)),
        _ => fail(name!("entropy"; 32)),
    };
    let parts = SessionParts {
        radio: runtime_radio,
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
            let agc_disable = pair::agc_disable(&parts.radio, &observed.1);
            pair::cold(
                reset_cause.code().get(),
                observed,
                parts.radio.observe_sensor_power_word(),
                agc_disable,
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
    // The ring's parts, claimed once: they ride in the start and come back
    // with the task's end.
    let keeper = (
        keeper_line,
        keeper_resting,
        // The pend of the radio task the keeper raises: a datum its start
        // carries; its future makes the raise of it.
        oer_soc_espressif_family_platform_interrupt_table::Pend::of_task(
            &radio_bound,
            pend_lines.line::<17>(),
        ),
    );
    let ring = match RingParts::claim(mac_seen, keeper) {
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
            reset: reset_cause.code().get(),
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
    oer_soc_espressif_family_platform_runtime::fatal::boot_failure::<
        oer_soc_espressif_esp32s31_hal::system::platform::Port,
    >(reason.as_str(), || {
        let _ = oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::fatal_note(
            &oer_portable_diagnostics::Note::runtime_fail(reason),
        );
    })
}

async fn feed_watchdog(watchdog: ArmedRtcWatchdog) {
    match feed_every(watchdog, &EmbassyClock, RTC_WATCHDOG_FEED_PERIOD).await {}
}

// ---------------------------------------------------------------- counts

/// One window's counts.
#[derive(Clone, Default)]
struct Counts {
    sender: u32,
    singles: u32,
    chains: u32,
    mismatched: u32,
    lengths: u32,
    foreign: u32,
    group: u32,
    indications: u32,
    patterns: u32,
    pattern_written: u32,
    interrupts: service::Interrupts,
    keeper: service::KeeperTimes,
    rates: service::Rates,
    signal: service::Signal,
    stream: service::StreamUnits,
    /// The first foreign units, named.
    named: heapless::Vec<service::ForeignUnit, { service::FOREIGN }>,
}

/// The marks of a window's Probe Requests, in the ring's order.
#[derive(Default)]
struct AirMarks {
    /// Every one of the window's, those past the list too.
    seen: u16,
    kept: heapless::Vec<u16, { service::WINDOW_MARKS }>,
}

impl AirMarks {
    fn clear(&mut self) {
        self.seen = 0;
        self.kept.clear();
    }

    fn take(&mut self, mark: u16) {
        self.seen = self.seen.saturating_add(1);
        // The marks past the list are counted alone.
        let _kept = self.kept.push(mark);
    }

    /// Page `page` of the marks kept: one past the last is empty.
    fn page(&self, page: u8) -> service::Marked {
        service::Marked::Page {
            seen: self.seen,
            marks: self
                .kept
                .iter()
                .skip(usize::from(page).saturating_mul(service::PAGE_MARKS))
                .take(service::PAGE_MARKS)
                .copied()
                .collect(),
        }
    }
}

impl Counts {
    /// The counts in the service's words.
    fn to_service(&self) -> service::Counts {
        service::Counts {
            sender: self.sender,
            singles: self.singles,
            chains: self.chains,
            mismatched: self.mismatched,
            lengths: self.lengths,
            foreign: self.foreign,
            group: self.group,
            indications: self.indications,
            patterns: self.patterns,
            pattern_written: self.pattern_written,
            interrupts: self.interrupts,
            keeper: self.keeper,
            rates: self.rates,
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
        let taken = seen.take();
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
            self.fatal_word = seen.fatal_word();
        }
    }

    /// The handler's entries and its longest run since the last take.
    fn take_record(&mut self) {
        use core::sync::atomic::Ordering::Relaxed;
        self.entries = MAC_ENTRIES.swap(0, Relaxed);
        self.longest_cycles = MAC_LONGEST.swap(0, Relaxed);
        self.with_receive = WITH_RECEIVE.swap(0, Relaxed);
        self.auxiliary_alone = AUXILIARY_ALONE.swap(0, Relaxed);
        self.auxiliary_to_receive = crate::receive::stamps::take_spans();
    }
}

/// R2's chains, by case: those joined, and those whose bytes or length
/// were not the case's.
#[derive(Clone, Copy, Default)]
struct ChainCase {
    chains: u32,
    mismatched: u32,
}

/// What a window records of the chains: the cases'.
struct ChainRecord {
    cases: [ChainCase; CASES.len()],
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
    /// A frame of the sender's `stream`.
    Stream { retried: Retried, content: Content },
    /// The sender's broadcast Probe Request ([`service::To::ProbeRequest`]):
    /// a frame nobody acknowledges, with its mark, when it is long enough to
    /// hold one ([`service::MARK_AT`]).
    Group { mark: Option<u16> },
}

/// Whether a frame went again: its Retry bit.
enum Retried {
    Yes,
    No,
}

/// What a `stream` frame carried.
enum Content {
    /// Open: every octet of its MSDU its offset's.
    Pattern,
    /// Open, with another octet.
    Other,
    /// Protected: the receiver holds no key.
    Protected,
}

/// Frame Control's second octet (IEEE 802.11-2020 9.2.4.1): To DS, Retry
/// and Protected Frame.
const TO_DS: u8 = 0x01;
const RETRY: u8 = 0x08;
const PROTECTED: u8 = 0x40;
/// Frame Control's first octet of a Probe Request (IEEE 802.11-2020
/// 9.2.4.1.3: type Management, subtype 0100).
const PROBE_REQUEST: u8 = 0x40;
/// The broadcast address (IEEE 802.11-2020 9.2.4.3.2).
const BROADCAST: [u8; 6] = [0xff; 6];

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
    if kind == PROBE_REQUEST && to == BROADCAST && from == sender {
        let mark = frame
            .get(..written.min(frame.len()))
            .and_then(|frame| frame.get(service::MARK_AT..service::MARK_AT + 2))
            .and_then(|octets| <[u8; 2]>::try_from(octets).ok())
            .map(u16::from_le_bytes);
        return Seen::Group { mark };
    }
    if to == station && from == sender && kind == 0x88 && flags & !(RETRY | PROTECTED) == TO_DS {
        return stream(frame, written, flags);
    }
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
    // soc/espressif/esp32s31/registers/evidence/hw-rx-radio.toml.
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

/// A `stream` frame of the sender's, a QoS Data frame to the DS: its MSDU
/// lies after the QoS header of 26 octets and LLC/SNAP's 8, each octet its
/// offset's low byte, checked as [`pattern`] checks a `single`'s.
fn stream(frame: &[u8], written: usize, flags: u8) -> Seen {
    const MSDU: usize = 26 + 8;
    let retried = if flags & RETRY == 0 {
        Retried::No
    } else {
        Retried::Yes
    };
    let content = if flags & PROTECTED != 0 {
        Content::Protected
    } else if (MSDU..written.saturating_sub(3))
        .zip((0..=u8::MAX).cycle())
        .all(|(at, octet)| frame.get(at) == Some(&octet))
    {
        Content::Pattern
    } else {
        Content::Other
    };
    Seen::Stream { retried, content }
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

/// The recipient's Block Ack agreement with `sender` in the MAC's entry
/// zero, opened or closed as `request` asks: the entry after the opening,
/// or before the removal.
fn agreement(
    access: &mut oer_soc_espressif_esp32s31_hal::system::owner::RadioAccess,
    sender: [u8; 6],
    request: service::Agreement,
) -> service::Agreed {
    use oer_soc_espressif_esp32s31_hal::types::{
        MacInterface, MacRxBlockAckEntryIndex, MacRxBlockAckStartingSequence, MacRxBlockAckTid,
        MacRxBlockAckWindow,
    };
    const ENTRY: MacRxBlockAckEntryIndex =
        MacRxBlockAckEntryIndex::from_bits(oer_portable_bounded::bits::U32::ZERO);
    let mut hal = access.wifi_mac_hal();
    if let service::Agreement::Open { tid, start, window } = request {
        let (Some(tid), Some(start), Some(window)) = (
            MacRxBlockAckTid::new(tid.into()),
            MacRxBlockAckStartingSequence::new(start.into()),
            MacRxBlockAckWindow::new(window.into()),
        ) else {
            return service::Agreed::Refused(Refusal::NoSuchWindow);
        };
        hal.program_rx_block_ack_entry(ENTRY, MacInterface::Station, sender, tid, start, window);
    }
    let entry = hal
        .rx_block_ack_entry_snapshot(ENTRY)
        .map(|entry| service::AgreementEntry {
            live: if entry.enabled {
                service::EntryIs::Live
            } else {
                service::EntryIs::Empty
            },
            tid: entry.tid,
            window: entry.window,
            current: entry.current_sequence,
            loaded: entry.loaded_start_sequence,
            bitmap: entry.bitmap_status,
        });
    if matches!(request, service::Agreement::Close) {
        hal.delete_rx_block_ack_entry(ENTRY);
    }
    match entry {
        Some(entry) => service::Agreed::Entry(entry),
        None => service::Agreed::Refused(Refusal::NoSuchWindow),
    }
}

/// What a window serves with: the port's ends, the arena its buffers lie
/// in, the MAC handler's latch, the two addresses and the hart's proof.
struct Service<'a> {
    receive: &'a mut crate::receive::Receive,
    arena: Arena<RingRx, BYTES>,
    seen: &'a mut MacSeen,
    station: [u8; 6],
    sender: [u8; 6],
    /// The radio task's own level: its hart and its wait.
    own: &'a oer_soc_espressif_family_platform_executor::OwnLevel,
}

/// Take the keeper's units for `millis`: every single rebound and every
/// chain joined is checked as it comes down, its buffer or place sent back
/// up and the keeper pended; each round also takes the keeper's indication
/// and the MAC handler's latch.
async fn window(
    service: &mut Service<'_>,
    millis: u32,
    mut chains: Option<&mut ChainRecord>,
    mut marks: Option<&mut AirMarks>,
    timer: &RadioTimer<'_>,
) -> Result<Counts, Failure> {
    let end = timer
        .now()
        .checked_add(Duration::from_millis(millis))
        .ok_or((phase::RECEIVE, 0))?;
    let mut counts = Counts::default();
    let Service {
        receive,
        arena,
        seen,
        station,
        sender,
        own,
    } = service;
    let hart = own.hart();
    let (arena, station, sender) = (*arena, *station, *sender);
    loop {
        counts.indications =
            counts
                .indications
                .saturating_add(u32::from(receive.ends.indication.take().contains(
                    oer_soc_espressif_esp32s31_drivers_radio_ieee80211_port::Indicated::Anomaly,
                )));
        let mut back = false;
        while let Ok(down) = receive.ends.down.try_receive() {
            back = true;
            match down {
                keeper::Down::Rebound { buffer, len } => {
                    counts.singles = counts.singles.saturating_add(1);
                    let frame = arena.bytes(&buffer);
                    let seen = check(frame, len, station, sender);
                    match seen {
                        Seen::Foreign => name(&mut counts, frame, len, service::UnitKind::Single),
                        Seen::Group { mark } => {
                            if let (Some(marks), Some(mark)) = (marks.as_deref_mut(), mark) {
                                marks.take(mark);
                            }
                        }
                        Seen::Sender { .. } | Seen::Pattern { .. } => {
                            rate(&mut counts, &arena.floor(&buffer).copy::<FLOOR>());
                        }
                        Seen::Stream { .. } => {
                            let header = arena.floor(&buffer).copy::<FLOOR>();
                            rate(&mut counts, &header);
                            came(&mut counts.stream, &header);
                        }
                    }
                    tally(seen, &mut counts);
                    if receive.ends.spares.try_send(buffer).is_err() {
                        // A slot for every spare: not a case.
                        return Err((phase::RECEIVE, 1));
                    }
                }
                keeper::Down::Joined { place, len } => {
                    counts.chains = counts.chains.saturating_add(1);
                    let frame = place.get(..len).unwrap_or(&[]);
                    let seen = check(frame, len, station, sender);
                    if let Seen::Foreign = seen {
                        name(&mut counts, frame, len, service::UnitKind::Joined);
                    }
                    if let Some(record) = chains.as_deref_mut() {
                        record.chain(&seen);
                    }
                    tally(seen, &mut counts);
                    if receive.ends.places.try_send(place).is_err() {
                        // A slot for every place: not a case.
                        return Err((phase::RECEIVE, 2));
                    }
                }
            }
        }
        if back {
            receive.pend(hart);
        }
        counts.interrupts.take_round(seen);
        if timer.now() >= end {
            break;
        }
        // The keeper's raise for units it sent down makes the next entry.
        entry_or(timer, end).await;
    }
    counts.interrupts.take_record();
    counts.keeper = crate::receive::stamps::take();
    Ok(counts)
}

/// A foreign unit of `len` written octets named, while the window keeps
/// fewer than [`service::FOREIGN`]: its Address 2 (IEEE 802.11-2020 9.3.1,
/// octets 10 to 15) when its header holds one.
fn name(counts: &mut Counts, frame: &[u8], len: usize, kind: service::UnitKind) {
    let transmitter = frame
        .get(10..16)
        .and_then(|bytes| <[u8; 6]>::try_from(bytes).ok());
    // The window names its first few; the rest are counted alone.
    let _named = counts.named.push(service::ForeignUnit {
        transmitter,
        length: u32::try_from(len).unwrap_or(u32::MAX),
        kind,
    });
}

/// The rate and the RSSI a sender's unit's receive header reports,
/// counted: the RX-control prefix's L-SIG RATE code
/// (`WIFI_RX_CONTROL_PREFIX.RATE`) and its RSSI in dBm, a signed byte
/// (`WIFI_RX_CONTROL_PREFIX.RSSI`).
fn rate(counts: &mut Counts, header: &[u8; FLOOR]) {
    use oer_soc_espressif_esp32s31_hal::layouts::{WifiRxControlPrefix, WifiRxControlPrefixRate};
    let Some(prefix) = header.first_chunk::<{ WifiRxControlPrefix::SIZE }>() else {
        return;
    };
    let prefix = WifiRxControlPrefix::new(prefix);
    counts
        .signal
        .count(i8::from_le_bytes([prefix.rssi().value()]));
    let code = prefix.rate().rate();
    let at = match code {
        WifiRxControlPrefixRate::RATE_OFDM_6M => &mut counts.rates.ofdm_6m,
        WifiRxControlPrefixRate::RATE_OFDM_54M => &mut counts.rates.ofdm_54m,
        _ => &mut counts.rates.other,
    };
    *at = at.saturating_add(1);
}

/// How a `stream` frame came, by its receive header: kept of the first, and
/// of a later one counted where its format or its HE-SIG-A1 is another. An
/// HT PPDU's HT-SIG holds its length, which is each PPDU's own.
fn came(units: &mut service::StreamUnits, header: &[u8; FLOOR]) {
    use oer_soc_espressif_esp32s31_hal::layouts::{
        WifiRxControlPrefix, WifiRxControlPrefixBbFormat,
    };
    let Some(prefix) = header.first_chunk::<{ WifiRxControlPrefix::SIZE }>() else {
        return;
    };
    let prefix = WifiRxControlPrefix::new(prefix);
    let air = service::UnitAir {
        format: match prefix.bb_format().bb_format() {
            WifiRxControlPrefixBbFormat::BB_FORMAT_DSSS_CCK => service::UnitFormat::DsssCck,
            WifiRxControlPrefixBbFormat::BB_FORMAT_OFDM => service::UnitFormat::Ofdm,
            WifiRxControlPrefixBbFormat::BB_FORMAT_HT => service::UnitFormat::Ht,
            WifiRxControlPrefixBbFormat::BB_FORMAT_HE_SU => service::UnitFormat::HeSu,
            other => service::UnitFormat::Other(other),
        },
        sig_a1: prefix.he_siga1().value(),
        sig_a2: prefix.he_siga2().value(),
    };
    let Some(first) = units.air else {
        units.air = Some(air);
        return;
    };
    let same = first.format == air.format
        && (first.format != service::UnitFormat::HeSu || first.sig_a1 == air.sig_a1);
    units.otherwise = units.otherwise.saturating_add(u32::from(!same));
}

/// The radio task's next entry, or `end` on its timer, whichever is first:
/// the wait asked of the timer once, and the task's next poll ends it.
async fn entry_or(timer: &RadioTimer<'_>, end: Instant) {
    let mut due = core::pin::pin!(timer.wait_until(end));
    let mut asked = false;
    core::future::poll_fn(|cx| {
        if due.as_mut().poll(cx).is_ready() || asked {
            return core::task::Poll::Ready(());
        }
        asked = true;
        core::task::Poll::Pending
    })
    .await;
}

/// A frame's check, counted.
fn tally(seen: Seen, counts: &mut Counts) {
    match seen {
        Seen::Foreign => counts.foreign = counts.foreign.saturating_add(1),
        Seen::Group { .. } => counts.group = counts.group.saturating_add(1),
        Seen::Pattern { written } => {
            counts.patterns = counts.patterns.saturating_add(1);
            counts.pattern_written = u32::try_from(written).unwrap_or(u32::MAX);
        }
        Seen::Stream { retried, content } => {
            let units = &mut counts.stream;
            let add = |count: &mut u32| *count = count.saturating_add(1);
            match content {
                Content::Pattern => add(&mut units.frames),
                Content::Other => add(&mut units.mismatched),
                Content::Protected => add(&mut units.protected),
            }
            if let Retried::Yes = retried {
                add(&mut units.retried);
            }
        }
        Seen::Sender { bytes, length, .. } => {
            counts.sender = counts.sender.saturating_add(1);
            counts.mismatched = counts.mismatched.saturating_add(u32::from(!bytes));
            counts.lengths = counts.lengths.saturating_add(u32::from(!length));
        }
    }
}

impl ChainRecord {
    /// A joined chain, checked as `seen`.
    fn chain(&mut self, seen: &Seen) {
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
        per.mismatched = per.mismatched.saturating_add(u32::from(!bytes || !length));
    }
}

/// `request`'s waits on the radio level's timer, each read on the system
/// timer's clock and the hart's cycle counter, with the alarm handler's
/// entries over it and its last entry's cycle stamp.
async fn level_wait(
    timer: &RadioTimer<'_>,
    cycles: oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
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
fn idle_now() -> Option<oer_soc_espressif_family_platform_executor::IdleReading> {
    oer_soc_espressif_family_platform_executor::IDLE
        .first()
        .map(oer_soc_espressif_family_platform_executor::IdleAccount::read)
}

/// A build without the idle account (`cpu-load`) reads none.
#[cfg(not(oer_cpu_load))]
fn idle_now() -> Option<oer_soc_espressif_family_platform_executor::IdleReading> {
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
const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image { keys: KEYS };

/// The console's state: only the console's task touches it.
static WRITER: static_cell::ConstStaticCell<oer_hil_agent::Writer> =
    static_cell::ConstStaticCell::new(oer_hil_agent::Writer::new());

/// What the radio level's task gives for a command: one variant an
/// endpoint's answer, a refusal included. Its copy into the hand-over's
/// place and out of it is a payload's copy.
pub(crate) enum Answer {
    SnapshotPage(service::SnapshotPage),
    BroughtUp(service::BroughtUp),
    Waits(service::Waits),
    Searches(service::Searches),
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
    RestoreTable(service::RestoreTable),
    LastPassed(service::LastPassed),
    Moved(service::Moved),
    ResetWords(service::ResetWordsRead),
    Agreed(service::Agreed),
    Marked(service::Marked),
}

impl From<service::Agreed> for Answer {
    fn from(answer: service::Agreed) -> Self {
        Self::Agreed(answer)
    }
}

impl From<service::Marked> for Answer {
    fn from(answer: service::Marked) -> Self {
        Self::Marked(answer)
    }
}

impl From<service::Moved> for Answer {
    fn from(answer: service::Moved) -> Self {
        Self::Moved(answer)
    }
}

impl From<service::ResetWordsRead> for Answer {
    fn from(answer: service::ResetWordsRead) -> Self {
        Self::ResetWords(answer)
    }
}

impl From<service::LastPassed> for Answer {
    fn from(answer: service::LastPassed) -> Self {
        Self::LastPassed(answer)
    }
}

impl From<service::RestoreTable> for Answer {
    fn from(answer: service::RestoreTable) -> Self {
        Self::RestoreTable(answer)
    }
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

impl From<service::Searches> for Answer {
    fn from(answer: service::Searches) -> Self {
        Self::Searches(answer)
    }
}

impl From<service::Waits> for Answer {
    fn from(answer: service::Waits) -> Self {
        Self::Waits(answer)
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
            Self::Waits(answer) => frame.write(answer),
            Self::Searches(answer) => frame.write(answer),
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
            Self::RestoreTable(answer) => frame.write(answer),
            Self::LastPassed(answer) => frame.write(answer),
            Self::Moved(answer) => frame.write(answer),
            Self::ResetWords(answer) => frame.write(answer),
            Self::Agreed(answer) => frame.write(answer),
            Self::Marked(answer) => frame.write(answer),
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
    cycles: oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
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
fn session_future(
    start: RadioStart,
    own: oer_soc_espressif_family_platform_executor::OwnLevel,
) -> SessionRun {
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
            let body = core::pin::pin!(worker(parts, ring, work, reset, &timer, own));
            let mut driven = core::pin::pin!(
                oer_soc_espressif_family_platform_executor::level::drive(&timer, &mut alarm, body,)
            );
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
/// A move's failure: the phase it names. The index 0x10 and above: the MAC did
/// not go idle, its activity in the low bits.
const MOVE: u32 = 22;
/// The channel a move goes away to.
const AWAY: u8 = 1;
/// A take-down's phase.
const TAKE_DOWN: u32 = 16;

/// The receiver's power and clock words at its points: the words at each
/// point the run has reached.
#[derive(Default)]
///
/// Each point's words are written into its field where they are read
/// ([`power_words_into`]), never carried by value (tasks/676).
struct PowerRecord {
    woken: Option<pair::PowerReadings>,
    first_down: Option<pair::PowerReadings>,
    first_up: Option<pair::PowerReadings>,
    last_down: Option<pair::PowerReadings>,
    last_up: Option<pair::PowerReadings>,
}

impl PowerRecord {
    /// The words kept at `which`, when the run has reached it.
    fn at<'a>(
        &'a self,
        powered: &'a pair::PowerReadings,
        which: service::PowerPoint,
    ) -> Option<&'a pair::PowerReadings> {
        match which {
            service::PowerPoint::BroughtPowered => Some(powered),
            service::PowerPoint::Woken => self.woken.as_ref(),
            service::PowerPoint::FirstDown => self.first_down.as_ref(),
            service::PowerPoint::FirstUp => self.first_up.as_ref(),
            service::PowerPoint::LastDown => self.last_down.as_ref(),
            service::PowerPoint::LastUp => self.last_up.as_ref(),
            // The worker's, between two registrations.
            service::PowerPoint::TakenDown => None,
        }
    }

    /// After a power turn wrote its two readings as the last: the first
    /// turn's are kept as the first, copied in place.
    fn keep_first(&mut self) {
        let Self {
            first_down,
            first_up,
            last_down,
            last_up,
            ..
        } = self;
        if first_down.is_some() {
            return;
        }
        if let Some(down) = last_down {
            first_down
                .insert(pair::PowerReadings::new())
                .clone_from(down);
        }
        if let Some(up) = last_up {
            first_up.insert(pair::PowerReadings::new()).clone_from(up);
        }
    }
}

/// The radio's power and clock words as they are, written into `slot`.
fn power_words_into(slot: &mut Option<pair::PowerReadings>, radio: &Radio, sar: u32) {
    let readings = slot.insert(pair::PowerReadings::new());
    let observed = radio.observe_power();
    let platform = radio.observe_platform_clocks(&observed.1);
    pair::power_words_into(readings, observed, sar, platform);
}

/// The power words after a take-down. The last release leaves the modem's
/// register bus clock off (`tasks/474`), so the modem's words read
/// unreadable: the probe opens the clock for one more reading by its own
/// claim of the word, closes it again, and takes from that reading only the
/// words the first could not read. Every other word is the first reading's,
/// the bus clock's own among them.
///
/// Written into `slot`, the worker's place for them, in this function's
/// own frame (tasks/676).
#[inline(never)]
fn taken_down_words_into(slot: &mut Option<pair::PowerReadings>, radio: &Radio, sar: u32) {
    power_words_into(slot, radio, sar);
    let Some(words) = slot.as_mut() else {
        return;
    };
    if words
        .iter()
        .all(|reading| reading.value != service::Value::Unreadable)
    {
        return;
    }
    let mut bus = modem_bus_clock();
    bus.modify_modem_ctrl0(|w| {
        w.set_reg_modem_clk_en(
            oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::modem_ctrl0::RegModemClkEn::Enabled,
        );
    });
    let mut opened = Some(pair::PowerReadings::new());
    power_words_into(&mut opened, radio, sar);
    let Some(opened) = opened else {
        return;
    };
    bus.modify_modem_ctrl0(|w| {
        w.set_reg_modem_clk_en(
            oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::modem_ctrl0::RegModemClkEn::Disabled,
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
}

/// The modem's register bus clock word, `HP_SYS_CLKRST.MODEM_CTRL0`, taken
/// by the probe to read the modem's words after a take-down, and the
/// written-back fields at rest (`crate::restore`, which reads
/// `MODEM_CONF` through it first): a probe's means, outside every owner's
/// contract.
pub(crate) fn modem_bus_clock() -> oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::HpSysClkrstRadio {
    #[expect(
        unsafe_code,
        reason = "the probe opens the modem's bus clock behind the HAL to read the modem's words at rest"
    )]
    #[expect(
        clippy::disallowed_methods,
        reason = "the probe opens the modem's bus clock behind the HAL to read the modem's words at rest"
    )]
    // SAFETY: the word is the radio domain's (the modem clock accounting's
    // power state). The probe writes the bus clock's field on this one task
    // while no registration is alive (after a take-down; at the boot's
    // point, before a registration and after a take-down for the restore
    // slot's fields), so no other code runs on the word; it closes the
    // clock again at once and lets the block go. The block is
    // a volatile access at a fixed address with no reference to memory.
    unsafe {
        oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::HpSysClkrstRadio::new(
            oer_portable_mmio::assume_owned::<
                oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::HpSysClkrstRadioClaim,
            >(),
        )
    }
}

/// The words around a stop: while the MAC ran, and after the reset.
type StopWords = (service::TakenBack, service::TakenBack);

/// The words of the MAC's block that `hal_deinit` takes back, as they read.
fn taken_back(
    words: &oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::channel::MacTakenBackWords,
) -> service::TakenBack {
    use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::channel::MacTakenBackBit;
    service::TakenBack {
        rx_active: words.priorities.rx_active,
        rx_ack: words.priorities.rx_ack,
        wifi_default: words.priorities.wifi_default,
        set: words.set.members().fold(0, |set, bit| {
            set | match bit {
                MacTakenBackBit::DefaultPriority => 1,
                MacTakenBackBit::StatisticsClear => 1 << 1,
                MacTakenBackBit::AuxBit1 => 1 << 2,
                MacTakenBackBit::HandshakeRequest => 1 << 3,
                MacTakenBackBit::HandshakeReady => 1 << 4,
            }
        }),
    }
}

/// The channel moved away and home, the ring up: the MAC quiet around the
/// two tunes. A quiet MAC whose tune failed, and one that did not go idle, is
/// the stop's.
fn moved(
    run: &mut crate::radio::MacRun<'_>,
    phy: &mut Phy<'_, '_, '_>,
    sensor: &PoweredTemperature<'_>,
    queues: &TxQueues,
    home: Ghz2_4Channel,
    timer: &RadioTimer<'_>,
    cycles: oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
) -> Result<service::Moved, Failure> {
    use oer_soc_espressif_esp32s31_drivers_radio_ieee80211_port::run::{NothingOut, Run};
    let away = Ghz2_4Channel::mhz20(AWAY).map_err(|_| (MOVE, 0))?;
    let dac = FirstDac::default();
    let Run::Up(up) = run.now() else {
        return Err((MOVE, 1));
    };
    let asked = cycles.sample();
    // The receiver starts no chain: its queues' rights are idle.
    let quiet = up
        .quiet(NothingOut::from(queues), &cycles)
        .map_err(|busy| (MOVE, 0x10 | u32::from(busy.activity.number())))?;
    let quiet_cycles = cycles.sample().wrapping_sub(asked);
    let began = timer.now();
    crate::radio::tune(phy, sensor, away, timer, &dac)?;
    crate::radio::tune(phy, sensor, home, timer, &dac)?;
    let _up = quiet.resume();
    Ok(service::Moved::Moved {
        quiet_cycles,
        deaf_micros: crate::radio::micros_between(began, timer.now()),
    })
}

/// The view of closed RF, or `failure` when an operation before left RF in
/// another state.
fn rf_closed<'g, 'a, 't>(
    phy: &'g mut Phy<'_, 'a, 't>,
    failure: Failure,
) -> Result<oer_soc_espressif_esp32s31_drivers_radio_phy::RfClosed<'g, 'a, RadioTimer<'t>>, Failure>
{
    match phy.rf() {
        Rf::Closed(closed) => Ok(closed),
        Rf::Open(_) | Rf::Out => Err(failure),
    }
}

/// The power detector's conversions a tracking pass reads, and its
/// temperature read's DAC told to the turn's.
struct ConversionTally<'d>(service::Conversions, &'d FirstDac);

impl ConversionTally<'_> {
    const fn conversions(&self) -> service::Conversions {
        self.0
    }
}

impl PhyObserver for &mut ConversionTally<'_> {
    fn temperature_completed(&mut self, outcome: PhyTemperatureOutcome) {
        let mut dac = self.1;
        dac.temperature_completed(outcome);
    }
    fn tx_sar_wait(
        &mut self,
        elapsed_micros: u64,
        observations: u16,
        ready: oer_soc_espressif_esp32s31_drivers_radio_phy::wait::Seen,
    ) {
        let conversions = &mut self.0;
        conversions.most_observations = conversions.most_observations.max(observations);
        if ready == oer_soc_espressif_esp32s31_drivers_radio_phy::wait::Seen::NotReady {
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

/// A tracking pass now at `threshold`: at zero the common and the transmit
/// branches are due, and the vendor's threshold is set again after it; at
/// the vendor's a branch runs only where the temperature moved by it. The
/// pass's conversions and its time in microseconds. Never inlined: its
/// temporaries lie in a frame of their own, beside the PHY's deepest calls.
#[inline(never)]
fn track_now(
    phy: &mut Phy<'_, '_, '_>,
    sensor: &PoweredTemperature<'_>,
    timer: &RadioTimer<'_>,
    dac: &FirstDac,
    threshold: service::PassThreshold,
) -> Result<(u32, service::Conversions, service::TrackingPass), Failure> {
    let mut tally = ConversionTally(service::Conversions::default(), dac);
    let policy = match threshold {
        service::PassThreshold::Zero => crate::radio::Policy::CalibrationForced,
        service::PassThreshold::Vendor => crate::radio::Policy::Vendor,
    };
    let began = timer.now();
    let tracked = crate::radio::track(phy, sensor, timer, &mut tally, policy);
    let track_micros = crate::radio::micros_between(began, timer.now());
    let pass = tracked?;
    Ok((track_micros, tally.conversions(), pass))
}

/// RF closed and woken again, as the vendor's last `esp_phy_disable` and
/// next `esp_phy_enable`: the sensor powered again, and the close's and the
/// wake's times in microseconds.
async fn close_and_wake<'a>(
    phy: &mut Phy<'_, '_, '_>,
    sensor: PoweredTemperature<'a>,
    timer: &RadioTimer<'_>,
    record: &mut PowerRecord,
) -> Result<(PoweredTemperature<'a>, u32, u32), Failure> {
    let began = timer.now();
    let closed = rf_open(phy, (CLOSE, 1))?.close(&sensor);
    let close_micros = crate::radio::micros_between(began, timer.now());
    let _closed = closed.map_err(|_| (CLOSE, 0))?;
    // The override's release after `phy_close_rf`, then its acquire at
    // `phy_wakeup_init`, before the wake: the sensor's owner's.
    let sensor = sensor.switch_off().power_on(|| settle_sar_reset(timer));
    let began = timer.now();
    let woken = apart!(rf_closed(phy, (WAKE, 1))?.wake());
    let wake_micros = crate::radio::micros_between(began, timer.now());
    let _open = woken.map_err(|_| (WAKE, 0))?;
    // The woken words go to the record where they are read (tasks/676).
    power_words_into(&mut record.woken, phy.radio(), sensor.observe_power_word());
    Ok((sensor, close_micros, wake_micros))
}

/// The SAR's reset held for its named settle before its power: the
/// sensor's power-on's wait, spun on the timer's counter.
fn settle_sar_reset(timer: &RadioTimer<'_>) {
    oer_soc_espressif_esp32s31_drivers_radio_phy::wait::short_settle(timer, SAR_I2C_RESET_SETTLE);
}

/// The permit of one command's result: the radio level's task names no
/// part of the HIL agent, only the service's request and answer types as
/// data.
type Reply<'e> = crate::radio::Done<'e, ReceiverCommand, Outcome, RadioNotify>;

/// Gives a command's result, and the radio level's end back for the next one.
///
/// The body is made by `body` inside this function's own frame, never
/// inlined into its caller's: a command's answer and the outcome around it
/// lie here, once, not in a slot of each arm of the caller's `match`
/// (tasks/676).
#[inline(never)]
fn answer<'e, B: Into<Answer>>(done: Reply<'e>, body: impl FnOnce() -> B) -> &'e mut RadioWork {
    done.answer(Outcome::Answer(body().into()))
}

/// Answer `request` with its endpoint's refusal. The registration's waits
/// are never refused: `book` answers them.
fn refuse<'e>(
    identity: Reply<'e>,
    request: ReceiverCommand,
    refusal: Refusal,
    book: &crate::radio::WaitBook,
) -> &'e mut RadioWork {
    match request {
        ReceiverCommand::RegistrationWaits(_) => answer(identity, || book.registration()),
        ReceiverCommand::PhySearches(_) => answer(identity, || service::Searches::Refused(refusal)),
        ReceiverCommand::SnapshotUp(_) => {
            answer(identity, || service::SnapshotPage::Refused(refusal))
        }
        ReceiverCommand::BringUp(_) => answer(identity, || service::BroughtUp::Refused(refusal)),
        ReceiverCommand::ReceiveCounters(_) => {
            answer(identity, || service::Counters::Refused(refusal))
        }
        ReceiverCommand::Stop(_) => answer(identity, || service::Stopped::Refused(refusal)),
        ReceiverCommand::Expect(_) => answer(identity, || service::Expecting::Refused(refusal)),
        ReceiverCommand::Window(_) => answer(identity, || service::Windowed::Refused(refusal)),
        ReceiverCommand::Stall(_) => answer(identity, || service::Stood::Refused(refusal)),
        ReceiverCommand::Turn(_) => answer(identity, || service::Turned::Refused(refusal)),
        ReceiverCommand::HandOver(_) => answer(identity, || service::HandedOver::Refused(refusal)),
        ReceiverCommand::TakeDown(_) => answer(identity, || service::TakenDown::Refused(refusal)),
        ReceiverCommand::WarmReset(_) => answer(identity, || service::Resetting::Refused(refusal)),
        ReceiverCommand::LevelWait(_) => {
            answer(identity, || service::LevelWaited::Refused(refusal))
        }
        ReceiverCommand::LevelRestart(_) => {
            answer(identity, || service::LevelRestarted::Refused(refusal))
        }
        ReceiverCommand::PowerWords(_) => {
            answer(identity, || service::SnapshotPage::Refused(refusal))
        }
        ReceiverCommand::RestoreFields(_) => {
            answer(identity, || service::RestoreTable::Refused(refusal))
        }
        ReceiverCommand::Move(_) => answer(identity, || service::Moved::Refused(refusal)),
        ReceiverCommand::ResetWords(_) => {
            answer(identity, || service::ResetWordsRead::Refused(refusal))
        }
        ReceiverCommand::LastPass(_) => answer(identity, || service::LastPassed::Refused(refusal)),
        ReceiverCommand::Marks(_) => answer(identity, || service::Marked::Refused(refusal)),
        ReceiverCommand::Agreement(_) => answer(identity, || service::Agreed::Refused(refusal)),
    }
}

/// After the bring-up's failure or the stop: every step but the
/// registration's waits in `book` is refused, until the next boot; the cold
/// snapshot is the owner's and still answers.
#[expect(
    clippy::infinite_loop,
    reason = "every step is refused until the next boot; the task's type is `Result<Infallible, Ended>`"
)]
async fn down(
    mut inbox: &mut RadioWork,
    book: &crate::radio::WaitBook,
) -> Result<core::convert::Infallible, Ended> {
    loop {
        let (request, identity) = inbox.next().await;
        inbox = refuse(identity, request, Refusal::Down, book);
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
    own: oer_soc_espressif_family_platform_executor::OwnLevel,
) -> Result<Returned, Ended> {
    let cycles = parts.cycles;
    let book = crate::radio::WaitBook::default();
    let timer = RadioTimer::counted(waits, cycles, &book);
    let mut radio_memory = MaybeUninit::uninit();
    let mut phy_memory = MaybeUninit::uninit();
    let Placed {
        mut radio,
        mut right,
        mut bus,
        mut sensor,
        rest,
        mut power_irq,
    } = place(parts, &mut radio_memory);
    let mut fields = crate::restore::Observer::default();
    fields.boot(&mut radio, &mut right, &mut bus);
    // The PHY's one place, in this frame: its take, before any request.
    let phy = crate::radio::Place::place(&mut phy_memory, &mut radio, &mut right, &mut bus, &timer);
    let mut resting = Resting::of(rest, ring);
    let mut taken_down = None;
    // The radio level's task's own level, made by its entry from its proof
    // of the hart: its port's start, stop and wait take it.
    loop {
        let life = crate::radio::apart!(registered(
            Session {
                timer: &timer,
                place: &mut *phy,
                sensor: &mut sensor,
                power_irq: &mut power_irq,
                inbox: &mut inbox,
                taken_down: &mut taken_down,
                cycles,
                reset,
                own: &own,
                fields: &mut fields,
            },
            resting,
        ));
        match life {
            Err(Down) => return down(&mut inbox, &book).await.map(|never| match never {}),
            Ok(Lived::Rested(Rested { resting: next })) => {
                resting = next;
            }
            Ok(Lived::Ending(at_rest)) => {
                let (rest, ring) = at_rest.into_parts();
                let parts = reunite(
                    Placed {
                        radio,
                        right,
                        bus,
                        sensor,
                        rest,
                        power_irq,
                    },
                    cycles,
                );
                return Ok(Returned {
                    parts,
                    ring,
                    work: inbox,
                });
            }
        }
    }
}

/// The radio's parts a registration's life borrows from the worker's frame.
struct Session<'a, 'p, 't, 'i> {
    timer: &'a RadioTimer<'t>,
    /// The PHY's place: the radio's domain, the PHY's right, the analog
    /// bus and the PHY's state.
    place: &'a mut crate::radio::Place<'p, 't>,
    /// The temperature sensor's device: powered before each registration
    /// and lent powered to the PHY's operations.
    sensor: &'a mut TemperatureDevice,
    /// The power bank, which each run of the MAC opens.
    power_irq: &'a mut MacPowerInterruptRegisters,
    inbox: &'i mut RadioWork,
    /// The words read after the last take-down, before this registration.
    taken_down: &'i mut Option<pair::PowerReadings>,
    cycles: oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
    reset: u32,
    /// The radio task's own level, made in its future from its entry's
    /// proof of the hart.
    own: &'a oer_soc_espressif_family_platform_executor::OwnLevel,
    /// The observer of the bring-ups and take-downs: the written-back
    /// fields at their points.
    fields: &'i mut crate::restore::Observer,
}

/// The radio reunited from what `place` split, its place emptied: the
/// session's parts again. No register is written; it cannot refuse.
fn reunite(
    placed: Placed<'_>,
    cycles: oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
) -> SessionParts {
    let Placed {
        radio,
        right,
        bus,
        sensor,
        rest,
        power_irq,
    } = placed;
    let crate::radio::Rest {
        wifi,
        mac_irq,
        identity: Identity { seed, station, ap },
    } = rest;
    SessionParts {
        radio: oer_soc_espressif_esp32s31_hal::system::root::RadioHardware::reunite(
            radio,
            oer_soc_espressif_esp32s31_hal::system::root::ProtocolPartitions {
                wifi,
                phy: right,
                analog: bus,
                sensor,
            },
        ),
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
    place: &'static mut MaybeUninit<Ring>,
    /// What the MAC handler raised, which each window takes.
    seen: MacSeen,
    /// The receive port's own parts, and its keeper at rest.
    receive: crate::receive::Receive,
    keeper: crate::receive::AtRest,
}

/// What the receive port's claim takes: the keeper's line, the proof of its
/// rest and the pend of the radio task it raises.
type KeeperClaim = (
    oer_soc_espressif_family_platform_executor::LevelLine<
        crate::receive::KeeperLevel,
        oer_soc_espressif_esp32s31_hal::system::platform::TaskControl<0>,
    >,
    oer_soc_espressif_family_platform_executor::Resting<crate::receive::KeeperLevel>,
    crate::receive::RadioFromKeeper,
);

impl RingParts {
    /// The ring's parts, claimed once an image, with the reader's ends of
    /// what the MAC handler raises.
    fn claim(seen: MacSeen, keeper: KeeperClaim) -> Result<Self, Failure> {
        let table = RX_TABLE.take().ok_or((phase::RING, 0))?;
        let table = RxTable::place::<ChipDma>(table).map_err(|_| (phase::RING, 1))?;
        let (arena, mut fresh) = Arena::<RingRx, BYTES>::claim().ok_or((phase::RING, 2))?;
        let handles: [Handle<RingRx>; RING] = first_of(&mut fresh).ok_or((phase::RING, 3))?;
        let (line, resting, pend) = keeper;
        // Every spare up the keeper's queue, once an image.
        let (receive, keeper) = crate::receive::claim(line, resting, pend, fresh)
            .map_err(|crate::receive::Unclaimed(index)| (phase::RING, 8 + index))?;
        let place = RING_PLACE
            .try_init(MaybeUninit::uninit())
            .ok_or((phase::RING, 6))?;
        Ok(Self {
            table,
            arena,
            handles,
            place,
            seen,
            receive,
            keeper,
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
    place: &'static mut MaybeUninit<Ring>,
    seen: MacSeen,
    receive: crate::receive::Receive,
    keeper: crate::receive::AtRest,
}

impl Resting {
    /// The bring-up's parts and the ring's, at rest.
    fn of(rest: crate::radio::Rest, ring: RingParts) -> Self {
        let RingParts {
            table,
            arena,
            handles,
            place,
            seen,
            receive,
            keeper,
        } = ring;
        Self {
            rest,
            table,
            arena,
            handles,
            place,
            seen,
            receive,
            keeper,
        }
    }

    /// The bring-up's parts and the ring's, apart again.
    fn into_parts(self) -> (crate::radio::Rest, RingParts) {
        let Self {
            rest,
            table,
            arena,
            handles,
            place,
            seen,
            receive,
            keeper,
        } = self;
        (
            rest,
            RingParts {
                table,
                arena,
                handles,
                place,
                seen,
                receive,
                keeper,
            },
        )
    }
}

/// How a registration's life ended: taken down and answered, ended at rest
/// by a restart, or [`Down`].
type Life = Result<Lived, Down>;

/// A life that left the parts at rest.
enum Lived {
    /// Taken down and answered: the next life follows.
    Rested(Rested),
    /// Ended at rest by a restart: the worker ends.
    Ending(Resting),
}

/// A life taken down and answered: the parts at rest; the words read after
/// the take-down are in the worker's place.
struct Rested {
    resting: Resting,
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
    record: oer_soc_espressif_esp32s31_hal::radio::domain::PhyTakeDown,
) -> service::TakeDownRecord {
    use oer_soc_espressif_esp32s31_hal::radio::domain::Written;
    let written = |written: Written| match written {
        Written::Made => service::Written::Made,
        Written::Missed => service::Written::Missed,
    };
    service::TakeDownRecord {
        close_control: written(record.close_control),
    }
}

/// One registration's life: the PHY registered, then Wi-Fi on over it for each
/// of its lives (a power turn ends one and begins the next), until a stop, a
/// take-down or a failure.
async fn registered<'a, 'p, 't>(session: Session<'a, 'p, 't, '_>, resting: Resting) -> Life {
    let Session {
        timer,
        place: phy_place,
        sensor,
        power_irq,
        inbox,
        taken_down,
        cycles,
        reset,
        own,
        fields,
    } = session;
    let bring = loop {
        let (request, id) = inbox.next().await;
        match request {
            ReceiverCommand::BringUp(_) => break id,
            ReceiverCommand::LevelWait(request) => {
                let waited = level_wait(timer, cycles, request).await;
                answer(id, || waited);
            }
            // At rest: the end, answered before the task returns.
            ReceiverCommand::LevelRestart(_) => {
                id.answer(Outcome::Ending);
                return Ok(Lived::Ending(resting));
            }
            ReceiverCommand::PowerWords(request) => match (taken_down.as_ref(), request.which) {
                (Some(words), service::PowerPoint::TakenDown) => {
                    answer(id, || pair::page(words, request.page));
                }
                _ => {
                    answer(id, || service::SnapshotPage::Refused(Refusal::NoSuchPage));
                }
            },
            ReceiverCommand::RestoreFields(_) => {
                answer(id, || fields.table());
            }
            other => {
                refuse(id, other, Refusal::NotUp, timer.tally());
            }
        }
    };
    let Resting {
        rest,
        table,
        arena,
        handles,
        place,
        seen,
        receive,
        keeper: at,
    } = resting;
    let crate::radio::Rest {
        wifi,
        mut mac_irq,
        identity,
    } = rest;
    // The temperature sensor and the SAR's analog I2C powered before the
    // registration, as ESP-IDF's override powers them at the vendor's
    // `phy_tsens_read_init`, and lent powered to the PHY's operations.
    let powered = sensor.power_on_for_registration(|| settle_sar_reset(timer));
    let up = async {
        let mut up = apart!(register_observed(timer, phy_place, &powered, fields))?;
        let cold = Cold::of(&mut up.phy, identity)?;
        Ok((up, cold))
    };
    let (
        Registered {
            mut phy,
            polls: register_polls,
            micros: register_micros,
        },
        cold,
    ) = match up.await {
        Ok(up) => up,
        Err((phase, index)) => {
            answer(bring, || {
                service::BroughtUp::Failed(service::Failure { phase, index })
            });
            return Err(Down);
        }
    };
    let (mut wifi, walker) = WifiOff::from_partition(wifi);
    let mut kept = Kept {
        timer,
        cycles,
        own,
        reset,
        identity,
        arena,
        seen,
        receive,
        cold,
        fields: &mut *fields,
        up: pair::Readings::new(),
        powered: pair::PowerReadings::new(),
        record: PowerRecord::default(),
        before: service::Counts::default(),
        last_pass: None,
        first_words: service::TakenBack::default(),
        stop_words: None,
        marks: AirMarks::default(),
        sender: None,
    };
    let mut entry = Entry::BringUp(BringUp {
        id: bring,
        ring: RingRest {
            parts: RxRingParts {
                table,
                walker,
                arena,
                ring: handles,
            },
            place,
            at,
            bank: Bank::Free(&mut mac_irq),
            power: Bank::Free(power_irq),
        },
        sensor: powered,
        register_polls,
        register_micros,
    });
    // What the last life left, taken out of its sum here: what it borrowed is
    // free again after the block.
    let (id, kind, keeper, sensor_on, RingHome { parts, place, at }) = {
        let last = loop {
            // Pinned where it is made: a life's future is never moved.
            let (off, left) = apart!(wifi.on(&mut phy, async |on, mac| {
                apart!(wifi_life(on, mac, entry, &mut kept))
            }));
            wifi = off;
            match left {
                // Wi-Fi is off between its two lives: the words read.
                Left::PowerTurn(turn) => {
                    power_words_into(
                        &mut kept.record.last_down,
                        phy.radio(),
                        turn.sensor.observe_power_word(),
                    );
                    entry = Entry::PowerTurn(turn);
                }
                Left::Last(last) => break last,
            }
        };
        let Last { ring, end } = last;
        match end {
            End::Failed(inbox) => {
                drop(phy);
                failed(inbox, &mut kept).await;
                return Err(Down);
            }
            End::Stopped {
                id,
                began,
                keeper,
                sensor,
            } => {
                // The PHY is taken down after Wi-Fi, the sensor switched off
                // after it.
                drop(phy);
                drop(sensor);
                answer(id, || service::Stopped::Stopped {
                    micros: micros_since(began),
                    keeper: Some(keeper),
                });
                return Err(Down);
            }
            End::TakeDown {
                id,
                kind,
                keeper,
                sensor,
            } => (id, kind, keeper, sensor, ring),
        }
    };
    // Wi-Fi is off: the PHY's take-down is the last of the radio.
    let RxRingParts {
        table,
        walker,
        arena,
        ring: handles,
    } = parts;
    let wifi = wifi.into_partition(walker);
    let Kept {
        seen,
        receive,
        fields,
        ..
    } = kept;
    let taken = take_down(phy, sensor_on, kind, cycles);
    // A registration let go is made here, the guard gone.
    let (taken_cycles, polls, finished) = match taken {
        Taken::Registration { polls } => {
            let (ended, taken, began) = {
                // Powered for the registration as a bring-up's,
                // switched off at this scope's end, after the
                // registration's future.
                let powered = sensor.power_on_for_registration(|| settle_sar_reset(timer));
                let register = core::pin::pin!(crate::radio::register(phy_place, &powered));
                let (ended, taken) = polled_at_most(register, polls).await;
                (ended, taken, cycles.sample())
                // The registration's future is let go here, at
                // its scope's end, with what it holds.
            };
            let dropped = cycles.sample().wrapping_sub(began);
            let finished = ended.is_some();
            // Ended by itself: its guard, if any, is let go here.
            let began = cycles.sample();
            drop(ended);
            (
                dropped.wrapping_add(cycles.sample().wrapping_sub(began)),
                taken,
                finished,
            )
        }
        Taken::Done {
            cycles,
            polls,
            finished,
        } => (cycles, polls, finished),
    };
    taken_down_words_into(taken_down, phy_place.radio(), sensor.observe_power_word());
    fields.taken_down(phy_place);
    let record = phy_place.radio().last_phy_take_down().map(record_of);
    answer(id, || service::TakenDown::Down {
        record,
        cycles: taken_cycles,
        polls,
        finished,
        keeper,
    });
    Ok(Lived::Rested(Rested {
        resting: Resting {
            rest: crate::radio::Rest {
                wifi,
                mac_irq,
                identity,
            },
            table,
            arena,
            handles,
            place,
            seen,
            receive,
            keeper: at,
        },
    }))
}

/// What a registration's life keeps in its place through every life of Wi-Fi:
/// the reader's ends, the cold start's inputs and what the host asks to be
/// told.
struct Kept<'a, 't, 'f> {
    timer: &'a RadioTimer<'t>,
    cycles: oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
    /// The radio task's own level: its hart and its wait.
    own: &'a oer_soc_espressif_family_platform_executor::OwnLevel,
    reset: u32,
    identity: Identity,
    arena: Arena<RingRx, BYTES>,
    seen: MacSeen,
    receive: crate::receive::Receive,
    cold: Cold,
    /// The observer of the bring-up's points: the written-back fields.
    fields: &'f mut crate::restore::Observer,
    /// The snapshot after the bring-up.
    up: pair::Readings,
    /// The power and clock words just after Wi-Fi's first power-up.
    powered: pair::PowerReadings,
    record: PowerRecord,
    /// The window before the turn in work.
    before: service::Counts,
    /// The last turn's tracking pass: absent when it ran none.
    last_pass: Option<service::TrackingPass>,
    /// The words `hal_deinit` takes back, after the first reset.
    first_words: service::TakenBack,
    /// The same words around the last turn's stop.
    stop_words: Option<StopWords>,
    /// The last window's marks, written by the window where they are kept.
    marks: AirMarks,
    /// The sender the host named.
    sender: Option<[u8; 6]>,
}

impl Kept<'_, '_, '_> {
    /// Answer what is told from this place whatever the radio does; every
    /// other command comes back.
    fn told<'x>(
        &self,
        id: Reply<'x>,
        request: ReceiverCommand,
        taken: u32,
    ) -> Result<&'x mut RadioWork, (Reply<'x>, ReceiverCommand)> {
        Ok(match request {
            ReceiverCommand::LevelWait(_) => {
                answer(id, || service::LevelWaited::Refused(Refusal::AlreadyUp))
            }
            ReceiverCommand::LevelRestart(_) => {
                answer(id, || service::LevelRestarted::Refused(Refusal::AlreadyUp))
            }
            ReceiverCommand::BringUp(_) => {
                answer(id, || service::BroughtUp::Refused(Refusal::AlreadyUp))
            }
            ReceiverCommand::HandOver(_) => {
                // A command that does no work: its answer is the two marks.
                let answering = self.cycles.sample();
                id.answer(Outcome::Marks(Marks { taken, answering }))
            }
            ReceiverCommand::SnapshotUp(request) => {
                answer(id, || pair::page(&self.up, request.page))
            }
            ReceiverCommand::RegistrationWaits(_) => {
                answer(id, || self.timer.tally().registration())
            }
            ReceiverCommand::RestoreFields(_) => answer(id, || self.fields.table()),
            ReceiverCommand::PowerWords(request) => {
                match self.record.at(&self.powered, request.which) {
                    Some(words) => answer(id, || pair::page(words, request.page)),
                    None => answer(id, || service::SnapshotPage::Refused(Refusal::NoSuchPage)),
                }
            }
            ReceiverCommand::Marks(request) => answer(id, || self.marks.page(request.page)),
            ReceiverCommand::ResetWords(_) => answer(id, || match self.stop_words {
                Some((running, reset)) => service::ResetWordsRead::Read {
                    first: self.first_words,
                    running,
                    reset,
                },
                None => service::ResetWordsRead::NoTurn,
            }),
            ReceiverCommand::LastPass(_) => answer(id, || match self.last_pass {
                Some(pass) => service::LastPassed::Passed(pass),
                None => service::LastPassed::NoPass,
            }),
            other => return Err((id, other)),
        })
    }

    /// The window of `millis` over the ring, from the named sender.
    async fn window(
        &mut self,
        sender: [u8; 6],
        millis: u32,
        chains: Option<&mut ChainRecord>,
    ) -> Result<Counts, Failure> {
        // A turn's windows record no marks; a window of the host's does.
        let mut service = Service {
            receive: &mut self.receive,
            arena: self.arena,
            seen: &mut self.seen,
            station: self.identity.station,
            sender,
            own: self.own,
        };
        window(&mut service, millis, chains, None, self.timer).await
    }

    /// The ring's handles and the spares up the keeper's queue.
    fn spares(&self) -> usize {
        SPARES.saturating_sub(self.receive.ends.spares.free_capacity())
    }
}

/// After a step that failed with the radio down: what the life kept is told,
/// everything else refused, until the host's stop.
async fn failed(mut inbox: &mut RadioWork, kept: &mut Kept<'_, '_, '_>) {
    loop {
        let (request, id) = inbox.next().await;
        let taken = kept.cycles.sample();
        inbox = match kept.told(id, request, taken) {
            Ok(inbox) => inbox,
            Err((id, other)) => {
                let stopped = matches!(other, ReceiverCommand::Stop(_));
                let inbox = refuse(id, other, Refusal::Down, kept.timer.tally());
                if stopped {
                    return;
                }
                inbox
            }
        };
    }
}

/// An interrupt bank between two runs: free, or masked by its guard since the
/// run before.
enum Bank<'e, E: oer_soc_espressif_esp32s31_drivers_radio_ieee80211_port::BankEnable> {
    Free(&'e mut E),
    Masked(oer_soc_espressif_esp32s31_drivers_radio_ieee80211_port::Masked<'e, E>),
}

impl<'e, E: oer_soc_espressif_esp32s31_drivers_radio_ieee80211_port::BankEnable> Bank<'e, E> {
    fn masked(self) -> oer_soc_espressif_esp32s31_drivers_radio_ieee80211_port::Masked<'e, E> {
        match self {
            Self::Free(bank) => {
                oer_soc_espressif_esp32s31_drivers_radio_ieee80211_port::Masked::take(bank)
            }
            Self::Masked(bank) => bank,
        }
    }
}

/// The ring's parts, its keeper and the two banks, between two runs of the
/// MAC.
struct RingRest<'e> {
    parts: Parts,
    place: &'static mut MaybeUninit<Ring>,
    at: crate::receive::AtRest,
    bank: Bank<'e, MacInterruptEnable>,
    power: Bank<'e, MacPowerInterruptRegisters>,
}

/// The ring's parts and its keeper after a registration's last run.
struct RingHome {
    parts: Parts,
    place: &'static mut MaybeUninit<Ring>,
    at: crate::receive::AtRest,
}

/// The MAC running over the published ring, its keeper not started.
struct RingOpen<'e> {
    run: crate::radio::MacRun<'e>,
    ring: Occupied<'static, Ring>,
    enabled: WalkerEnabled,
    queues: TxQueues,
    at: crate::receive::AtRest,
    bank: Bank<'e, MacInterruptEnable>,
}

/// The ring up: its keeper running, the MAC bank unmasked.
struct RingUp<'e> {
    running: crate::receive::Running<'e>,
    /// The MAC's run.
    run: crate::radio::MacRun<'e>,
    /// The transmit queues' rights of the MAC's opening: no chain is on
    /// them, and the stop's reset takes them back.
    queues: TxQueues,
}

/// The cold start from a reset MAC: the preparation, the channel, the core and
/// the publication; the channel's time in microseconds. A failure gives the
/// MAC and the ring back at rest.
async fn open_ring<'e>(
    on: &mut On<'_, '_, '_, '_>,
    mac: ResetMac,
    ring: RingRest<'e>,
    kept: &mut Kept<'_, '_, '_>,
    sensor: &PoweredTemperature<'_>,
    dac: &FirstDac,
) -> Result<(RingOpen<'e>, u32), (MacAtRest, RingRest<'e>, Failure)> {
    let mut ring = ring;
    let prepared = apart!(prepare(
        on,
        mac,
        &mut ring.parts.walker,
        &mut kept.cold,
        kept.timer,
        sensor,
        dac,
    ));
    let (prepared, channel_micros) = match prepared {
        Ok(prepared) => prepared,
        Err((mac, failure)) => return Err((mac, ring, failure)),
    };
    let RingRest {
        parts,
        place,
        at,
        bank,
        power,
    } = ring;
    let (run, ring, enabled, queues) =
        begin::<_, BYTES, RING, RING_LONGEST>(prepared, power.masked(), place, parts);
    Ok((
        RingOpen {
            run,
            ring,
            enabled,
            queues,
            at,
            bank,
        },
        channel_micros,
    ))
}

/// The port's start: the keeper started with the published ring, then the MAC
/// bank's mask published.
fn start_ring<'e>(open: RingOpen<'e>, kept: &mut Kept<'_, '_, '_>) -> RingUp<'e> {
    let RingOpen {
        run,
        ring,
        enabled,
        queues,
        at,
        bank,
    } = open;
    let running = kept.receive.start(
        at,
        crate::receive::Stamped::new(
            oer_soc_espressif_esp32s31_drivers_radio_ieee80211_port::HalRing::new(
                ring,
                kept.cycles,
            ),
        ),
        enabled,
        bank.masked(),
        oer_soc_espressif_esp32s31_hal::radio::ieee80211::init::MAC_STATION_INTERRUPT_MASK,
        kept.own.hart(),
    );
    RingUp {
        running,
        run,
        queues,
    }
}

/// The ring down: the MAC, its block reset, and the ring at rest.
struct RingDown<'e> {
    mac: ResetMac,
    ring: RingRest<'e>,
    keeper: service::KeeperRecord,
    /// Whether every unit the keeper sent down before its end went back up.
    given_back: Result<(), Failure>,
}

/// The one stop of a run: the port's (the MAC bank masked, the keeper's end),
/// the MAC's halt and its block's reset, the ring's release, the queues' rights
/// taken back, and what the keeper sent down given back up. Every way out of
/// Wi-Fi's level after a start goes through it.
async fn stop_ring<'e>(
    on: &mut On<'_, '_, '_, '_>,
    up: RingUp<'e>,
    kept: &mut Kept<'_, '_, '_>,
) -> RingDown<'e> {
    let RingUp {
        running,
        run,
        queues,
    } = up;
    let crate::receive::Stopped {
        bank,
        at,
        ring,
        edge,
        record,
        outcome,
    } = kept.receive.stop(running, kept.own.hart()).await;
    let words = taken_back(&run.readings().taken_back_words());
    let crate::radio::Stopped {
        mac,
        transmit,
        parts,
        place,
        power,
    } = stop_after_edge(on, run, &bank, ring.into_ring(), edge, kept.cycles);
    kept.stop_words = Some((words, taken_back(&mac.readings().taken_back_words())));
    // No chain is on a transmit queue of the receiver.
    transmit.retire(queues);
    RingDown {
        mac,
        ring: RingRest {
            parts,
            place,
            at,
            bank: Bank::Masked(bank),
            power: Bank::Masked(power),
        },
        keeper: crate::receive::record_of(&record, outcome),
        given_back: crate::receive::give_back_down(&kept.receive).map_err(|_| (phase::RING, 0x41)),
    }
}

/// How a life of Wi-Fi begins.
enum Entry<'x, 'e, 'a> {
    /// The registration's first.
    BringUp(BringUp<'x, 'e, 'a>),
    /// After a power turn's power-down.
    PowerTurn(PowerTurn<'x, 'e, 'a>),
}

/// The bring-up in work, the PHY registered.
struct BringUp<'x, 'e, 'a> {
    id: Reply<'x>,
    ring: RingRest<'e>,
    sensor: PoweredTemperature<'a>,
    register_polls: u32,
    register_micros: u32,
}

/// A turn in work, its ring down.
struct Turning<'x, 'e> {
    id: Reply<'x>,
    ring: RingRest<'e>,
    sender: [u8; 6],
    millis: u32,
    keeper: service::KeeperRecord,
    /// The stop's time in microseconds.
    stopped: u32,
    /// The ring's handles and the spares up the keeper's queue.
    handles: usize,
}

/// A power turn in work: RF closed, the sensor off.
struct PowerTurn<'x, 'e, 'a> {
    turning: Turning<'x, 'e>,
    sensor: SwitchedOffTemperature<'a>,
    close_micros: u32,
    /// When the power-down began.
    began: Instant,
}

/// How a life of Wi-Fi ended, and the answer it still owes.
enum Left<'x, 'e, 'a> {
    /// The next life goes on with the turn.
    PowerTurn(PowerTurn<'x, 'e, 'a>),
    /// The registration's last.
    Last(Last<'x, 'a>),
}

/// A registration's last life of Wi-Fi: the ring at rest, and how it ended.
struct Last<'x, 'a> {
    ring: RingHome,
    end: End<'x, 'a>,
}

/// How a registration's last life of Wi-Fi ended.
enum End<'x, 'a> {
    /// A step failed and was answered: the radio is down.
    Failed(&'x mut RadioWork),
    Stopped {
        id: Reply<'x>,
        began: Instant,
        keeper: service::KeeperRecord,
        sensor: PoweredTemperature<'a>,
    },
    TakeDown {
        id: Reply<'x>,
        kind: service::TakeDownKind,
        keeper: service::KeeperRecord,
        sensor: PoweredTemperature<'a>,
    },
}

/// The way out of Wi-Fi's last life: the MAC at rest, and the two banks'
/// guards ended here, while the MAC's block is still clocked.
fn last<'x, 'e, 'a>(
    mac: impl Into<MacAtRest>,
    ring: RingRest<'e>,
    end: End<'x, 'a>,
) -> (MacAtRest, Left<'x, 'e, 'a>) {
    let RingRest {
        parts,
        place,
        at,
        bank,
        power,
    } = ring;
    drop((bank, power));
    (
        mac.into(),
        Left::Last(Last {
            ring: RingHome { parts, place, at },
            end,
        }),
    )
}

/// Wi-Fi up with its ring: what a life's loop holds.
struct Receiving<'e, 'a> {
    ring: RingUp<'e>,
    /// The temperature sensor, powered while RF is open.
    sensor: PoweredTemperature<'a>,
    steps: Steps,
}

/// What a life's start or a turn gives: the ring up and the task's end, or the
/// way out.
type Stepped<'x, 'e, 'a> =
    Result<(Receiving<'e, 'a>, &'x mut RadioWork), (MacAtRest, Left<'x, 'e, 'a>)>;

/// One life of Wi-Fi: its entry, then each step the host asks for. Every way
/// out after a start goes through [`stop_ring`].
async fn wifi_life<'x, 'e, 'a>(
    on: &mut On<'_, '_, '_, '_>,
    mac: UnresetMac,
    entry: Entry<'x, 'e, 'a>,
    kept: &mut Kept<'_, '_, '_>,
) -> (MacAtRest, Left<'x, 'e, 'a>) {
    let entered = match entry {
        Entry::BringUp(bring) => apart!(brought_up(on, mac, bring, kept)),
        Entry::PowerTurn(turn) => apart!(powered_again(on, mac, turn, kept)),
    };
    let (mut receiving, mut inbox) = match entered {
        Ok(entered) => entered,
        Err(left) => return left,
    };
    loop {
        let (request, id) = inbox.next().await;
        // Taken: the command is this task's.
        let taken = kept.cycles.sample();
        let (id, request) = match kept.told(id, request, taken) {
            Ok(end) => {
                inbox = end;
                continue;
            }
            Err(other) => other,
        };
        // The other steps run only while no step failed.
        if let Steps::Failed = receiving.steps
            && !matches!(
                request,
                ReceiverCommand::PhySearches(_)
                    | ReceiverCommand::ReceiveCounters(_)
                    | ReceiverCommand::Stop(_)
                    | ReceiverCommand::TakeDown(_)
                    | ReceiverCommand::WarmReset(_)
                    | ReceiverCommand::Move(_)
            )
        {
            inbox = refuse(id, request, Refusal::StepFailed, kept.timer.tally());
            continue;
        }
        match request {
            ReceiverCommand::PhySearches(_) => {
                inbox = answer(id, || crate::radio::searches_of(on.over().state().record()));
            }
            ReceiverCommand::ReceiveCounters(_) => {
                // The ring's state is its keeper's to read: asked, and its one
                // answer awaited.
                let (words, running) = kept
                    .receive
                    .report(receiving.ring.running, kept.own.hart(), kept.own)
                    .await;
                receiving.ring.running = running;
                let (standing, controls, seats) = crate::receive::ring_report(words);
                let ring = pair::ring_state(standing, controls, seats);
                inbox = answer(id, || {
                    pair::counters(receiving.ring.run.readings(), Some(ring))
                });
            }
            ReceiverCommand::Stop(_) => {
                let began = EmbassyClock.now();
                let Receiving { ring, sensor, .. } = receiving;
                let down = stop_ring(on, ring, kept).await;
                let end = End::Stopped {
                    id,
                    began,
                    keeper: down.keeper,
                    sensor,
                };
                return last(down.mac, down.ring, end);
            }
            ReceiverCommand::WarmReset(request) => {
                answer(id, || service::Resetting::Resetting);
                // The answer leaves the console before the reset.
                wait_micros(kept.timer, 20_000).await;
                warm_reset(request.kind);
            }
            ReceiverCommand::TakeDown(request) => {
                let Receiving { ring, sensor, .. } = receiving;
                let down = stop_ring(on, ring, kept).await;
                let end = match down.given_back {
                    Ok(()) => End::TakeDown {
                        id,
                        kind: request.kind,
                        keeper: down.keeper,
                        sensor,
                    },
                    Err(_) => End::Failed(answer(id, || {
                        service::TakenDown::Failed(service::Failure {
                            phase: TAKE_DOWN,
                            index: 1,
                        })
                    })),
                };
                return last(down.mac, down.ring, end);
            }
            ReceiverCommand::Move(_) => {
                let moved = match moved(
                    &mut receiving.ring.run,
                    on.over(),
                    &receiving.sensor,
                    &receiving.ring.queues,
                    kept.cold.channel,
                    kept.timer,
                    kept.cycles,
                ) {
                    Ok(moved) => moved,
                    Err((phase, index)) => {
                        service::Moved::Failed(service::Failure { phase, index })
                    }
                };
                inbox = answer(id, || moved);
            }
            ReceiverCommand::Turn(request) => {
                (receiving, inbox) = match apart!(turn(on, id, request, receiving, kept)) {
                    Ok(turned) => turned,
                    Err(left) => return left,
                };
            }
            ReceiverCommand::Expect(expect) => {
                kept.sender = Some(expect.sender);
                inbox = answer(id, || service::Expecting::Expecting);
            }
            ReceiverCommand::Window(request) => {
                inbox = window_asked(id, request, &mut receiving.steps, kept).await;
            }
            ReceiverCommand::Agreement(request) => {
                let agreed = match kept.sender {
                    Some(sender) => agreement(receiving.ring.run.access(), sender, request),
                    None => service::Agreed::Refused(Refusal::NoSender),
                };
                inbox = answer(id, || agreed);
            }
            ReceiverCommand::Stall(request) => {
                // The spares withheld: no window takes the keeper's
                // units or gives its spares back, so the ring fills.
                wait_micros(kept.timer, u64::from(request.millis) * 1_000).await;
                let (words, running) = kept
                    .receive
                    .report(receiving.ring.running, kept.own.hart(), kept.own)
                    .await;
                receiving.ring.running = running;
                let (standing, _, _) = crate::receive::ring_report(words);
                inbox = answer(id, || service::Stood::Standing(pair::standing_of(standing)));
            }
            // Told above.
            other @ (ReceiverCommand::SnapshotUp(_)
            | ReceiverCommand::RegistrationWaits(_)
            | ReceiverCommand::BringUp(_)
            | ReceiverCommand::HandOver(_)
            | ReceiverCommand::PowerWords(_)
            | ReceiverCommand::LevelWait(_)
            | ReceiverCommand::LevelRestart(_)
            | ReceiverCommand::RestoreFields(_)
            | ReceiverCommand::LastPass(_)
            | ReceiverCommand::ResetWords(_)
            | ReceiverCommand::Marks(_)) => {
                inbox = refuse(id, other, Refusal::AlreadyUp, kept.timer.tally());
            }
        }
    }
}

/// The rest of a bring-up under Wi-Fi's level, from the words after the
/// power-up to the keeper's start.
async fn brought_up<'x, 'e, 'a>(
    on: &mut On<'_, '_, '_, '_>,
    mac: UnresetMac,
    bring: BringUp<'x, 'e, 'a>,
    kept: &mut Kept<'_, '_, '_>,
) -> Stepped<'x, 'e, 'a> {
    let BringUp {
        id,
        ring,
        sensor,
        register_polls,
        register_micros,
    } = bring;
    let failed = |id, (phase, index): Failure| {
        End::Failed(answer(id, || {
            service::BroughtUp::Failed(service::Failure { phase, index })
        }))
    };
    let tuned = apart!(tune_in(
        on,
        kept.timer,
        &sensor,
        &mut *kept.fields,
        &mut kept.powered,
    ));
    let TunedIn {
        channel_micros,
        temperature_dac,
    } = match tuned {
        Ok(tuned) => tuned,
        Err(failure) => return Err(last(mac, ring, failed(id, failure))),
    };
    let mac = on.first_reset(mac, crate::radio::WIDTH);
    kept.first_words = taken_back(&mac.readings().taken_back_words());
    // The preparation's channel is the bring-up's second; its time and
    // DAC are not reported.
    let dac = FirstDac::default();
    let (open, _channel_micros) = match open_ring(on, mac, ring, kept, &sensor, &dac).await {
        Ok(open) => open,
        Err((mac, ring, failure)) => return Err(last(mac, ring, failed(id, failure))),
    };
    let Identity { station, ap, .. } = kept.identity;
    let inbox = answer(id, || service::BroughtUp::Up {
        station,
        ap,
        register_micros,
        register_polls,
        channel_micros,
        temperature_dac,
        record: phy_record_of(on.over().state().record()),
    });
    pair::up(&mut kept.up, kept.reset, on.over(), &sensor);
    Ok((
        Receiving {
            ring: start_ring(open, kept),
            sensor,
            steps: Steps::Open,
        },
        inbox,
    ))
}

/// One window the host asked for, answered.
async fn window_asked<'x>(
    id: Reply<'x>,
    request: service::Window,
    steps: &mut Steps,
    kept: &mut Kept<'_, '_, '_>,
) -> &'x mut RadioWork {
    let Some(sender) = kept.sender else {
        return answer(id, || service::Windowed::Refused(Refusal::NoSender));
    };
    let mut record = ChainRecord {
        cases: [ChainCase::default(); CASES.len()],
    };
    let chains = match request.record {
        service::Record::Chains => Some(&mut record),
        service::Record::Counts => None,
    };
    kept.marks.clear();
    let counted = {
        let mut service = Service {
            receive: &mut kept.receive,
            arena: kept.arena,
            seen: &mut kept.seen,
            station: kept.identity.station,
            sender,
            own: kept.own,
        };
        window(
            &mut service,
            request.millis,
            chains,
            Some(&mut kept.marks),
            kept.timer,
        )
        .await
    };
    match counted {
        Ok(counts) => answer(id, || service::Windowed::Counted {
            counts: counts.to_service(),
            signal: counts.signal,
            // The spares up the keeper's queue.
            spares: u8::try_from(kept.spares()).unwrap_or(u8::MAX),
            chains: CASES
                .iter()
                .zip(&record.cases)
                .map(|(case, per)| service::ChainCase {
                    tag: case.tag(),
                    chains: per.chains,
                    mismatched: per.mismatched,
                })
                .collect(),
            stream: counts.stream,
            foreign: counts.named.clone(),
        }),
        Err((phase, index)) => {
            *steps = Steps::Failed;
            answer(id, || {
                service::Windowed::Failed(service::Failure { phase, index })
            })
        }
    }
}

/// End the PHY's guard as `kind` asks, with the rest of the radio already
/// taken down: the cycles of the guard's drop, or the registration to make
/// after it.
fn take_down(
    mut phy: Phy<'_, '_, '_>,
    sensor: PoweredTemperature<'_>,
    kind: service::TakeDownKind,
    cycles: oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
) -> Taken {
    match kind {
        service::TakeDownKind::FromOpen => {
            let began = cycles.sample();
            drop(phy);
            drop(sensor);
            Taken::Done {
                cycles: cycles.sample().wrapping_sub(began),
                polls: 0,
                finished: true,
            }
        }
        service::TakeDownKind::LetGoRegistration { polls } => {
            drop(phy);
            drop(sensor);
            Taken::Registration { polls }
        }
        service::TakeDownKind::FromClosed => {
            let finished = match phy.rf() {
                Rf::Open(open) => open.close(&sensor).is_ok(),
                Rf::Closed(_) | Rf::Out => false,
            };
            // The override's release after `phy_close_rf`: the sensor's
            // owner's.
            drop(sensor);
            // A failed close leaves the PHY up: the guard's end takes it
            // down as after a close.
            let began = cycles.sample();
            drop(phy);
            Taken::Done {
                cycles: cycles.sample().wrapping_sub(began),
                polls: 0,
                finished,
            }
        }
    }
}

/// A future, pinned where its caller made it, polled at most `polls` times:
/// its output if it ended by then, and the polls it took. It owns nothing:
/// the caller's scope holds the future, and its end lets it go.
async fn polled_at_most<F: core::future::Future>(
    mut future: core::pin::Pin<&mut F>,
    polls: u32,
) -> (Option<F::Output>, u32) {
    let mut taken = 0u32;
    core::future::poll_fn(|context| {
        if taken >= polls {
            return core::task::Poll::Ready((None, taken));
        }
        taken = taken.saturating_add(1);
        match crate::radio::poll_apart(future.as_mut(), context) {
            core::task::Poll::Ready(output) => core::task::Poll::Ready((Some(output), taken)),
            core::task::Poll::Pending => core::task::Poll::Pending,
        }
    })
    .await
}

/// Reset with the radio up, as `kind` asks: the fatal path's software reset
/// (`LP_SYS.SYS_CTRL.SYS_SW_RST`), or the armed watchdog left unfed: this
/// level's task keeps the CPU, so the feeding task below it never runs.
fn warm_reset(kind: service::WarmResetKind) -> ! {
    match kind {
        service::WarmResetKind::Software => {
            oer_soc_espressif_family_platform_runtime::fatal::reset_recording::<
                oer_soc_espressif_esp32s31_hal::system::platform::Port,
            >(|_, _| ())
        }
        service::WarmResetKind::Watchdog => loop {
            core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
        },
    }
}

/// The answer of a turn that failed.
fn turn_failed<'x>(id: Reply<'x>, (phase, index): Failure) -> &'x mut RadioWork {
    answer(id, || {
        service::Turned::Failed(service::Failure { phase, index })
    })
}

/// The way out of a turn that failed with its ring down.
fn turning_failed<'x, 'e, 'a>(
    mac: impl Into<MacAtRest>,
    turning: Turning<'x, 'e>,
    failure: Failure,
) -> (MacAtRest, Left<'x, 'e, 'a>) {
    let Turning { id, ring, .. } = turning;
    last(mac, ring, End::Failed(turn_failed(id, failure)))
}

/// One `Turn` command: its own future, polled in a frame of its own
/// ([`crate::radio::apart`]), so that its temporaries do not lie in a slot of
/// the life's `match` (tasks/676). A step that fails with the ring up keeps
/// it, failed; one that fails after the stop is a way out, the MAC reset.
async fn turn<'x, 'e, 'a>(
    on: &mut On<'_, '_, '_, '_>,
    id: Reply<'x>,
    request: service::Turn,
    receiving: Receiving<'e, 'a>,
    kept: &mut Kept<'_, '_, '_>,
) -> Stepped<'x, 'e, 'a> {
    let Some(sender) = kept.sender else {
        let inbox = answer(id, || service::Turned::Refused(Refusal::NoSender));
        return Ok((receiving, inbox));
    };
    match kept.window(sender, request.millis, None).await {
        Ok(before) => kept.before = before.to_service(),
        Err(failure) => {
            return Ok((
                Receiving {
                    steps: Steps::Failed,
                    ..receiving
                },
                turn_failed(id, failure),
            ));
        }
    }
    let Receiving { ring, sensor, .. } = receiving;
    // T1 to T4.
    let began = EmbassyClock.now();
    let RingDown {
        mac,
        ring,
        keeper,
        given_back,
    } = stop_ring(on, ring, kept).await;
    if let Err(failure) = given_back {
        return Err(last(mac, ring, End::Failed(turn_failed(id, failure))));
    }
    let turning = Turning {
        id,
        sender,
        millis: request.millis,
        keeper,
        stopped: micros_since(began),
        handles: ring.parts.ring.len() + kept.spares(),
        ring,
    };
    // RF closed and woken, with the tracking pass when one is due, or a power
    // turn, when the turn's kind asks for it. The turn's first temperature
    // read tells its DAC, after the wake where the turn has one.
    let dac = FirstDac::default();
    let timer = kept.timer;
    let turned = match request.kind {
        service::TurnKind::PowerTurn => {
            let began = timer.now();
            let closed = match rf_open(on.over(), (POWER_TURN, 1)) {
                Ok(open) => open.close(&sensor).map(|_| ()).map_err(|_| (POWER_TURN, 0)),
                Err(failure) => Err(failure),
            };
            if let Err(failure) = closed {
                return Err(turning_failed(mac, turning, failure));
            }
            // The override's release after `phy_close_rf`: the sensor's
            // owner's.
            let sensor = sensor.switch_off();
            let close_micros = crate::radio::micros_between(began, timer.now());
            return Err((
                mac.into(),
                Left::PowerTurn(PowerTurn {
                    turning,
                    sensor,
                    close_micros,
                    began: timer.now(),
                }),
            ));
        }
        service::TurnKind::Restart => Ok((sensor, service::TurnedRf::Kept, None)),
        service::TurnKind::CloseAndWake => {
            match apart!(close_and_wake(on.over(), sensor, timer, &mut kept.record)) {
                Ok((powered, close_micros, wake_micros)) => {
                    track_if_due(on.over(), &powered, timer, &dac).map(|pass| {
                        (
                            powered,
                            service::TurnedRf::ClosedAndWoken {
                                close_micros,
                                wake_micros,
                            },
                            pass,
                        )
                    })
                }
                Err(failure) => Err(failure),
            }
        }
        service::TurnKind::CloseWakeAndTrack(threshold) => {
            match apart!(close_and_wake(on.over(), sensor, timer, &mut kept.record)) {
                Ok((powered, close_micros, wake_micros)) => {
                    track_now(on.over(), &powered, timer, &dac, threshold).map(
                        |(track_micros, conversions, pass)| {
                            (
                                powered,
                                service::TurnedRf::Tracked {
                                    close_micros,
                                    wake_micros,
                                    track_micros,
                                    conversions,
                                },
                                Some(pass),
                            )
                        },
                    )
                }
                Err(failure) => Err(failure),
            }
        }
    };
    match turned {
        Ok((sensor, rf, pass)) => {
            let with = TurnedWith {
                sensor,
                rf,
                pass,
                dac,
            };
            turned_up(on, mac, turning, with, kept).await
        }
        Err(failure) => Err(turning_failed(mac, turning, failure)),
    }
}

/// The second half of a power turn, in the life of Wi-Fi after its
/// power-down: the words read, RF woken with its registration kept, the
/// tracking pass when due, the MAC's first reset, and the turn's end.
async fn powered_again<'x, 'e, 'a>(
    on: &mut On<'_, '_, '_, '_>,
    mac: UnresetMac,
    turn: PowerTurn<'x, 'e, 'a>,
    kept: &mut Kept<'_, '_, '_>,
) -> Stepped<'x, 'e, 'a> {
    let PowerTurn {
        turning,
        sensor,
        close_micros,
        began,
    } = turn;
    let timer = kept.timer;
    power_words_into(
        &mut kept.record.last_up,
        on.over().radio(),
        sensor.observe_power_word(),
    );
    kept.record.keep_first();
    let power_micros = crate::radio::micros_between(began, timer.now());
    let began = timer.now();
    // The override's acquire at `phy_wakeup_init`, before the wake.
    let sensor = sensor.power_on(|| settle_sar_reset(timer));
    let dac = FirstDac::default();
    let woken = match rf_closed(on.over(), (POWER_TURN, 7)) {
        Ok(closed) => apart!(closed.wake())
            .map(|_| ())
            .map_err(|_| (POWER_TURN, 8)),
        Err(failure) => Err(failure),
    };
    let wake_micros = crate::radio::micros_between(began, timer.now());
    let tracked = match woken {
        Ok(()) => track_if_due(on.over(), &sensor, timer, &dac),
        Err(failure) => Err(failure),
    };
    match tracked {
        Ok(pass) => {
            let mac = on.first_reset(mac, crate::radio::WIDTH);
            let with = TurnedWith {
                sensor,
                rf: service::TurnedRf::PowerTurned {
                    close_micros,
                    power_micros,
                    wake_micros,
                },
                pass,
                dac,
            };
            turned_up(on, mac, turning, with, kept).await
        }
        Err(failure) => Err(turning_failed(mac, turning, failure)),
    }
}

/// What a turn did between its stop and its cold start.
struct TurnedWith<'a> {
    /// The sensor, powered.
    sensor: PoweredTemperature<'a>,
    rf: service::TurnedRf,
    /// The tracking pass the turn ran, when it ran one.
    pass: Option<service::TrackingPass>,
    /// The DAC the turn's first temperature read found.
    dac: FirstDac,
}

/// A turn's end, RF open and the MAC reset: the cold start, the window after
/// it and the answer.
async fn turned_up<'x, 'e, 'a>(
    on: &mut On<'_, '_, '_, '_>,
    mac: ResetMac,
    turning: Turning<'x, 'e>,
    with: TurnedWith<'a>,
    kept: &mut Kept<'_, '_, '_>,
) -> Stepped<'x, 'e, 'a> {
    let Turning {
        id,
        ring,
        sender,
        millis,
        keeper,
        stopped,
        handles,
    } = turning;
    let TurnedWith {
        sensor,
        rf,
        pass,
        dac,
    } = with;
    // The turn's pass, answered by `LastPass`: the turn's own
    // answer has no room left in a frame.
    kept.last_pass = pass;
    // T5: the next start from the cold preparation.
    let began = EmbassyClock.now();
    let (open, channel_micros) = match open_ring(on, mac, ring, kept, &sensor, &dac).await {
        Ok(open) => open,
        Err((mac, ring, failure)) => {
            return Err(last(mac, ring, End::Failed(turn_failed(id, failure))));
        }
    };
    // The PHY's record after the turn's cold start.
    let record = phy_record_of(on.over().state().record());
    let ring = start_ring(open, kept);
    let start_micros = micros_since(began);
    let after = match kept.window(sender, millis, None).await {
        Ok(after) => after,
        Err(failure) => {
            return Ok((
                Receiving {
                    ring,
                    sensor,
                    steps: Steps::Failed,
                },
                turn_failed(id, failure),
            ));
        }
    };
    let inbox = answer(id, || service::Turned::Turned {
        before: kept.before,
        after: after.to_service(),
        handles: u8::try_from(handles).unwrap_or(u8::MAX),
        stop_micros: stopped,
        keeper,
        rf,
        start_micros,
        channel_micros,
        temperature_dac: dac.get(),
        record,
    });
    Ok((
        Receiving {
            ring,
            sensor,
            steps: Steps::Open,
        },
        inbox,
    ))
}

/// Whether a step failed while the ring was up.
#[derive(Clone, Copy)]
enum Steps {
    Open,
    /// A step failed: only the counters, the snapshots and the stop answer
    /// until the next boot.
    Failed,
}
