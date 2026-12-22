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
    Brought, Failure, FirstDac, Phy, Placed, Radio, RadioTimer, SessionParts, TaskTimer, apart,
    begin, bring_up, phase, phy_record_of, place, prepare, rf_open, stop_after_edge, track_if_due,
};
use crate::restore::Restore as _;
use crate::usb;
use core::mem::MaybeUninit;
use oer_hil_services_radio_pair::{self as service, ReceiverCommand, ReceiverRequest, Refusal};
use oer_portable_clock::{Clock, Timer};
use oer_portable_diagnostics::{Name, name};
use oer_portable_embassy_time::EmbassyClock;
use oer_portable_hand_over::{AffineSpscQueue, Latch};
use oer_portable_memory::arena::{Arena, Handle};
use oer_portable_receive_keeper as keeper;
use oer_portable_settle::SettleCounter as _;
use oer_portable_time::{Duration, Instant};
use oer_protocols_ieee80211_wire::channel::Ghz2_4Channel;
use oer_soc_espressif_esp32s31_drivers_watchdog::{
    ArmedRtcWatchdog, RTC_WATCHDOG_FEED_PERIOD, feed_every,
};
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::{
    PoweredTemperature, SAR_I2C_RESET_SETTLE, TemperatureDevice,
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
        client::{WifiClocked, WifiClocksOn},
        dma::{
            receive::{RxDescriptors, RxRing, RxRingParts, RxTable},
            space::ChipDma,
        },
        init::MacColdStartConfig,
        registers::{MacInterruptSeen, MacInterruptSeenSet, WifiRxDmaRegisters},
        tx_queue::TxQueues,
    },
    system::owner::{MacInterruptEventRegisters, MacPowerInterruptRegisters, RadioAccess},
    system::root::Root,
};
use oer_soc_espressif_esp32s31_platform_board as board;
use oer_soc_espressif_esp32s31_platform_runtime::Esp32s31;
use oer_soc_espressif_esp32s31_radio_phy::{PhyObserver, PhyTemperatureOutcome, Rf};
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
    oer_soc_espressif_esp32s31_radio_ieee80211_port::MacRaise<
        KeeperTask,
        WifiIrq,
        RadioTask,
        oer_soc_espressif_esp32s31_hal::system::platform::LinePend<'static, 0, 20>,
    >,
>;
/// What the MAC handler raised, as the window takes it.
pub type MacSeen = oer_soc_espressif_esp32s31_radio_ieee80211_port::MacSeen;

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

impl oer_soc_espressif_esp32s31_radio_ieee80211_port::MacEvents for Causes<'_> {
    type Raw =
        <MacInterruptEventRegisters as oer_soc_espressif_esp32s31_radio_ieee80211_port::MacEvents>::Raw;
    type Status =
        <MacInterruptEventRegisters as oer_soc_espressif_esp32s31_radio_ieee80211_port::MacEvents>::Status;

    fn raw(&self) -> Self::Raw {
        oer_soc_espressif_esp32s31_radio_ieee80211_port::MacEvents::raw(&*self.events)
    }

    fn status(&self) -> Self::Status {
        use core::sync::atomic::Ordering::Relaxed;
        let status =
            oer_soc_espressif_esp32s31_radio_ieee80211_port::MacEvents::status(&*self.events);
        let seen = <MacInterruptEventRegisters as oer_soc_espressif_esp32s31_radio_ieee80211_port::MacEvents>::seen(&status);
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
        <MacInterruptEventRegisters as oer_soc_espressif_esp32s31_radio_ieee80211_port::MacEvents>::fatal_word(raw)
    }

    fn seen(status: &Self::Status) -> MacInterruptSeenSet {
        <MacInterruptEventRegisters as oer_soc_espressif_esp32s31_radio_ieee80211_port::MacEvents>::seen(
            status,
        )
    }

    fn acknowledge_raw(&mut self, raw: Self::Raw) {
        oer_soc_espressif_esp32s31_radio_ieee80211_port::MacEvents::acknowledge_raw(
            self.events,
            raw,
        );
    }

    fn acknowledge_status(&mut self, status: Self::Status) {
        oer_soc_espressif_esp32s31_radio_ieee80211_port::MacEvents::acknowledge_status(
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
    oer_soc_espressif_esp32s31_radio_ieee80211_port::wifi_interrupt(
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
    let (mac_raise, mac_seen) = oer_soc_espressif_esp32s31_radio_ieee80211_port::mac_hand_over(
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
        counts.indications = counts.indications.saturating_add(u32::from(
            receive
                .ends
                .indication
                .take()
                .contains(oer_soc_espressif_esp32s31_radio_ieee80211_port::Indicated::Anomaly),
        ));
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
        held: &'a crate::radio::Held,
        which: service::PowerPoint,
    ) -> Option<&'a pair::PowerReadings> {
        match which {
            service::PowerPoint::BroughtPowered => Some(&held.powered),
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
    use oer_soc_espressif_esp32s31_radio_ieee80211_port::run::{NothingOut, Run};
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

/// What a power turn gives back, RF open again: the turn's times, the
/// clocked client with its block reset, and the words read after the
/// power-down and after the power-up and clocks.
struct PowerTurned<'a> {
    /// The sensor powered again before the wake.
    sensor: PoweredTemperature<'a>,
    rf: service::TurnedRf,
    clocked: WifiClocked,
    reset: oer_soc_espressif_esp32s31_hal::radio::ieee80211::init::MacBlockReset,
    /// The tracking pass the turn ran when one was due.
    pass: Option<service::TrackingPass>,
}

/// A turn of power: RF closed, Wi-Fi's clocks released, coexistence left
/// and Wi-Fi powered down, the words read; Wi-Fi powered up, its clocks and
/// coexistence again, the words read; RF woken with its registration kept,
/// the tracking pass when due, the MAC's first reset.
async fn power_turn<'a>(
    held: &mut crate::radio::Held,
    record: &mut PowerRecord,
    phy: &mut Phy<'_, '_, '_>,
    sensor: PoweredTemperature<'a>,
    running: WifiClocked,
    timer: &RadioTimer<'_>,
    dac: &FirstDac,
) -> Result<PowerTurned<'a>, Failure> {
    let began = timer.now();
    let _closed = rf_open(phy, (POWER_TURN, 1))?
        .close(&sensor)
        .map_err(|_| (POWER_TURN, 0))?;
    // The override's release after `phy_close_rf`: the sensor's owner's.
    let off = sensor.switch_off();
    let close_micros = crate::radio::micros_between(began, timer.now());
    let began = timer.now();
    let (clocked, first) = {
        let radio = phy.radio();
        let powered = running.release_clocks(radio);
        let absent = radio.leave_coex(held.coex.take().ok_or((POWER_TURN, 2))?);
        let cold = powered.power_down(radio, &absent);
        power_words_into(&mut record.last_down, radio, off.observe_power_word());
        let powered = cold.power_up(radio);
        let (clocked, first) = powered.enable_clocks(radio);
        held.coex = Some(radio.enter_coex(absent));
        // The words go to the record here, in this function's frame: the
        // turn's future and its output do not carry them (tasks/676).
        power_words_into(&mut record.last_up, radio, off.observe_power_word());
        record.keep_first();
        (clocked, first)
    };
    let power_micros = crate::radio::micros_between(began, timer.now());
    let began = timer.now();
    // The override's acquire at `phy_wakeup_init`, before the wake.
    let sensor = off.power_on(|| settle_sar_reset(timer));
    let _open = apart!(rf_closed(phy, (POWER_TURN, 7))?.wake()).map_err(|_| (POWER_TURN, 8))?;
    let wake_micros = crate::radio::micros_between(began, timer.now());
    let pass = track_if_due(phy, &sensor, timer, dac)?;
    let reset = phy
        .radio()
        .reset_wifi_mac_block(clocked.clocks_on(), first, crate::radio::WIDTH);
    Ok(PowerTurned {
        sensor,
        rf: service::TurnedRf::PowerTurned {
            close_micros,
            power_micros,
            wake_micros,
        },
        clocked,
        reset,
        pass,
    })
}

/// The view of closed RF, or `failure` when an operation before left RF in
/// another state.
fn rf_closed<'g, 'a, 't>(
    phy: &'g mut Phy<'_, 'a, 't>,
    failure: Failure,
) -> Result<oer_soc_espressif_esp32s31_radio_phy::RfClosed<'g, 'a, RadioTimer<'t>>, Failure> {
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
        ready: oer_soc_espressif_esp32s31_radio_phy::wait::Seen,
    ) {
        let conversions = &mut self.0;
        conversions.most_observations = conversions.most_observations.max(observations);
        if ready == oer_soc_espressif_esp32s31_radio_phy::wait::Seen::NotReady {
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
    oer_soc_espressif_esp32s31_radio_phy::wait::short_settle(timer, SAR_I2C_RESET_SETTLE);
}

/// The cold start's inputs, which every turn's start takes again.
struct Turns<'a> {
    sources: &'a mut crate::radio::Sources,
    mac: MacColdStartConfig,
    channel: Ghz2_4Channel,
}

/// The permit of one command's result: the radio level's task names no
/// part of the HIL agent, only the service's request and answer types as
/// data.
type Reply<'a> = crate::radio::Done<'a, Outcome>;

/// Gives a command's result through its permit.
///
/// The body is made by `body` inside this function's own frame, never
/// inlined into its caller's: a command's answer and the outcome around it
/// lie here, once, not in a slot of each arm of the caller's `match`
/// (tasks/676).
#[inline(never)]
fn answer<B: Into<Answer>>(done: Reply<'_>, body: impl FnOnce() -> B) {
    done.answer(Outcome::Answer(body().into()));
}

/// Answer `request` with its endpoint's refusal. The registration's waits
/// are never refused: `book` answers them.
fn refuse(
    identity: Reply<'_>,
    request: ReceiverCommand,
    refusal: Refusal,
    book: &crate::radio::WaitBook,
) {
    match request {
        ReceiverCommand::RegistrationWaits(_) => answer(identity, || book.registration()),
        ReceiverCommand::PhySearches(_) => answer(identity, || service::Searches::Refused(refusal)),
        ReceiverCommand::SnapshotUp(_) => {
            answer(identity, || service::SnapshotPage::Refused(refusal));
        }
        ReceiverCommand::BringUp(_) => answer(identity, || service::BroughtUp::Refused(refusal)),
        ReceiverCommand::ReceiveCounters(_) => {
            answer(identity, || service::Counters::Refused(refusal));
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
            answer(identity, || service::LevelRestarted::Refused(refusal));
        }
        ReceiverCommand::PowerWords(_) => {
            answer(identity, || service::SnapshotPage::Refused(refusal));
        }
        ReceiverCommand::RestoreFields(_) => {
            answer(identity, || service::RestoreTable::Refused(refusal));
        }
        ReceiverCommand::Move(_) => answer(identity, || service::Moved::Refused(refusal)),
        ReceiverCommand::ResetWords(_) => {
            answer(identity, || service::ResetWordsRead::Refused(refusal));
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
    mut inbox: RadioWork,
    book: &crate::radio::WaitBook,
) -> Result<core::convert::Infallible, Ended> {
    loop {
        let (request, identity) = inbox.next().await;
        refuse(identity, request, Refusal::Down, book);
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
            Err(Down) => return down(inbox, &book).await.map(|never| match never {}),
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
        coex,
        mac_irq,
        seed,
        station,
        ap,
    } = rest;
    SessionParts {
        radio: oer_soc_espressif_esp32s31_hal::system::root::RadioHardware::reunite(
            radio,
            oer_soc_espressif_esp32s31_hal::system::root::ProtocolPartitions {
                wifi,
                wifi_coex: coex,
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

/// One registration's life: the bring-up, the ring and the steps the host
/// asks for, until a stop or a take-down.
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
    let hart = own.hart();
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
                _ => answer(id, || service::SnapshotPage::Refused(Refusal::NoSuchPage)),
            },
            ReceiverCommand::RestoreFields(_) => answer(id, || fields.table()),
            other => refuse(id, other, Refusal::NotUp, timer.tally()),
        }
    };
    let Resting {
        rest,
        table,
        arena,
        handles,
        place,
        mut seen,
        mut receive,
        keeper: at_rest,
    } = resting;
    let (ap, seed) = (rest.ap, rest.seed);
    let mut held = crate::radio::Held::new();
    // The temperature sensor and the SAR's analog I2C powered before the
    // registration, as ESP-IDF's override powers them at the vendor's
    // `phy_tsens_read_init`, and lent powered to the PHY's operations.
    let powered = sensor.power_on_for_registration(|| settle_sar_reset(timer));
    let up = async {
        let brought = apart!(bring_up(
            timer, phy_place, &powered, rest, fields, &mut held
        ))?;
        let Brought {
            mut phy,
            register_polls,
            register_micros,
            channel_micros,
            temperature_dac,
            mut clocked,
            first,
            mut walker,
            mut sources,
            mac,
            channel,
            mac_irq,
            station,
        } = brought;
        let reset =
            phy.radio()
                .reset_wifi_mac_block(clocked.clocks_on(), first, crate::radio::WIDTH);
        let first_words = taken_back(&clocked.taken_back_words());
        // The preparation's channel is the bring-up's second; its time and
        // DAC are not reported.
        let dac = crate::radio::FirstDac::default();
        let (prepared, _channel_micros) = apart!(prepare(
            &mut clocked,
            &mut phy,
            &mut walker,
            &mut sources,
            reset,
            mac,
            channel,
            timer,
            &powered,
            &dac,
        ))?;
        let parts = RxRingParts {
            table,
            walker,
            arena,
            ring: handles,
        };
        let (run, ring, enabled, queues) = begin::<_, BYTES, RING, RING_LONGEST>(
            clocked,
            oer_soc_espressif_esp32s31_radio_ieee80211_port::Masked::take(power_irq),
            prepared,
            place,
            parts,
        );
        Ok((
            (
                phy,
                register_micros,
                register_polls,
                channel_micros,
                temperature_dac,
            ),
            run,
            ring,
            enabled,
            queues,
            sources,
            mac,
            channel,
            mac_irq,
            station,
            first_words,
        ))
    };
    let (
        (mut phy, register_micros, register_polls, channel_micros, temperature_dac),
        run,
        ring,
        enabled,
        queues,
        mut sources,
        mac,
        channel,
        mut mac_irq,
        station,
        first_words,
    ) = match up.await {
        Ok(up) => up,
        Err((phase, index)) => {
            answer(bring, || {
                service::BroughtUp::Failed(service::Failure { phase, index })
            });
            return Err(Down);
        }
    };
    answer(bring, || service::BroughtUp::Up {
        station,
        ap,
        register_micros,
        register_polls,
        channel_micros,
        temperature_dac,
        record: phy_record_of(phy.state().record()),
    });
    let mut up = pair::Readings::new();
    pair::up(&mut up, reset, &mut phy, &powered);
    // The port's start: the keeper started with the published ring, then
    // the MAC bank's mask published.
    let running = receive.start(
        at_rest,
        crate::receive::Stamped::new(
            oer_soc_espressif_esp32s31_radio_ieee80211_port::HalRing::new(ring, cycles),
        ),
        enabled,
        oer_soc_espressif_esp32s31_radio_ieee80211_port::Masked::take(&mut mac_irq),
        oer_soc_espressif_esp32s31_hal::radio::ieee80211::init::MAC_STATION_INTERRUPT_MASK,
        hart,
    );
    let mut turns = Turns {
        sources: &mut sources,
        mac,
        channel,
    };
    let mut sender = None;
    let mut record = PowerRecord::default();
    // The last turn's tracking pass: absent when it ran none.
    let mut last_pass: Option<service::TrackingPass> = None;
    // The words `hal_deinit` takes back: after the first reset, and around the
    // last turn's stop.
    let mut reset_words: (service::TakenBack, Option<StopWords>) = (first_words, None);
    // The last window's marks, written by the window where they are kept.
    let mut marks = AirMarks::default();
    let mut receiving = Receiving::Up {
        running,
        run,
        phy,
        sensor: powered,
        queues,
        steps: Steps::Open,
    };
    loop {
        let (request, id) = inbox.next().await;
        // Taken: the command is this task's.
        let taken = cycles.sample();
        match request {
            ReceiverCommand::LevelWait(_) => {
                answer(id, || service::LevelWaited::Refused(Refusal::AlreadyUp));
            }
            ReceiverCommand::LevelRestart(_) => {
                answer(id, || service::LevelRestarted::Refused(Refusal::AlreadyUp));
            }
            ReceiverCommand::HandOver(_) => {
                // A command that does no work: its answer is the two marks.
                let answering = cycles.sample();
                id.answer(Outcome::Marks(Marks { taken, answering }));
            }
            ReceiverCommand::SnapshotUp(request) => answer(id, || pair::page(&up, request.page)),
            ReceiverCommand::RegistrationWaits(_) => answer(id, || timer.tally().registration()),
            ReceiverCommand::PhySearches(_) => answer(id, || match &receiving {
                Receiving::Up { phy, .. } => crate::radio::searches_of(phy.state().record()),
                Receiving::Stopped { .. } => service::Searches::Refused(Refusal::Down),
            }),
            ReceiverCommand::RestoreFields(_) => answer(id, || fields.table()),
            ReceiverCommand::PowerWords(request) => match record.at(&held, request.which) {
                Some(words) => answer(id, || pair::page(words, request.page)),
                None => answer(id, || service::SnapshotPage::Refused(Refusal::NoSuchPage)),
            },
            ReceiverCommand::BringUp(_) => {
                answer(id, || service::BroughtUp::Refused(Refusal::AlreadyUp));
            }
            ReceiverCommand::ReceiveCounters(_) => {
                // The ring's state is its keeper's to read: asked, and its one
                // answer awaited.
                let (state, words) = match receiving {
                    Receiving::Up {
                        running,
                        run,
                        phy,
                        sensor,
                        queues,
                        steps,
                    } => {
                        let (words, running) = receive.report(running, own.hart(), own).await;
                        (
                            Receiving::Up {
                                running,
                                run,
                                phy,
                                sensor,
                                queues,
                                steps,
                            },
                            Some(words),
                        )
                    }
                    Receiving::Stopped { mac } => (Receiving::Stopped { mac }, None),
                };
                receiving = state;
                let ring = words.map(|words| {
                    let (standing, controls, seats) = crate::receive::ring_report(words);
                    pair::ring_state(standing, controls, seats)
                });
                let readings = match &receiving {
                    Receiving::Up { run, .. } => Some(run.readings()),
                    Receiving::Stopped { mac } => mac.as_ref().map(|(access, _)| access),
                };
                match readings {
                    Some(access) => answer(id, || pair::counters(access, ring)),
                    None => answer(id, || service::Counters::Refused(Refusal::Down)),
                }
            }
            ReceiverCommand::Stop(_) => {
                let (Receiving::Up {
                    running,
                    run,
                    mut phy,
                    sensor,
                    queues,
                    ..
                },) = (receiving,)
                else {
                    answer(id, || service::Stopped::Refused(Refusal::Down));
                    return Err(Down);
                };
                let began = EmbassyClock.now();
                let stopped = receive.stop(running, hart).await;
                let gone = stop_after_edge(
                    phy.radio(),
                    run,
                    &stopped.bank,
                    stopped.ring.into_ring(),
                    stopped.edge,
                    cycles,
                );
                // No chain is on a transmit queue of the receiver: the
                // reset's transmit part takes the four idle rights back.
                gone.transmit.retire(queues);
                // The PHY is taken down after the MAC's stop, the sensor
                // switched off after it.
                drop(phy);
                drop(sensor);
                answer(id, || service::Stopped::Stopped {
                    micros: micros_since(began),
                    keeper: Some(crate::receive::record_of(&stopped.record, stopped.outcome)),
                });
                return Err(Down);
            }
            ReceiverCommand::WarmReset(request) => {
                let Receiving::Up { .. } = &receiving else {
                    answer(id, || service::Resetting::Refused(Refusal::Down));
                    continue;
                };
                answer(id, || service::Resetting::Resetting);
                // The answer leaves the console before the reset.
                wait_micros(timer, 20_000).await;
                warm_reset(request.kind);
            }
            ReceiverCommand::TakeDown(request) => {
                let (Receiving::Up {
                    running,
                    run,
                    mut phy,
                    sensor: sensor_on,
                    queues,
                    ..
                },) = (receiving,)
                else {
                    answer(id, || service::TakenDown::Refused(Refusal::Down));
                    return Err(Down);
                };
                // The ring stopped, Wi-Fi made cold and coexistence left by
                // hand, so the PHY's take-down is the last of the radio.
                let crate::receive::Stopped {
                    bank,
                    at,
                    ring,
                    edge,
                    record: keeper_record,
                    outcome: keeper_outcome,
                } = receive.stop(running, hart).await;
                // What the keeper sent down before its end, given back up.
                if crate::receive::give_back_down(&receive).is_err() {
                    answer(id, || {
                        service::TakenDown::Failed(service::Failure {
                            phase: TAKE_DOWN,
                            index: 1,
                        })
                    });
                    return Err(Down);
                }
                let crate::radio::Stopped {
                    access,
                    clocks,
                    reset: _,
                    transmit,
                    parts,
                    place,
                    power,
                } = stop_after_edge(phy.radio(), run, &bank, ring.into_ring(), edge, cycles);
                // Both banks' guards end: their enable words are free again.
                drop((bank, power));
                // No chain is on a transmit queue of the receiver.
                transmit.retire(queues);
                let domain = phy.radio();
                let powered = WifiClocked::from_running(access, clocks).release_clocks(domain);
                let Some(coexisting) = held.coex.take() else {
                    answer(id, || {
                        service::TakenDown::Failed(service::Failure {
                            phase: TAKE_DOWN,
                            index: 0,
                        })
                    });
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
                let taken = take_down(phy, sensor_on, request.kind, cycles);
                // A registration let go is made here, the guard gone.
                let taken = match taken {
                    Taken::Registration { polls } => {
                        let (ended, taken, began) = {
                            // Powered for the registration as a bring-up's,
                            // switched off at this scope's end, after the
                            // registration's future.
                            let powered =
                                sensor.power_on_for_registration(|| settle_sar_reset(timer));
                            let register =
                                core::pin::pin!(crate::radio::register(phy_place, &powered));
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
                taken_down_words_into(taken_down, phy_place.radio(), sensor.observe_power_word());
                fields.taken_down(phy_place);
                let record = phy_place.radio().last_phy_take_down().map(record_of);
                answer(id, || service::TakenDown::Down {
                    record,
                    cycles: taken_cycles,
                    polls,
                    finished,
                    keeper: crate::receive::record_of(&keeper_record, keeper_outcome),
                });
                return Ok(Lived::Rested(Rested {
                    resting: Resting {
                        rest: crate::radio::Rest {
                            wifi,
                            coex: absent,
                            mac_irq,
                            seed,
                            station,
                            ap,
                        },
                        table,
                        arena,
                        handles,
                        place,
                        seen,
                        receive,
                        keeper: at,
                    },
                }));
            }
            ReceiverCommand::Marks(request) => answer(id, || marks.page(request.page)),
            ReceiverCommand::Move(_) => {
                let moved = match &mut receiving {
                    Receiving::Up {
                        run,
                        phy,
                        sensor,
                        queues,
                        ..
                    } => match moved(run, phy, sensor, queues, turns.channel, timer, cycles) {
                        Ok(moved) => moved,
                        Err((phase, index)) => {
                            service::Moved::Failed(service::Failure { phase, index })
                        }
                    },
                    Receiving::Stopped { .. } => service::Moved::Refused(Refusal::Down),
                };
                answer(id, || moved);
            }
            ReceiverCommand::ResetWords(_) => answer(id, || match reset_words {
                (first, Some((running, reset))) => service::ResetWordsRead::Read {
                    first,
                    running,
                    reset,
                },
                (_, None) => service::ResetWordsRead::NoTurn,
            }),
            ReceiverCommand::LastPass(_) => answer(id, || match last_pass {
                Some(pass) => service::LastPassed::Passed(pass),
                None => service::LastPassed::NoPass,
            }),
            ReceiverCommand::Turn(request) => {
                let places = TurnPlaces {
                    turns: &mut turns,
                    receive: &mut receive,
                    arena,
                    seen: &mut seen,
                    station,
                    own,
                    timer,
                    cycles,
                    held: &mut held,
                    record: &mut record,
                    last_pass: &mut last_pass,
                    stop_words: &mut reset_words.1,
                };
                receiving = apart!(turn(places, id, request, sender, receiving));
            }
            other => {
                // The other steps run only while the ring is up and no step
                // failed.
                match &receiving {
                    Receiving::Up {
                        steps: Steps::Open, ..
                    } => {}
                    Receiving::Up { .. } => {
                        refuse(id, other, Refusal::StepFailed, timer.tally());
                        continue;
                    }
                    Receiving::Stopped { .. } => {
                        refuse(id, other, Refusal::Down, timer.tally());
                        continue;
                    }
                };
                match other {
                    ReceiverCommand::Expect(expect) => {
                        sender = Some(expect.sender);
                        answer(id, || service::Expecting::Expecting);
                    }
                    ReceiverCommand::Window(request) => {
                        let Some(sender) = sender else {
                            answer(id, || service::Windowed::Refused(Refusal::NoSender));
                            continue;
                        };
                        let mut record = ChainRecord {
                            cases: [ChainCase::default(); CASES.len()],
                        };
                        let mut service = Service {
                            receive: &mut receive,
                            arena,
                            seen: &mut seen,
                            station,
                            sender,
                            own,
                        };
                        let chains = match request.record {
                            service::Record::Chains => Some(&mut record),
                            service::Record::Counts => None,
                        };
                        marks.clear();
                        match window(
                            &mut service,
                            request.millis,
                            chains,
                            Some(&mut marks),
                            timer,
                        )
                        .await
                        {
                            Ok(counts) => answer(id, || service::Windowed::Counted {
                                counts: counts.to_service(),
                                signal: counts.signal,
                                // The spares up the keeper's queue.
                                spares: u8::try_from(
                                    SPARES.saturating_sub(receive.ends.spares.free_capacity()),
                                )
                                .unwrap_or(u8::MAX),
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
                                answer(id, || {
                                    service::Windowed::Failed(service::Failure { phase, index })
                                });
                                if let Receiving::Up { steps, .. } = &mut receiving {
                                    *steps = Steps::Failed;
                                }
                            }
                        }
                    }
                    ReceiverCommand::Agreement(request) => {
                        let agreed = match (sender, &mut receiving) {
                            (Some(sender), Receiving::Up { run, .. }) => {
                                agreement(run.access(), sender, request)
                            }
                            (None, _) => service::Agreed::Refused(Refusal::NoSender),
                            (_, Receiving::Stopped { .. }) => {
                                service::Agreed::Refused(Refusal::Down)
                            }
                        };
                        answer(id, || agreed);
                    }
                    ReceiverCommand::Stall(request) => {
                        // The spares withheld: no window takes the keeper's
                        // units or gives its spares back, so the ring fills.
                        wait_micros(timer, u64::from(request.millis) * 1_000).await;
                        let (state, words) = match receiving {
                            Receiving::Up {
                                running,
                                run,
                                phy,
                                sensor,
                                queues,
                                steps,
                            } => {
                                let (words, running) =
                                    receive.report(running, own.hart(), own).await;
                                (
                                    Receiving::Up {
                                        running,
                                        run,
                                        phy,
                                        sensor,
                                        queues,
                                        steps,
                                    },
                                    Some(words),
                                )
                            }
                            Receiving::Stopped { mac } => (Receiving::Stopped { mac }, None),
                        };
                        receiving = state;
                        match words {
                            Some(words) => {
                                let (standing, _, _) = crate::receive::ring_report(words);
                                answer(id, || {
                                    service::Stood::Standing(pair::standing_of(standing))
                                });
                            }
                            None => answer(id, || service::Stood::Refused(Refusal::Down)),
                        }
                    }
                    // Answered above.
                    ReceiverCommand::SnapshotUp(_)
                    | ReceiverCommand::RegistrationWaits(_)
                    | ReceiverCommand::PhySearches(_)
                    | ReceiverCommand::BringUp(_)
                    | ReceiverCommand::ReceiveCounters(_)
                    | ReceiverCommand::Stop(_)
                    | ReceiverCommand::Turn(_)
                    | ReceiverCommand::HandOver(_)
                    | ReceiverCommand::PowerWords(_)
                    | ReceiverCommand::TakeDown(_)
                    | ReceiverCommand::WarmReset(_)
                    | ReceiverCommand::LevelWait(_)
                    | ReceiverCommand::LevelRestart(_)
                    | ReceiverCommand::RestoreFields(_)
                    | ReceiverCommand::LastPass(_)
                    | ReceiverCommand::Move(_)
                    | ReceiverCommand::ResetWords(_)
                    | ReceiverCommand::Marks(_) => {}
                }
            }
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

/// What a turn works with besides its request: the registered task's
/// places, lent for the turn.
struct TurnPlaces<'a, 't, 'x> {
    turns: &'x mut Turns<'a>,
    receive: &'x mut crate::receive::Receive,
    arena: Arena<RingRx, BYTES>,
    seen: &'x mut MacSeen,
    station: [u8; 6],
    own: &'a oer_soc_espressif_family_platform_executor::OwnLevel,
    timer: &'a RadioTimer<'t>,
    cycles: oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
    held: &'x mut crate::radio::Held,
    record: &'x mut PowerRecord,
    last_pass: &'x mut Option<service::TrackingPass>,
    stop_words: &'x mut Option<StopWords>,
}

/// One `Turn` command, answered: its own future, polled in a frame of its
/// own ([`crate::radio::apart`]), so that its temporaries do not lie in a
/// slot of the registered task's `match` (tasks/676). It is given the
/// ring's state and gives back the state the turn leaves.
async fn turn<'h, 'q, 'p, 'e>(
    places: TurnPlaces<'_, '_, '_>,
    id: Reply<'_>,
    request: service::Turn,
    sender: Option<[u8; 6]>,
    receiving: Receiving<'h, 'q, 'p, 'e>,
) -> Receiving<'h, 'q, 'p, 'e> {
    let TurnPlaces {
        turns,
        receive,
        arena,
        seen,
        station,
        own,
        timer,
        cycles,
        held,
        record,
        last_pass,
        stop_words,
    } = places;
    let hart = own.hart();
    let Some(sender) = sender else {
        answer(id, || service::Turned::Refused(Refusal::NoSender));
        return receiving;
    };
    let (running, run, mut phy, mut sensor, queues) = match receiving {
        Receiving::Up {
            running,
            run,
            phy,
            sensor,
            queues,
            steps: Steps::Open,
        } => (running, run, phy, sensor, queues),
        held => {
            let refusal = match held {
                Receiving::Up { .. } => Refusal::StepFailed,
                Receiving::Stopped { .. } => Refusal::Down,
            };
            answer(id, || service::Turned::Refused(refusal));
            return held;
        }
    };
    // A step that fails with the ring up keeps it, failed; one
    // that fails after the stop leaves the radio stopped.
    macro_rules! failed {
        ($state:expr, $phase:expr, $index:expr) => {{
            answer(id, || {
                service::Turned::Failed(service::Failure {
                    phase: $phase,
                    index: $index,
                })
            });
            return $state;
        }};
    }
    let before = {
        let mut service = Service {
            receive: &mut *receive,
            arena,
            seen: &mut *seen,
            station,
            sender,
            own,
        };
        window(&mut service, request.millis, None, None, timer).await
    };
    let before = match before {
        Ok(before) => before,
        Err((phase, index)) => failed!(
            Receiving::Up {
                running,
                run,
                phy,
                sensor,
                queues,
                steps: Steps::Failed,
            },
            phase,
            index
        ),
    };
    // T1 to T4.
    let began = EmbassyClock.now();
    let crate::receive::Stopped {
        bank,
        at,
        ring,
        edge,
        record: keeper_record,
        outcome: keeper_outcome,
    } = receive.stop(running, hart).await;
    let crate::radio::Stopped {
        access,
        clocks,
        reset,
        transmit,
        parts,
        place,
        power,
    } = {
        let running = taken_back(&run.readings().taken_back_words());
        let stopped = stop_after_edge(phy.radio(), run, &bank, ring.into_ring(), edge, cycles);
        *stop_words = Some((running, taken_back(&stopped.access.taken_back_words())));
        stopped
    };
    // No chain is on a transmit queue of the receiver.
    transmit.retire(queues);
    // What the keeper sent down before its end, given back up.
    if crate::receive::give_back_down(receive).is_err() {
        failed!(
            Receiving::Stopped {
                mac: Some((access, clocks))
            },
            phase::RING,
            0x41
        )
    }
    let stopped = micros_since(began);
    // The ring's handles and the spares up the keeper's queue,
    // every unit down given back up by the stop.
    let handles = parts.ring.len() + SPARES.saturating_sub(receive.ends.spares.free_capacity());
    // A power turn, or RF closed and woken, with the tracking pass
    // when one is due, when the turn's kind asks for it. The
    // turn's first temperature read tells its DAC, after the
    // wake where the turn has one.
    let dac = FirstDac::default();
    let (rf, mut clocked, reset, pass) = if request.kind == service::TurnKind::PowerTurn {
        match apart!(power_turn(
            &mut *held,
            &mut *record,
            &mut phy,
            sensor,
            WifiClocked::from_running(access, clocks),
            timer,
            &dac
        )) {
            Ok(turned) => {
                // The stop's reset is spent by the turn's own.
                let _stop_reset = reset;
                sensor = turned.sensor;
                (turned.rf, turned.clocked, turned.reset, turned.pass)
            }
            Err((phase, index)) => failed!(Receiving::Stopped { mac: None }, phase, index),
        }
    } else {
        let rf = match request.kind {
            // A power turn is the branch below.
            service::TurnKind::PowerTurn => Err((POWER_TURN, 0x7f)),
            service::TurnKind::Restart => Ok((sensor, service::TurnedRf::Kept, None)),
            service::TurnKind::CloseAndWake => {
                match apart!(close_and_wake(&mut phy, sensor, timer, &mut *record)) {
                    Ok((powered, close_micros, wake_micros)) => {
                        track_if_due(&mut phy, &powered, timer, &dac).map(|pass| {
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
                match apart!(close_and_wake(&mut phy, sensor, timer, &mut *record)) {
                    Ok((powered, close_micros, wake_micros)) => track_now(
                        &mut phy, &powered, timer, &dac, threshold,
                    )
                    .map(|(track_micros, conversions, pass)| {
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
                    }),
                    Err(failure) => Err(failure),
                }
            }
        };
        let (rf, clocked, reset, pass) = match rf {
            Ok((powered, rf, pass)) => {
                sensor = powered;
                (rf, WifiClocked::from_running(access, clocks), reset, pass)
            }
            Err((phase, index)) => {
                failed!(
                    Receiving::Stopped {
                        mac: Some((access, clocks))
                    },
                    phase,
                    index
                )
            }
        };
        (rf, clocked, reset, pass)
    };
    // The turn's pass, answered by `LastPass`: the turn's own
    // answer has no room left in a frame.
    *last_pass = pass;
    // T5: the next start from the cold preparation.
    let began = EmbassyClock.now();
    let mut walker = parts.walker;
    let prepared = apart!(prepare(
        &mut clocked,
        &mut phy,
        &mut walker,
        turns.sources,
        reset,
        turns.mac,
        turns.channel,
        timer,
        &sensor,
        &dac,
    ));
    let (prepared, channel_micros) = match prepared {
        Ok(prepared) => prepared,
        Err((phase, index)) => {
            failed!(
                Receiving::Stopped {
                    mac: Some(clocked.into_running())
                },
                phase,
                index
            )
        }
    };
    // The PHY's record after the turn's cold start.
    let phy_record = phy_record_of(phy.state().record());
    let parts = Parts { walker, ..parts };
    let (run, ring, enabled, queues) =
        begin::<_, BYTES, RING, RING_LONGEST>(clocked, power, prepared, place, parts);
    let running = receive.start(
        at,
        crate::receive::Stamped::new(
            oer_soc_espressif_esp32s31_radio_ieee80211_port::HalRing::new(ring, cycles),
        ),
        enabled,
        bank,
        oer_soc_espressif_esp32s31_hal::radio::ieee80211::init::MAC_STATION_INTERRUPT_MASK,
        hart,
    );
    let started = micros_since(began);
    let after = {
        let mut service = Service {
            receive: &mut *receive,
            arena,
            seen: &mut *seen,
            station,
            sender,
            own,
        };
        window(&mut service, request.millis, None, None, timer).await
    };
    let after = match after {
        Ok(after) => after,
        Err((phase, index)) => failed!(
            Receiving::Up {
                running,
                run,
                phy,
                sensor,
                queues,
                steps: Steps::Failed,
            },
            phase,
            index
        ),
    };
    answer(id, || service::Turned::Turned {
        before: before.to_service(),
        after: after.to_service(),
        handles: u8::try_from(handles).unwrap_or(u8::MAX),
        stop_micros: stopped,
        keeper: crate::receive::record_of(&keeper_record, keeper_outcome),
        rf,
        start_micros: started,
        channel_micros,
        temperature_dac: dac.get(),
        record: phy_record,
    });
    Receiving::Up {
        running,
        run,
        phy,
        sensor,
        queues,
        steps: Steps::Open,
    }
}

/// The receiver's ring, while the bring-up's radio runs.
enum Receiving<'h, 'q, 'p, 'e> {
    /// The ring is up: its keeper running, the MAC bank unmasked.
    Up {
        running: crate::receive::Running<'e>,
        /// The MAC's run.
        run: crate::radio::MacRun<'e>,
        /// The PHY's guard: RF is open between two commands.
        phy: Phy<'h, 'q, 'p>,
        /// The temperature sensor, powered while RF is open.
        sensor: PoweredTemperature<'h>,
        /// The transmit queues' rights of the MAC's opening: no chain is on
        /// them, and the stop's reset takes them back.
        queues: TxQueues,
        steps: Steps,
    },
    /// A failed turn's stop took the ring down: the radio is stopped. The
    /// MAC, its block reset, unless a failed power turn lost it.
    Stopped {
        mac: Option<(RadioAccess, WifiClocksOn)>,
    },
}

/// Whether a step failed while the ring was up.
#[derive(Clone, Copy)]
enum Steps {
    Open,
    /// A step failed: only the counters, the snapshots and the stop answer
    /// until the next boot.
    Failed,
}
