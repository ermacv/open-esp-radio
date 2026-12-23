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
    Cold, Failure, Identity, PortParts, Questions, RadioTimer, SessionParts, StartWaits, TaskTimer,
    apart, begin, phase, split, stop_after_edge,
};
use crate::session::{Ask, Told};
use crate::usb;
use core::mem::MaybeUninit;
use oer_hil_services_radio_pair::{self as service, ReceiverCommand, ReceiverRequest, Refusal};
use oer_portable_memory_dma::arena::{Arena, Handle};
use oer_portable_memory_hand_over::{AffineSpscQueue, Latch};
use oer_portable_records_diagnostics::{Name, name};
use oer_portable_time_contracts_clock::{Clock, Timer};
use oer_portable_time_contracts_settle::SettleCounter as _;
use oer_portable_time_embassy::EmbassyClock;
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_wire::channel::Ghz2_4Channel;
use oer_soc_espressif_esp32s31_composition::Esp32s31;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::link::{Link, SessionLink};
use oer_soc_espressif_esp32s31_drivers_watchdog::{
    ArmedRtcWatchdog, RTC_WATCHDOG_FEED_PERIOD, feed_every,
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
        client::OpenMac,
        dma::receive::{RxDescriptors, RxRing, RxRingParts, RxTable},
        registers::{MacInterruptSeen, MacInterruptSeenSet, WifiRxDmaRegisters},
        tx_queue::NoTransmit,
    },
    system::owner::{MacInterruptEnable, MacInterruptEventRegisters, MacPowerInterruptRegisters},
    system::root::Root,
};
use oer_soc_espressif_esp32s31_platform_board as board;
use oer_soc_espressif_family_platform_executor::{Executor, LevelLine, LevelNotify};
use oer_soc_espressif_family_radio_ieee80211_receive_keeper as keeper;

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
const SIZE: usize = <RingRx as oer_portable_memory_dma::arena::Brand>::SIZE;
const FLOOR: usize = <RingRx as oer_portable_memory_dma::arena::Brand>::FLOOR;
const BUFFERS: usize = <RingRx as oer_portable_memory_dma::arena::Brand>::COUNT;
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
oer_portable_memory_dma::arena! {
    /// The ring's buffers and the spares.
    pub(crate) RingRx: window DmaWindow, count 32, size 256, floor 64,
        placed by oer_soc_espressif_esp32s31_hal::dma_static
        in block "rx_ring_probe";
}
#[cfg(feature = "buffers-1664")]
oer_portable_memory_dma::arena! {
    /// The ring's buffers and the spares, of the decided geometry.
    pub(crate) RingRx: window DmaWindow, count 56, size 1664, floor 64,
        placed by oer_soc_espressif_esp32s31_hal::dma_static
        in block "rx_ring_probe";
}
oer_soc_espressif_esp32s31_hal::dma_static! {
    static RX_TABLE: RxDescriptors<RING> = zeroed in block "rx_ring_probe_table";
}
pub(crate) type Ring = RxRing<RingRx, BYTES, RING, WifiRxDmaRegisters>;
static RING_PLACE: static_cell::StaticCell<MaybeUninit<Ring>> = static_cell::StaticCell::new();

oer_soc_espressif_family_interrupt_table::interrupt_table! {
    lines: oer_soc_espressif_family_platform_runtime::interrupts::LINES,
    handler_attributes: [];
    contexts { app: 1; radio_task: 2; keeper: 3; radio_irq: 4; }
    wake: WakeToken = FromCpu0Irq => oer_soc_espressif_family_platform_executor::wake_handler::<Esp32s31, 0, FromCpu0Irq>, line 40, context app, hart 0, Hardware;
    radio: RadioTask = oer_soc_espressif_family_interrupt_table::TaskPart => RadioLevel, line 17, context radio_task, hart 0, Task;
    radio_alarm: RadioAlarm = RadioAlarmPart => radio_alarm, with here, line 18, context radio_irq, hart 0, Hardware;
    // Three words, no state: the handler's ends of its two hand-overs (the latch
    // of causes, the queue of the first fatal word) and the keeper's pend.
    wifi: WifiIrq = WifiPart => wifi_interrupt, with here, line 19, context radio_irq, hart 0, Hardware, words 3;
    keeper: KeeperTask = oer_soc_espressif_family_interrupt_table::TaskPart => crate::receive::KeeperLevel, line 20, context keeper, hart 0, Task;
    console_usb: ConsoleUsb = ConsoleInterrupt => crate::usb::interrupt, line 41, context app, hart 0, Hardware;
    app_alarm: AppAlarm = SystimerAlarm1 => oer_soc_espressif_family_platform_executor::alarm_interrupt::<AppTasks, 1, SystimerAlarm1>, line 42, context app, hart 0, Hardware;
}

/// The radio level's pend: by TIMG0 T0's handler above it, or by the
/// owner's task below it.
pub type RadioPend = oer_soc_espressif_family_interrupt_table::Pend<
    RadioTask,
    RadioAlarm,
    WakeToken,
    oer_soc_espressif_esp32s31_hal::system::platform::LinePend<'static, 0, 17>,
    0,
>;
/// TIMG0 T0's interrupt part with the radio level's pend its handler raises.
pub type RadioAlarmPart =
    oer_soc_espressif_family_interrupt_table::WithPend<Timg0AlarmInterrupt, RadioPend>;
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
    parts: PortParts,
    questions: Questions<RadioNotify>,
    ring: RingParts,
    work: RadioWork,
    alarm: RadioAlarmProgram,
}

/// TIMG0 T0 as the radio task's alarm.
pub type RadioAlarmProgram =
    oer_soc_espressif_esp32s31_composition::level_alarm::Timg0LevelAlarm<RadioAlarm>;

oer_soc_espressif_family_platform_executor::level_task! {
    RadioLevel: RadioTask, Esp32s31 {
        start: RadioStart, future<'a>: SessionRun<'a>, output: RadioStart,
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
    here: oer_soc_espressif_family_interrupt_table::Here<'_, RadioAlarm>,
) {
    ALARMED_AT.store(
        oer_portable_machine_riscv::cycle32(),
        core::sync::atomic::Ordering::Relaxed,
    );
    ALARMS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    if alarm.part.acknowledge().pending {
        alarm.pend.from_handler(&here);
    }
}
/// The MAC bank's events with what their handler raises: the receive
/// port's `MacRaise` over the keeper's pend.
pub type WifiPart = oer_soc_espressif_family_interrupt_table::WithPend<
    MacInterruptEventRegisters,
    oer_soc_espressif_esp32s31_drivers_radio_ieee80211::MacRaise<
        KeeperTask,
        WifiIrq,
        RadioTask,
        oer_soc_espressif_esp32s31_hal::system::platform::LinePend<'static, 0, 20>,
    >,
>;
/// What the MAC handler raised, as the window takes it.
pub type MacSeen = oer_soc_espressif_esp32s31_drivers_radio_ieee80211::MacSeen;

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

impl oer_soc_espressif_esp32s31_drivers_radio_ieee80211::MacEvents for Causes<'_> {
    type Raw =
        <MacInterruptEventRegisters as oer_soc_espressif_esp32s31_drivers_radio_ieee80211::MacEvents>::Raw;
    type Status =
        <MacInterruptEventRegisters as oer_soc_espressif_esp32s31_drivers_radio_ieee80211::MacEvents>::Status;

    fn raw(&self) -> Self::Raw {
        oer_soc_espressif_esp32s31_drivers_radio_ieee80211::MacEvents::raw(&*self.events)
    }

    fn status(&self) -> Self::Status {
        use core::sync::atomic::Ordering::Relaxed;
        let status =
            oer_soc_espressif_esp32s31_drivers_radio_ieee80211::MacEvents::status(&*self.events);
        let seen = <MacInterruptEventRegisters as oer_soc_espressif_esp32s31_drivers_radio_ieee80211::MacEvents>::seen(&status);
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
        <MacInterruptEventRegisters as oer_soc_espressif_esp32s31_drivers_radio_ieee80211::MacEvents>::fatal_word(raw)
    }

    fn seen(status: &Self::Status) -> MacInterruptSeenSet {
        <MacInterruptEventRegisters as oer_soc_espressif_esp32s31_drivers_radio_ieee80211::MacEvents>::seen(
            status,
        )
    }

    fn acknowledge_raw(&mut self, raw: Self::Raw) {
        oer_soc_espressif_esp32s31_drivers_radio_ieee80211::MacEvents::acknowledge_raw(
            self.events,
            raw,
        );
    }

    fn acknowledge_status(&mut self, status: Self::Status) {
        oer_soc_espressif_esp32s31_drivers_radio_ieee80211::MacEvents::acknowledge_status(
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
    here: oer_soc_espressif_family_interrupt_table::Here<'_, WifiIrq>,
) {
    use core::sync::atomic::Ordering::Relaxed;
    let entered = oer_portable_machine_riscv::cycle32();
    oer_soc_espressif_esp32s31_drivers_radio_ieee80211::wifi_interrupt(
        &mut Causes {
            events: &mut part.part,
            entered,
        },
        &mut part.pend,
        here,
    );
    MAC_ENTRIES.fetch_add(1, Relaxed);
    let left = oer_portable_machine_riscv::cycle32();
    MAC_LONGEST.fetch_max(left.wrapping_sub(entered), Relaxed);
    crate::receive::stamps::exit(left);
}

oer_soc_espressif_family_platform_executor::tasks! {
    AppTasks: Executor<Esp32s31, 0> {
        watchdog: ArmedRtcWatchdog = feed_watchdog;
        host: Host = host_task;
        session: Session = session_task;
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
            table,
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
        oer_soc_espressif_esp32s31_composition::Esp32s31,
        _,
        _,
        _,
    >(
        handoff,
        root.into_runtime(),
        InterruptTable,
        board::BootstrapPsram,
        |(hardware, table)| {
            let reset_causes =
                oer_soc_espressif_esp32s31_composition::reset_causes::read(hardware.reset_cause);
            crate::diagnostic::report_previous();
            (
                table,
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
    let interrupts = oer_soc_espressif_family_interrupt_table::Table::tokens(InterruptTable, table);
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
    .unwrap_or_else(|fault| {
        fault.reset::<oer_soc_espressif_esp32s31_hal::system::platform::Port>()
    });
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
    let (mac_raise, mac_seen) = oer_soc_espressif_esp32s31_drivers_radio_ieee80211::mac_hand_over(
        latch,
        kept,
        crate::receive::KeeperPend::of_task(&keeper_bound, pend_lines.line::<20>()),
    );
    let wifi_bound = adopted.router().bind(
        interrupts.wifi,
        WifiPart {
            part: mac_events,
            pend: mac_raise,
        },
    );
    let mac_irq = mac_masked.with_events(&wifi_bound);
    let software = runtime_software_interrupts;
    // The radio level's task: its line bound disabled, TIMG0 T0's
    // interrupt bound to its handler above it.
    let (mut radio_line, resting, radio_bound) =
        oer_soc_espressif_family_platform_executor::level::bind::<RadioLevel, _, 0, _>(
            adopted.router(),
            interrupts.radio,
        );
    let alarm_bound = adopted.router().bind(
        interrupts.radio_alarm,
        RadioAlarmPart {
            part: runtime_timg0.interrupt,
            pend: RadioPend::of_task(&radio_bound, pend_lines.line::<17>()),
        },
    );
    let alarm = RadioAlarmProgram::new(runtime_timg0.program, alarm_bound);
    let pend = RadioPend::of_task(&radio_bound, pend_lines.line::<17>());
    let asked = RadioNotify::new(RadioPend::of_task(&radio_bound, pend_lines.line::<17>()));
    let mut rng = oer_soc_espressif_esp32s31_hal::peripherals::entropy::Entropy::new(
        runtime_entropy,
        runtime_cycles,
    );
    let (seed, boot) = match (rng.random(), rng.random(), rng.random()) {
        (Ok(seed), Ok(high), Ok(low)) => (seed, (u64::from(high) << 32) | u64::from(low)),
        _ => fail(name!("entropy"; 32)),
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
    let Some(micro) = oer_portable_time_contracts_settle::SettleLimit::new(
        oer_portable_time_values::Duration::from_micros(1),
    ) else {
        fail(name!("settle-limit"; 32));
    };
    let cycles_per_micro = runtime_cycles.cycles(micro);
    // The owner's cold snapshot, read before the radio is split between its
    // two tasks.
    let observing = Observing {
        cold: {
            let observed = runtime_radio.observe_power();
            let platform = runtime_radio.observe_platform_clocks(&observed.1);
            let agc_disable = pair::agc_disable(&runtime_radio, &observed.1);
            pair::cold(
                reset_cause.code().get(),
                observed,
                runtime_radio.observe_sensor_power_word(),
                agc_disable,
                platform,
                pads.received(),
                pair::debugger_attached(),
            )
        },
    };
    let identity = Identity { seed, station, ap };
    let Some((session, parts)) = split(runtime_radio, mac_irq, power_irq, identity, runtime_cycles)
    else {
        fail(name!("radio-split"; 32));
    };
    let notify = || RadioNotify::new(RadioPend::of_task(&radio_bound, pend_lines.line::<17>()));
    let (Some(link), Some(asks)) = (
        LINK.try_init(Link::new(notify)),
        ASKS.try_init(oer_portable_memory_hand_over::exchange::Exchange::new()),
    ) else {
        fail(name!("radio-link"; 32));
    };
    let (link, session_link) = link.split();
    let (asks, inbox) = asks.split();
    let session = Session {
        parts: session,
        link: session_link,
        inbox,
        reset: reset_cause.code().get(),
    };
    let Some(handover) = RADIO.try_init(crate::radio::handover(asked)) else {
        fail(name!("radio-handover"; 32));
    };
    let (commands, work) = handover.split();
    let commands = oer_hil_agent::line::Line::new(commands);
    // The ring's parts, claimed once: they ride in the start and come back
    // with the task's end.
    let keeper = (
        keeper_line,
        keeper_resting,
        // The pend of the radio task the keeper raises: a datum its start
        // carries; its future makes the raise of it.
        oer_soc_espressif_family_interrupt_table::Pend::of_task(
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
            questions: Questions::new(link),
            ring,
            work,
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
            session: oer_hil_agent::line::Line::new(asks),
            identity,
            cycles: runtime_cycles,
            cycles_per_micro,
            radio: radio_line,
            pend,
            hart: on_hart,
        },
    };
    let (mut router, hart) = adopted.enable_interrupts();
    Executor::<Esp32s31, 0>::new(software.line0).run(
        &hart,
        &mut router,
        interrupts.wake,
        software.irq0,
        (),
        move |spawner| {
            if AppTasks::watchdog(spawner, runtime_watchdogs.rtc).is_err()
                || AppTasks::host(spawner, host).is_err()
                || AppTasks::session(spawner, session).is_err()
            {
                fail(name!("task"; 32));
            }
        },
    )
}

fn fail<const B: usize>(reason: Name<B>) -> ! {
    oer_soc_espressif_family_platform_runtime::fatal::boot_failure::<
        oer_soc_espressif_esp32s31_hal::system::platform::Port,
    >(reason.as_str(), || {
        let _ = oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::fatal_note(
            &oer_portable_records_diagnostics::Note::runtime_fail(reason),
        );
    })
}

async fn feed_watchdog(
    start: oer_soc_espressif_family_platform_executor::Given<'_, ArmedRtcWatchdog>,
) {
    let watchdog = start.take();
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
    rounds: service::Rounds,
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

/// When a window's rounds took units.
struct Pace {
    opened: Instant,
    /// The last round that took one, after the first round.
    last: Option<Instant>,
    /// The units taken by the last round's end; none before the first's.
    units: Option<u32>,
}

impl Pace {
    /// A round's end, at `now`, `units` taken by the window so far.
    fn round(&mut self, units: u32, now: Instant, rounds: &mut service::Rounds) {
        let Some(before) = self.units.replace(units) else {
            // The first round: what it took had waited for the window.
            rounds.waiting = units;
            return;
        };
        let took = units.wrapping_sub(before);
        if took == 0 {
            return;
        }
        rounds.most = rounds.most.max(took);
        match self.last.replace(now) {
            None => rounds.first_micros = crate::radio::micros_between(self.opened, now),
            Some(last) => {
                rounds.longest_gap_micros = rounds
                    .longest_gap_micros
                    .max(crate::radio::micros_between(last, now));
            }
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
        MacRxBlockAckEntryIndex::from_bits(oer_portable_values_bounded::bits::U32::ZERO);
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
    let opened = timer.now();
    let end = opened
        .checked_add(Duration::from_millis(millis))
        .ok_or((phase::RECEIVE, 0))?;
    let mut counts = Counts::default();
    let mut pace = Pace {
        opened,
        last: None,
        units: None,
    };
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
            counts.indications.saturating_add(u32::from(
                receive.ends.indication.take().contains(
                    oer_soc_espressif_esp32s31_drivers_radio_ieee80211::Indicated::Anomaly,
                ),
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
        let units = counts.singles.saturating_add(counts.chains);
        let now = timer.now();
        pace.round(units, now, &mut counts.rounds);
        if now >= end {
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
    use oer_protocols_ieee80211_contracts_lower_mac::{Aggregation, RxEvidence};
    use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::received;
    use oer_soc_espressif_esp32s31_hal::layouts::{
        WifiRxControlPrefix, WifiRxControlPrefixBbFormat,
    };
    let Some(header) = header.first_chunk::<{ WifiRxControlPrefix::SIZE }>() else {
        return;
    };
    let prefix = WifiRxControlPrefix::new(header);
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
    let count = match received::aggregation(header) {
        RxEvidence::HardwareObserved(Aggregation::Single) => &mut units.carried.single,
        RxEvidence::HardwareObserved(Aggregation::Ampdu) => &mut units.carried.ampdu,
        RxEvidence::HardwareObserved(Aggregation::SMpdu) => &mut units.carried.sole,
        RxEvidence::ProtocolValidated(_) | RxEvidence::Unavailable => &mut units.carried.untold,
    };
    *count = count.saturating_add(1);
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
    let cycles_per_micro =
        oer_portable_time_contracts_settle::SettleLimit::new(Duration::from_micros(1))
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

// ---------------------------------------------------------------- trial

/// What a trial does while it takes the ring's units.
#[derive(Clone, Copy)]
enum Trial {
    Race(service::KeyRace),
    Beacons(service::Beacons),
}

/// A trial's record: the clears, the sealed units about them, the beacons.
struct TrialBook {
    clears: heapless::Vec<service::KeyClear, 120>,
    units: heapless::Vec<service::KeyUnit, 720>,
    beacons: heapless::Vec<service::BeaconSeen, 96>,
}

static TRIAL: static_cell::ConstStaticCell<TrialBook> =
    static_cell::ConstStaticCell::new(TrialBook {
        clears: heapless::Vec::new(),
        units: heapless::Vec::new(),
        beacons: heapless::Vec::new(),
    });

impl TrialBook {
    fn page(&self, page: u8) -> service::TrialPaged {
        fn of<T: Copy, const P: usize, const N: usize>(
            all: &heapless::Vec<T, N>,
            page: u8,
        ) -> heapless::Vec<T, P> {
            all.iter()
                .skip(usize::from(page).saturating_mul(P))
                .take(P)
                .copied()
                .collect()
        }
        service::TrialPaged::Page {
            clears: of(&self.clears, page),
            units: of(&self.units, page),
            beacons: of(&self.beacons, page),
        }
    }
}

/// The temporal key of the sender's sealed frames (`case_c::TEMPORAL_KEY`).
const TRIAL_KEY: [u8; 16] = *b"oer-probe-cell-e";
/// The entry the trial's key lies in, and how long it is cleared and lies.
const TRIAL_ENTRY: u8 = 4;
const CLEARED_MICROS: u64 = 9_000;
const INSTALLED_MICROS: u64 = 11_000;

/// Where the race is.
#[derive(Clone, Copy)]
enum Lies {
    /// Installed; cleared at the instant.
    Until(Instant),
    /// Cleared; installed again at the instant.
    ClearedUntil(Instant),
}

/// `which`, its record in `kept`.
async fn trial(
    access: &mut oer_soc_espressif_esp32s31_hal::system::owner::RadioAccess,
    kept: &mut Kept<'_>,
    which: Trial,
) -> service::TrialKept {
    use oer_soc_espressif_esp32s31_hal::types::{
        MacCcmpKeyIdentity, MacCryptoInterface, MacKeyInstallOutcome, MacSppMode,
    };
    let Some(sender) = kept.sender else {
        return service::TrialKept::Refused(Refusal::NoSender);
    };
    let Some(book) = kept.trial.as_deref_mut() else {
        return service::TrialKept::Refused(Refusal::NoSuchPage);
    };
    let failed = |index| {
        service::TrialKept::Failed(service::Failure {
            phase: phase::RECEIVE,
            index,
        })
    };
    book.clears.clear();
    book.units.clear();
    book.beacons.clear();
    let timer = kept.timer;
    let hart = kept.own.hart();
    let identity = match which {
        Trial::Race(service::KeyRace {
            kind: service::KeyKind::Group,
            ..
        }) => MacCcmpKeyIdentity::Group { key_id: 1 },
        _ => MacCcmpKeyIdentity::Pairwise { peer: sender },
    };
    let install = |access: &mut oer_soc_espressif_esp32s31_hal::system::owner::RadioAccess| {
        access.wifi_mac_hal().install_station_ccmp_entry(
            TRIAL_ENTRY,
            identity,
            &TRIAL_KEY,
            MacSppMode::Unauthenticated,
        )
    };
    let began = timer.now();
    let after = |from: Instant, micros: u64| from.checked_add(Duration::from_micros(micros));
    let (clears, mut lies, end) = match which {
        Trial::Race(race) => {
            if let service::KeyKind::Group = race.kind {
                // As an associated station of the sender's network takes its
                // group frames.
                access
                    .wifi_mac_hal()
                    .configure_station_receive_policy(sender);
            }
            access.wifi_mac_hal().configure_ccmp_association(
                MacCryptoInterface::Station,
                MacSppMode::Unauthenticated,
            );
            if !matches!(install(access), MacKeyInstallOutcome::Installed) {
                return failed(0x20);
            }
            let (Some(first), Some(end)) = (after(began, 120_000), after(began, 12_000_000)) else {
                return failed(0x21);
            };
            (usize::from(race.clears), Some(Lies::Until(first)), end)
        }
        Trial::Beacons(request) => {
            let Some(end) = after(began, u64::from(request.millis).saturating_mul(1_000)) else {
                return failed(0x22);
            };
            (0, None, end)
        }
    };
    let (mut came, mut other) = (0_u32, 0_u32);
    // The last units before a clear, and how many are kept after it.
    let mut last: [Option<service::KeyUnit>; 2] = [None; 2];
    let mut wanted = 0_u32;
    loop {
        let mut back = false;
        while let Ok(down) = kept.receive.ends.down.try_receive() {
            back = true;
            match down {
                keeper::Down::Rebound { buffer, len } => {
                    let frame = kept.arena.bytes(&buffer);
                    if let Some(beacon) = trial_beacon(frame, len) {
                        let header = kept.arena.floor(&buffer).copy::<FLOOR>();
                        let time = header
                            .first_chunk::<{ oer_soc_espressif_esp32s31_hal::layouts::WifiRxControlPrefix::SIZE }>()
                            .map_or(0, |prefix| {
                                oer_soc_espressif_esp32s31_hal::layouts::WifiRxControlPrefix::new(prefix)
                                    .timestamp()
                                    .value()
                            });
                        let _full = book.beacons.push(service::BeaconSeen { time, ..beacon });
                    } else if frame.get(10..16) == Some(sender.as_slice())
                        && frame.first() == Some(&0x08)
                    {
                        came = came.saturating_add(1);
                        let unit =
                            trial_unit(frame, len, &kept.arena.floor(&buffer).copy::<FLOOR>());
                        if wanted > 0 {
                            wanted = wanted.saturating_sub(1);
                            let _full = book.units.push(unit);
                        } else {
                            last = [last[1], Some(unit)];
                        }
                    } else {
                        other = other.saturating_add(1);
                    }
                    if kept.receive.ends.spares.try_send(buffer).is_err() {
                        return failed(0x23);
                    }
                }
                keeper::Down::Joined { place, .. } => {
                    other = other.saturating_add(1);
                    if kept.receive.ends.places.try_send(place).is_err() {
                        return failed(0x24);
                    }
                }
            }
        }
        if back {
            kept.receive.pend(hart);
        }
        let now = timer.now();
        let due = match lies {
            Some(Lies::Until(at)) if now >= at => {
                if book.clears.len() >= clears || now >= end {
                    break;
                }
                let before = access.wifi_mac_hal().mac_local_time();
                access.wifi_mac_hal().clear_ccmp_entry(TRIAL_ENTRY);
                let done = access.wifi_mac_hal().mac_local_time();
                for unit in core::mem::take(&mut last).into_iter().flatten() {
                    let _full = book.units.push(unit);
                }
                wanted = 4;
                let _full = book.clears.push(service::KeyClear {
                    before,
                    after: done,
                    ..service::KeyClear::default()
                });
                let Some(at) = after(now, CLEARED_MICROS) else {
                    return failed(0x25);
                };
                lies = Some(Lies::ClearedUntil(at));
                at
            }
            Some(Lies::ClearedUntil(at)) if now >= at => {
                let installing = access.wifi_mac_hal().mac_local_time();
                if !matches!(install(access), MacKeyInstallOutcome::Installed) {
                    return failed(0x26);
                }
                let installed = access.wifi_mac_hal().mac_local_time();
                if let Some(clear) = book.clears.last_mut() {
                    clear.installing = installing;
                    clear.installed = installed;
                }
                wanted = 0;
                last = [None; 2];
                // Each clear at another place of the sender's frames.
                let step = u64::try_from(book.clears.len())
                    .unwrap_or(0)
                    .wrapping_mul(137)
                    % 2_600;
                let Some(at) = after(now, INSTALLED_MICROS.saturating_add(step)) else {
                    return failed(0x27);
                };
                lies = Some(Lies::Until(at));
                at
            }
            Some(Lies::Until(at) | Lies::ClearedUntil(at)) => at,
            None if now >= end => break,
            None => end,
        };
        entry_or(timer, due).await;
    }
    if let Trial::Race(_) = which {
        access.wifi_mac_hal().clear_ccmp_entry(TRIAL_ENTRY);
        crate::radio::station_policy(access);
    }
    service::TrialKept::Kept {
        clears: u16::try_from(book.clears.len()).unwrap_or(u16::MAX),
        units: u16::try_from(book.units.len()).unwrap_or(u16::MAX),
        came,
        beacons: u16::try_from(book.beacons.len()).unwrap_or(u16::MAX),
        other,
    }
}

/// The sender's trial beacon in `frame`, by its SSID: its mark and Timestamp.
fn trial_beacon(frame: &[u8], len: usize) -> Option<service::BeaconSeen> {
    let frame = frame.get(..len)?;
    let ssid = service::PROBE_SSID;
    if frame.first() != Some(&0x80) || frame.get(38..38 + ssid.len()) != Some(&ssid[..]) {
        return None;
    }
    let mark = frame.get(service::BEACON_MARK_AT..service::BEACON_MARK_AT + 2)?;
    Some(service::BeaconSeen {
        time: 0,
        mark: u16::from_le_bytes(mark.try_into().ok()?),
        stamp: u64::from_le_bytes(frame.get(24..32)?.try_into().ok()?),
    })
}

/// One sealed unit: its header's words and how far its body is plain text.
fn trial_unit(frame: &[u8], len: usize, header: &[u8; FLOOR]) -> service::KeyUnit {
    use oer_soc_espressif_esp32s31_hal::layouts::{WifiRxControlPrefix, WifiRxControlTail};
    const BODY: usize = 24 + 8;
    // The padding's octets are not judged.
    let end = len.saturating_sub(3).min(frame.len());
    let plain = |at: usize| frame.get(at) == Some(&(at.wrapping_sub(8) as u8));
    let mut unit = service::KeyUnit {
        written: u16::try_from(len).unwrap_or(u16::MAX),
        flags: frame.get(1).copied().unwrap_or(0),
        sequence: frame
            .get(22..24)
            .and_then(|octets| <[u8; 2]>::try_from(octets).ok())
            .map_or(0, |octets| u16::from_le_bytes(octets) >> 4),
        plain_to: (BODY..end)
            .find(|at| !plain(*at))
            .and_then(|at| u16::try_from(at).ok())
            .unwrap_or(u16::MAX),
        plain_last: (BODY..end)
            .rev()
            .find(|at| plain(*at))
            .and_then(|at| u16::try_from(at).ok())
            .unwrap_or(0),
        ..service::KeyUnit::default()
    };
    if let Some(prefix) = header.first_chunk::<{ WifiRxControlPrefix::SIZE }>() {
        let prefix = WifiRxControlPrefix::new(prefix);
        unit.time = prefix.timestamp().value();
        unit.ended = prefix.rxend_state().value();
    }
    if let Some(tail) = header.last_chunk::<{ WifiRxControlTail::SIZE }>() {
        let tail = WifiRxControlTail::new(tail);
        unit.signal = tail.signal_length().length();
        unit.dump = tail.dump_length().length();
        unit.state = tail.rx_state().value();
        unit.opaque = tail.byte_0005_opaque().bits_0_7_opaque();
    }
    unit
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
    PassesSet(service::PassesSet),
    Moved(service::Moved),
    ResetWords(service::ResetWordsRead),
    Agreed(service::Agreed),
    TrialKept(service::TrialKept),
    TrialPaged(service::TrialPaged),
    Marked(service::Marked),
}

impl From<service::TrialKept> for Answer {
    fn from(answer: service::TrialKept) -> Self {
        Self::TrialKept(answer)
    }
}

impl From<service::TrialPaged> for Answer {
    fn from(answer: service::TrialPaged) -> Self {
        Self::TrialPaged(answer)
    }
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

impl From<service::PassesSet> for Answer {
    fn from(answer: service::PassesSet) -> Self {
        Self::PassesSet(answer)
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
pub(crate) enum Outcome {
    Answer(Answer),
    Marks(Marks),
    /// The port runs: what the owner completes with the session's reading.
    Started(StartWaits),
    /// A turn's part of the port.
    Turned(PortTurn),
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
            Self::PassesSet(answer) => frame.write(answer),
            Self::Moved(answer) => frame.write(answer),
            Self::ResetWords(answer) => frame.write(answer),
            Self::Agreed(answer) => frame.write(answer),
            Self::TrialKept(answer) => frame.write(answer),
            Self::TrialPaged(answer) => frame.write(answer),
            Self::Marked(answer) => frame.write(answer),
        }
    }
}

/// The radio's owner, running on the application's level: the console calls
/// it for each command, and it commands the radio level's task through the
/// radio's hand-over, whose asking end it holds alone.
pub(crate) struct Owner {
    commands: crate::radio::Commands<ReceiverCommand, Outcome, RadioNotify>,
    /// The application's questions of the radio's session.
    session: oer_hil_agent::line::Line<'static, Ask, Told>,
    identity: Identity,
    /// The radio level's task, running: its retirement is the owner's.
    radio: RadioLine,
    /// The owner's own pend of the radio level's line: a restart's late
    /// pend and its control.
    pend: RadioPend,
    /// The proof that the owner runs on hart 0, the radio level's.
    hart: oer_portable_machine_riscv::OnHart<0>,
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
        // The session's own, whatever the port does.
        if let ReceiverCommand::SnapshotUp(_)
        | ReceiverCommand::RegistrationWaits(_)
        | ReceiverCommand::PhySearches(_)
        | ReceiverCommand::PowerWords(_)
        | ReceiverCommand::RestoreFields(_)
        | ReceiverCommand::LastPass(_)
        | ReceiverCommand::SetPasses(_) = self
        {
            return match owner.session.call(Ask::Host(self)).await {
                Told::Answer(answer) => Ok((answer, After::Nothing)),
                _ => Err(Unanswered),
            };
        }
        let restart = match self {
            ReceiverCommand::LevelRestart(request) => Some(request.disabled),
            _ => None,
        };
        // One command is in work at a time by the console's borrow of the
        // owner.
        // Asked: before the hand.
        let asked = owner.cycles.sample();
        // A take-down begins with the port's stop.
        let (command, taking) = match self {
            ReceiverCommand::TakeDown(request) => {
                (ReceiverCommand::Stop(service::Stop), Some(request.kind))
            }
            other => (other, None),
        };
        let given = owner.commands.call(command).await;
        // Answered: the answer is the owner's.
        let answered = owner.cycles.sample();
        let answer = match given {
            Outcome::Answer(Answer::Stopped(stopped)) => owner.stopped(taking, stopped).await,
            Outcome::Answer(answer) => answer,
            Outcome::Started(waited) => match owner.session.call(Ask::BroughtUp).await {
                Told::BroughtUp(phy) => service::BroughtUp::Up {
                    station: owner.identity.station,
                    ap: owner.identity.ap,
                    lent_micros: waited.lent,
                    channel_micros: waited.channel,
                    phy: Some(phy),
                }
                .into(),
                _ => return Err(Unanswered),
            },
            Outcome::Turned(turn) => match owner.session.call(Ask::Turned).await {
                Told::Turned(read) => service::Turned::Turned {
                    before: turn.before,
                    after: turn.after,
                    handles: turn.handles,
                    stop_micros: turn.stop_micros,
                    keeper: turn.keeper,
                    rf: read.rf,
                    start_micros: turn.start_micros,
                    channel_micros: turn.channel_micros,
                    temperature_dac: read.temperature_dac,
                    record: read.record,
                }
                .into(),
                _ => return Err(Unanswered),
            },
            // The radio level's task ended at rest: the owner retires it and
            // starts it again with what it gave back.
            Outcome::Ending => {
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
                Answer::LevelRestarted(restarted)
            }
            Outcome::Marks(Marks { taken, answering }) => {
                Answer::HandedOver(service::HandedOver::Spans {
                    down: taken.wrapping_sub(asked),
                    held: answering.wrapping_sub(taken),
                    up: answered.wrapping_sub(answering),
                    cycles_per_micro: owner.cycles_per_micro,
                })
            }
        };
        Ok((answer, After::Nothing))
    }
}

impl Owner {
    /// The port stopped, or refused to: the PHY goes down, as `taking` says for
    /// a take-down.
    async fn stopped(
        &mut self,
        taking: Option<service::TakeDownKind>,
        stopped: service::Stopped,
    ) -> Answer {
        let Some(kind) = taking else {
            if let service::Stopped::Stopped { .. } = stopped {
                let _released = self.session.call(Ask::Release).await;
            }
            return stopped.into();
        };
        let keeper = match stopped {
            service::Stopped::Stopped { keeper, .. } => keeper.unwrap_or_default(),
            service::Stopped::Refused(refusal) => {
                return service::TakenDown::Refused(refusal).into();
            }
            service::Stopped::Failed(failure) => {
                return service::TakenDown::Failed(failure).into();
            }
        };
        match self.session.call(Ask::TakeDown(kind)).await {
            Told::TakenDown(taken) => service::TakenDown::Down {
                record: taken.record,
                cycles: taken.cycles,
                polls: taken.polls,
                finished: taken.finished,
                keeper,
            },
            Told::Refused(refusal) => service::TakenDown::Refused(refusal),
            _ => service::TakenDown::Failed(service::Failure {
                phase: TAKE_DOWN,
                index: 1,
            }),
        }
        .into()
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
async fn host_task(start: oer_soc_espressif_family_platform_executor::Given<'_, Host>) {
    // Kept whole where it lies between the waits: taken apart here, it would
    // cross this poll's frame.
    let mut host = start.take();
    match oer_hil_agent::serve::<_, ReceiverRequest, _, _, _>(
        host.console,
        host.boot,
        &host.records,
        IMAGE,
        oer_hil_agent::Mount {
            writer: host.writer,
            observer: &mut host.observing,
            commander: &mut host.owner,
        },
        Ended::Console,
    )
    .await
    {
        Err(Ended::Console) => fail(name!("console"; 32)),
        Ok(never) => match never {},
    }
}

/// The link of the port and the session, for the image's life.
static LINK: static_cell::StaticCell<Link<RadioNotify>> = static_cell::StaticCell::new();
/// The owner's questions of the session.
static ASKS: static_cell::StaticCell<oer_portable_memory_hand_over::exchange::Exchange<Ask, Told>> =
    static_cell::StaticCell::new();

/// What the session's task is started with.
pub(crate) struct Session {
    parts: SessionParts,
    link: SessionLink<RadioNotify>,
    inbox: crate::session::Inbox,
    reset: u32,
}

/// The radio's session, a task of its own that never ends.
async fn session_task(start: oer_soc_espressif_family_platform_executor::Given<'_, Session>) {
    let mut session = start.take();
    let life = core::pin::pin!(crate::session::life(
        session.parts,
        &mut session.link,
        &mut session.inbox,
        session.reset
    ));
    match life.await {}
}

type SessionRun<'a> = impl core::future::Future<Output = RadioStart>;

/// The radio level's one task: the port, each step as the host asks for it,
/// under its timer's driver, its polls counted. Ended at rest by a restart, it
/// gives its start back whole.
#[define_opaque(SessionRun)]
fn session_future<'a>(
    start: oer_soc_espressif_family_platform_executor::Given<'a, RadioStart>,
    own: oer_soc_espressif_family_platform_executor::OwnLevel,
) -> SessionRun<'a> {
    async move {
        // Kept whole where it lies between the waits: taken apart here, it
        // would cross this poll's frame.
        let mut start = start.take();
        let timer = TaskTimer::new(EmbassyClock);
        // Made in this future's own state, once: each poll counted. Its
        // borrow of the alarm ends with the block.
        let Returned {
            parts,
            questions,
            ring,
            work,
        } = {
            let body = core::pin::pin!(worker(
                start.parts,
                start.questions,
                start.ring,
                start.work,
                &timer,
                own
            ));
            let mut driven =
                core::pin::pin!(oer_soc_espressif_family_platform_executor::level::drive(
                    &timer,
                    &mut start.alarm,
                    body,
                ));
            core::future::poll_fn(|cx| {
                POLLS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
                driven.as_mut().poll(cx)
            })
            .await
        };
        RadioStart {
            parts,
            questions,
            ring,
            work,
            alarm: start.alarm,
        }
    }
}

/// What the worker gives back at its end at rest: what its start took.
struct Returned {
    parts: PortParts,
    questions: Questions<RadioNotify>,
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

/// A move's failure: the phase it names. The index 0x10 and above: the MAC did
/// not go idle, its activity in the low bits.
const MOVE: u32 = 22;
/// The channel a move goes away to.
const AWAY: u8 = 1;
/// A take-down's phase.
const TAKE_DOWN: u32 = 16;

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

/// The permit of one command's result: the radio level's task names no
/// part of the HIL agent, only the service's request and answer types as
/// data.
type Reply<'e> = crate::radio::Done<'e, ReceiverCommand, Outcome, RadioNotify>;

/// Gives a command's result, and the radio level's end back for the next one.
///
/// The body is made by `body` inside this function's own frame, never
/// inlined into its caller's: a command's answer and the outcome around it
/// lie here, once, not in a slot of each arm of the caller's `match`.
#[inline(never)]
fn answer<'e, B: Into<Answer>>(done: Reply<'e>, body: impl FnOnce() -> B) -> &'e mut RadioWork {
    done.answer(Outcome::Answer(body().into()))
}

/// `request`'s refusal, as its endpoint tells it.
pub(crate) fn refused(request: ReceiverCommand, refusal: Refusal) -> Answer {
    match request {
        ReceiverCommand::RegistrationWaits(_) => service::Waits::default().into(),
        ReceiverCommand::PhySearches(_) => service::Searches::Refused(refusal).into(),
        ReceiverCommand::SnapshotUp(_) | ReceiverCommand::PowerWords(_) => {
            service::SnapshotPage::Refused(refusal).into()
        }
        ReceiverCommand::BringUp(_) => service::BroughtUp::Refused(refusal).into(),
        ReceiverCommand::ReceiveCounters(_) => service::Counters::Refused(refusal).into(),
        ReceiverCommand::Stop(_) => service::Stopped::Refused(refusal).into(),
        ReceiverCommand::Expect(_) => service::Expecting::Refused(refusal).into(),
        ReceiverCommand::Window(_) => service::Windowed::Refused(refusal).into(),
        ReceiverCommand::Stall(_) => service::Stood::Refused(refusal).into(),
        ReceiverCommand::Turn(_) => service::Turned::Refused(refusal).into(),
        ReceiverCommand::HandOver(_) => service::HandedOver::Refused(refusal).into(),
        ReceiverCommand::TakeDown(_) => service::TakenDown::Refused(refusal).into(),
        ReceiverCommand::WarmReset(_) => service::Resetting::Refused(refusal).into(),
        ReceiverCommand::LevelWait(_) => service::LevelWaited::Refused(refusal).into(),
        ReceiverCommand::LevelRestart(_) => service::LevelRestarted::Refused(refusal).into(),
        ReceiverCommand::RestoreFields(_) => service::RestoreTable::Refused(refusal).into(),
        ReceiverCommand::Move(_) => service::Moved::Refused(refusal).into(),
        ReceiverCommand::ResetWords(_) => service::ResetWordsRead::Refused(refusal).into(),
        ReceiverCommand::LastPass(_) => service::LastPassed::Refused(refusal).into(),
        ReceiverCommand::SetPasses(_) => service::PassesSet::Refused(refusal).into(),
        ReceiverCommand::Marks(_) => service::Marked::Refused(refusal).into(),
        ReceiverCommand::Agreement(_) => service::Agreed::Refused(refusal).into(),
        ReceiverCommand::KeyRace(_) | ReceiverCommand::Beacons(_) => {
            service::TrialKept::Refused(refusal).into()
        }
        ReceiverCommand::TrialPage(_) => service::TrialPaged::Refused(refusal).into(),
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
        let table = RX_TABLE.share().ok_or((phase::RING, 0))?;
        let table = RxTable::new(table);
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

/// The port's part of a turn, completed by its owner with the session's.
pub(crate) struct PortTurn {
    before: service::Counts,
    after: service::Counts,
    handles: u8,
    stop_micros: u32,
    keeper: service::KeeperRecord,
    start_micros: u32,
    channel_micros: u32,
}

/// What the port keeps in its place through every run: the reader's ends, the
/// cold start's inputs, the questions of the session and what the host asks to
/// be told.
struct Kept<'a> {
    timer: &'a RadioTimer<'a>,
    cycles: oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
    /// The radio task's own level: its hart and its wait.
    own: &'a oer_soc_espressif_family_platform_executor::OwnLevel,
    questions: Questions<RadioNotify>,
    identity: Identity,
    arena: Arena<RingRx, BYTES>,
    seen: MacSeen,
    receive: crate::receive::Receive,
    /// The window before the turn in work.
    before: service::Counts,
    /// The words `hal_deinit` takes back, after the first reset.
    first_words: Option<service::TakenBack>,
    /// The same words around the last stop.
    stop_words: Option<StopWords>,
    /// The last window's marks, written by the window where they are kept.
    marks: AirMarks,
    /// The sender the host named.
    sender: Option<[u8; 6]>,
    /// The trial's record.
    trial: Option<&'static mut TrialBook>,
}

impl Kept<'_> {
    /// The window of `millis` over the ring, from the named sender.
    async fn window(&mut self, sender: [u8; 6], millis: u32) -> Result<Counts, Failure> {
        // A turn's windows record no marks; a window of the host's does.
        let mut service = Service {
            receive: &mut self.receive,
            arena: self.arena,
            seen: &mut self.seen,
            station: self.identity.station,
            sender,
            own: self.own,
        };
        window(&mut service, millis, None, None, self.timer).await
    }

    /// The spares up the keeper's queue.
    fn spares(&self) -> usize {
        SPARES.saturating_sub(self.receive.ends.spares.free_capacity())
    }
}

/// The ring at rest: its parts with every handle, its place, the keeper.
struct RingRest {
    parts: RxRingParts<RingRx, BYTES, RING, WifiRxDmaRegisters>,
    place: &'static mut MaybeUninit<Ring>,
    at: crate::receive::AtRest,
}

/// The two interrupt banks' enable words, in the worker's frame: a run opens
/// them.
struct Banks {
    mac: MacInterruptEnable,
    power: MacPowerInterruptRegisters,
}

/// The port up: the keeper running over the published ring, and the MAC's run,
/// which sends nothing.
struct RingUp<'e> {
    running: crate::receive::Running<'e>,
    run: crate::radio::MacRun<'e, NoTransmit>,
}

/// The port's start: the MAC of the session, its cold preparation and its first
/// channel, the core, the ring's publication, the walker, the MAC's receive;
/// then the keeper started with the ring and the MAC bank's mask published. A
/// failure leaves the ring at rest and the MAC home.
async fn start<'e>(
    mut rest: RingRest,
    banks: &'e mut Banks,
    kept: &mut Kept<'_>,
) -> Result<(RingUp<'e>, StartWaits), (RingRest, Failure)> {
    let mut cold = match Cold::of(kept.identity) {
        Ok(cold) => cold,
        Err(failure) => return Err((rest, failure)),
    };
    // Masked before the MAC's cold preparation, until the keeper runs.
    let bank = oer_soc_espressif_esp32s31_drivers_radio_ieee80211::Masked::take(&mut banks.mac);
    let first = &mut kept.first_words;
    let started =
        apart!(
            kept.questions
                .start(&mut rest.parts.walker, &mut cold, kept.timer, |mac| {
                    first.get_or_insert_with(|| taken_back(&mac.readings().taken_back_words()));
                },)
        );
    let (prepared, waited) = match started {
        Ok(started) => started,
        Err(failure) => return Err((rest, failure)),
    };
    let RingRest { parts, place, at } = rest;
    let (run, ring, enabled) = begin::<_, BYTES, RING, RING_LONGEST, _>(
        prepared,
        OpenMac::without_transmit,
        oer_soc_espressif_esp32s31_drivers_radio_ieee80211::Masked::take(&mut banks.power),
        place,
        parts,
    );
    let running = kept.receive.start(
        at,
        crate::receive::Stamped::new(
            oer_soc_espressif_esp32s31_drivers_radio_ieee80211::HalRing::new(ring, kept.cycles),
        ),
        enabled,
        (bank, &mut kept.seen),
        oer_soc_espressif_esp32s31_hal::radio::ieee80211::init::MAC_STATION_INTERRUPT_MASK,
        kept.own.hart(),
    );
    Ok((RingUp { running, run }, waited))
}

/// The port down: the ring at rest, the MAC home.
struct RingDown {
    ring: RingRest,
    keeper: service::KeeperRecord,
    /// Whether every unit the keeper sent down before its end went back up.
    given_back: Result<(), Failure>,
}

/// The one stop of a run: the port's (the MAC bank masked, the keeper's end),
/// the MAC's halt and its block's reset, the ring's release, what the keeper sent down given back up, the two banks' guards
/// ended while the MAC's block is clocked, and the MAC home.
async fn stop(up: RingUp<'_>, kept: &mut Kept<'_>) -> RingDown {
    let RingUp { running, mut run } = up;
    // MEASURE: every entry holds a key as the run ends.
    for at in 0..25_u8 {
        use oer_soc_espressif_esp32s31_hal::types::{MacCcmpKeyIdentity, MacSppMode};
        let _installed = run.access().wifi_mac_hal().install_station_ccmp_entry(
            at,
            MacCcmpKeyIdentity::Pairwise {
                peer: [2, 1, 1, 1, 1, at],
            },
            &TRIAL_KEY,
            MacSppMode::Unauthenticated,
        );
    }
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
        parts,
        place,
        power,
    } = stop_after_edge(
        &mut kept.questions,
        run,
        &bank,
        ring.into_ring(),
        edge,
        kept.cycles,
    )
    .await;
    kept.stop_words = Some((words, taken_back(&mac.readings().taken_back_words())));
    drop((bank, power));
    kept.questions.home.call(mac.into()).await;
    RingDown {
        ring: RingRest { parts, place, at },
        keeper: crate::receive::record_of(&record, outcome),
        given_back: crate::receive::give_back_down(&kept.receive).map_err(|_| (phase::RING, 0x41)),
    }
}

/// The port's worker: at rest until the host's bring-up, then a run until its
/// stop, and at rest again. A restart asked at rest ends it.
async fn worker(
    parts: PortParts,
    questions: Questions<RadioNotify>,
    ring: RingParts,
    mut inbox: RadioWork,
    waits: &TaskTimer,
    own: oer_soc_espressif_family_platform_executor::OwnLevel,
) -> Returned {
    let PortParts {
        walker,
        mac_irq,
        power_irq,
        identity,
        cycles,
    } = parts;
    let RingParts {
        table,
        arena,
        handles,
        place,
        seen,
        receive,
        keeper,
    } = ring;
    let timer = RadioTimer::new(waits, cycles);
    let mut banks = Banks {
        mac: mac_irq,
        power: power_irq,
    };
    let mut kept = Kept {
        timer: &timer,
        cycles,
        own: &own,
        questions,
        identity,
        arena,
        seen,
        receive,
        before: service::Counts::default(),
        first_words: None,
        stop_words: None,
        marks: AirMarks::default(),
        trial: TRIAL.try_take(),
        sender: None,
    };
    let mut rest = RingRest {
        parts: RxRingParts {
            table,
            walker,
            arena,
            ring: handles,
        },
        place,
        at: keeper,
    };
    let mut commands = &mut inbox;
    loop {
        let bring = loop {
            let (request, id) = commands.next().await;
            commands = match request {
                ReceiverCommand::BringUp(_) => break id,
                ReceiverCommand::LevelWait(request) => {
                    let waited = level_wait(&timer, cycles, request).await;
                    answer(id, || waited)
                }
                // At rest: the end, answered before the task returns.
                ReceiverCommand::LevelRestart(_) => {
                    id.answer(Outcome::Ending);
                    let RingRest {
                        parts:
                            RxRingParts {
                                table,
                                walker,
                                arena,
                                ring: handles,
                            },
                        place,
                        at,
                    } = rest;
                    let Banks { mac, power } = banks;
                    return Returned {
                        parts: PortParts {
                            walker,
                            mac_irq: mac,
                            power_irq: power,
                            identity,
                            cycles,
                        },
                        questions: kept.questions,
                        ring: RingParts {
                            table,
                            arena,
                            handles,
                            place,
                            seen: kept.seen,
                            receive: kept.receive,
                            keeper: at,
                        },
                        work: inbox,
                    };
                }
                other => answer(id, || refused(other, Refusal::NotUp)),
            };
        };
        let mut begins = Begins::BringUp(bring);
        commands = loop {
            match start(rest, &mut banks, &mut kept).await {
                Ok((up, waited)) => match apart!(running(up, waited, begins, &mut kept)) {
                    (down, RunEnd::Rest(commands)) => {
                        rest = down;
                        break commands;
                    }
                    (down, RunEnd::Turn(turning)) => {
                        rest = down;
                        begins = Begins::Turn(turning);
                    }
                },
                Err((down, (phase, index))) => {
                    rest = down;
                    let failure = service::Failure { phase, index };
                    break match begins {
                        Begins::BringUp(id) => answer(id, || service::BroughtUp::Failed(failure)),
                        Begins::Turn(turning) => {
                            answer(turning.id, || service::Turned::Failed(failure))
                        }
                    };
                }
            }
        };
    }
}

/// What a run begins for.
enum Begins<'x> {
    BringUp(Reply<'x>),
    /// The second run of a turn.
    Turn(Turning<'x>),
}

/// A turn in work, its first run over.
struct Turning<'x> {
    id: Reply<'x>,
    sender: [u8; 6],
    millis: u32,
    keeper: service::KeeperRecord,
    /// The stop's time in microseconds, the MAC home.
    stopped: u32,
    /// The ring's handles and the spares up the keeper's queue.
    handles: usize,
    /// When the next run was asked for.
    asked: Instant,
}

/// How a run ended, the ring at rest and the MAC home.
enum RunEnd<'x> {
    /// Stopped, or failed: the port rests.
    Rest(&'x mut RadioWork),
    /// Between a turn's two runs.
    Turn(Turning<'x>),
}

/// A run: what it began for answered, then each step the host asks for, until
/// its stop or the session's need of one.
async fn running<'x>(
    mut up: RingUp<'_>,
    waited: StartWaits,
    begins: Begins<'x>,
    kept: &mut Kept<'_>,
) -> (RingRest, RunEnd<'x>) {
    let mut commands = match begins {
        Begins::BringUp(id) => id.answer(Outcome::Started(waited)),
        Begins::Turn(turning) => turned(turning, waited, kept).await,
    };
    loop {
        let came = {
            let mut asked = core::pin::pin!(commands.arrived());
            let mut needed = core::pin::pin!(kept.questions.stop_needed());
            core::future::poll_fn(|cx| {
                if needed.as_mut().poll(cx).is_ready() {
                    return core::task::Poll::Ready(Came::StopNeeded);
                }
                asked.as_mut().poll(cx).map(|()| Came::Command)
            })
            .await
        };
        if let Came::StopNeeded = came {
            return (stop(up, kept).await.ring, RunEnd::Rest(commands));
        }
        let (request, id) = commands.next().await;
        // Taken: the command is this task's.
        let taken = kept.cycles.sample();
        commands = match request {
            ReceiverCommand::HandOver(_) => {
                // A command that does no work: its answer is the two marks.
                let answering = kept.cycles.sample();
                id.answer(Outcome::Marks(Marks { taken, answering }))
            }
            ReceiverCommand::Marks(request) => answer(id, || kept.marks.page(request.page)),
            ReceiverCommand::ResetWords(_) => {
                oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::measure_capture();
                answer(id, || match (kept.first_words, kept.stop_words) {
                    (Some(first), Some((running, reset))) => service::ResetWordsRead::Read {
                        first,
                        running,
                        reset,
                        measured: {
                            let part = |from: usize| {
                                core::array::from_fn(|at| {
                                    oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::MEASURE_740
                                        .get(from + at)
                                        .map_or(0, |cell| {
                                            cell.load(core::sync::atomic::Ordering::Relaxed)
                                        })
                                })
                            };
                            service::MeasuredWords {
                                a: part(0),
                                b: part(20),
                                c: part(40),
                                d: part(60),
                                e: part(80),
                                f: part(100),
                            }
                        },
                    },
                    _ => service::ResetWordsRead::NoTurn,
                })
            }
            ReceiverCommand::ReceiveCounters(_) => {
                // The ring's state is its keeper's to read: asked, and its one
                // answer awaited.
                let (words, running) = kept
                    .receive
                    .report(up.running, kept.own.hart(), kept.own)
                    .await;
                up.running = running;
                let (standing, controls, seats) = crate::receive::ring_report(&words);
                let ring = pair::ring_state(standing, controls, seats);
                answer(id, || pair::counters(up.run.readings(), Some(ring)))
            }
            ReceiverCommand::Stop(_) => {
                let began = EmbassyClock.now();
                let down = stop(up, kept).await;
                let commands = answer(id, || service::Stopped::Stopped {
                    micros: micros_since(began),
                    keeper: Some(down.keeper),
                });
                return (down.ring, RunEnd::Rest(commands));
            }
            ReceiverCommand::WarmReset(request) => {
                answer(id, || service::Resetting::Resetting);
                // The answer leaves the console before the reset.
                wait_micros(kept.timer, 20_000).await;
                warm_reset(request.kind);
            }
            ReceiverCommand::Move(_) => match apart!(moved(&mut up, kept)) {
                Ok(moved) => answer(id, || moved),
                Err((phase, index)) => {
                    let commands = answer(id, || {
                        service::Moved::Failed(service::Failure { phase, index })
                    });
                    return (stop(up, kept).await.ring, RunEnd::Rest(commands));
                }
            },
            ReceiverCommand::Turn(request) => {
                let Some(sender) = kept.sender else {
                    commands = answer(id, || service::Turned::Refused(Refusal::NoSender));
                    continue;
                };
                let failed = |(phase, index): Failure| {
                    service::Turned::Failed(service::Failure { phase, index })
                };
                match kept.window(sender, request.millis).await {
                    Ok(before) => kept.before = before.to_service(),
                    Err(failure) => {
                        commands = answer(id, || failed(failure));
                        continue;
                    }
                }
                let began = EmbassyClock.now();
                let down = stop(up, kept).await;
                let stopped = micros_since(began);
                if let Err(failure) = down.given_back {
                    return (down.ring, RunEnd::Rest(answer(id, || failed(failure))));
                }
                if let service::TurnKind::PowerTurn = request.kind {
                    // Past the time the session keeps RF open for.
                    wait_micros(kept.timer, 2 * crate::radio::POLICY.rf_idle.as_micros()).await;
                }
                let turning = Turning {
                    id,
                    sender,
                    millis: request.millis,
                    keeper: down.keeper,
                    stopped,
                    handles: down.ring.parts.ring.len() + kept.spares(),
                    asked: EmbassyClock.now(),
                };
                return (down.ring, RunEnd::Turn(turning));
            }
            ReceiverCommand::Expect(expect) => {
                kept.sender = Some(expect.sender);
                answer(id, || service::Expecting::Expecting)
            }
            ReceiverCommand::Window(request) => window_asked(id, request, kept).await,
            ReceiverCommand::KeyRace(request) => {
                let kept_now = apart!(trial(up.run.access(), kept, Trial::Race(request)));
                answer(id, || kept_now)
            }
            ReceiverCommand::Beacons(request) => {
                let kept_now = apart!(trial(up.run.access(), kept, Trial::Beacons(request)));
                answer(id, || kept_now)
            }
            ReceiverCommand::TrialPage(request) => answer(id, || {
                kept.trial
                    .as_deref()
                    .map_or(service::TrialPaged::Refused(Refusal::NoSuchPage), |book| {
                        book.page(request.page)
                    })
            }),
            ReceiverCommand::Agreement(request) => {
                let agreed = match kept.sender {
                    Some(sender) => agreement(up.run.access(), sender, request),
                    None => service::Agreed::Refused(Refusal::NoSender),
                };
                answer(id, || agreed)
            }
            ReceiverCommand::Stall(request) => {
                // The spares withheld: no window takes the keeper's
                // units or gives its spares back, so the ring fills.
                wait_micros(kept.timer, u64::from(request.millis) * 1_000).await;
                let (words, running) = kept
                    .receive
                    .report(up.running, kept.own.hart(), kept.own)
                    .await;
                up.running = running;
                let (standing, _, _) = crate::receive::ring_report(&words);
                answer(id, || service::Stood::Standing(pair::standing_of(standing)))
            }
            // The session's, and what is asked at rest.
            other => answer(id, || refused(other, Refusal::AlreadyUp)),
        };
    }
}

/// What came first in a run's loop.
enum Came {
    Command,
    StopNeeded,
}

/// The second half of a turn, its run up: the window after it and the port's
/// part of the answer.
async fn turned<'x>(
    turning: Turning<'x>,
    waited: StartWaits,
    kept: &mut Kept<'_>,
) -> &'x mut RadioWork {
    let start_micros = micros_since(turning.asked);
    let Turning {
        id,
        sender,
        millis,
        keeper,
        stopped,
        handles,
        asked: _,
    } = turning;
    match kept.window(sender, millis).await {
        Ok(after) => id.answer(Outcome::Turned(PortTurn {
            before: kept.before,
            after: after.to_service(),
            handles: u8::try_from(handles).unwrap_or(u8::MAX),
            stop_micros: stopped,
            keeper,
            start_micros,
            channel_micros: waited.channel,
        })),
        Err((phase, index)) => answer(id, || {
            service::Turned::Failed(service::Failure { phase, index })
        }),
    }
}

/// The channel moved away and home, the ring up: the MAC quiet around the two
/// channels, asked of the session. After a failure the MAC is quiet or did not
/// go idle: the stop's.
async fn moved(up: &mut RingUp<'_>, kept: &mut Kept<'_>) -> Result<service::Moved, Failure> {
    use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::run::Run;
    let away = Ghz2_4Channel::mhz20(AWAY).map_err(|_| (MOVE, 0))?;
    let Run::Up(running) = up.run.now() else {
        return Err((MOVE, 1));
    };
    let asked = kept.cycles.sample();
    let quiet = running
        .quiet_unsent(&kept.cycles)
        .map_err(|busy| (MOVE, 0x10 | u32::from(busy.activity.number())))?;
    let quiet_cycles = kept.cycles.sample().wrapping_sub(asked);
    let began = kept.timer.now();
    for (channel, index) in [(away, 2), (crate::radio::CHANNEL, 3)] {
        kept.questions
            .channel
            .call(channel)
            .await
            .map_err(|_| (MOVE, index))?;
    }
    let _up = quiet.resume();
    Ok(service::Moved::Moved {
        quiet_cycles,
        deaf_micros: crate::radio::micros_between(began, kept.timer.now()),
    })
}

/// One window the host asked for, answered.
async fn window_asked<'x>(
    id: Reply<'x>,
    request: service::Window,
    kept: &mut Kept<'_>,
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
            least_free: crate::receive::least_free(),
            rounds: counts.rounds,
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
        Err((phase, index)) => answer(id, || {
            service::Windowed::Failed(service::Failure { phase, index })
        }),
    }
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
