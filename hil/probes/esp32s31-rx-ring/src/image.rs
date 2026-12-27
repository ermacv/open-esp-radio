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
use crate::apart::apart;
use crate::case_c::{CASES, Case, byte, word_padded};
use crate::own_run::{Cold, Failure, HomePowers};
use crate::own_run::{Questions, StartWaits, begin};
use crate::own_run::{phase, stop_after_edge};
use crate::pair;
use crate::radio::{Identity, PortParts, RadioTimer, TaskTimer, split};
use crate::session::{Ask, Told};
use core::convert::Infallible;
use core::mem::MaybeUninit;
use oer_hil_agent::lent;
use oer_hil_services_radio_pair::{self as service, ReceiverCommand, ReceiverRequest, Refusal};
use oer_ip_espressif_wifi_mac_block::TxPowerTable;
use oer_ip_espressif_wifi_mac_block::receive::{
    FRAME_AT, RxDescriptors, RxRing, RxRingParts, RxTable,
};
use oer_ip_espressif_wifi_mac_block::transmit::Silent;
use oer_portable_machine_riscv::HartCycles;
use oer_portable_memory_dma::arena::{Arena, Handle};
use oer_portable_memory_hand_over::{AffineSpscQueue, Latch};
use oer_portable_memory_placement::{Next, Occupied, Place, Rights, pinned};
use oer_portable_time_contracts_clock::{Clock, Timer};
use oer_portable_time_contracts_settle::SettleCounter as _;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_counter::{Reading, Ticks};
use oer_protocols_ieee80211_contracts_lower_mac::Rest as PortRest;
use oer_protocols_ieee80211_wire::channel::Ghz2_4Channel;
use oer_soc_espressif_esp32s31_composition::{
    Esp32s31,
    console::Binding,
    platform::Entropy,
    start::{Alarm0, Chip, First, StartFault, SystemClock, Time, Timer as AppTimer, Wake0},
};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{link::Link, server::Ended};
use oer_soc_espressif_esp32s31_hal::{
    layouts::DmaWindow,
    peripherals::usb_serial_jtag::ConsoleInterrupt,
    peripherals::{
        efuse::{FactoryIdentity, Interface},
        system_timer::SystimerAlarm1,
        timg0_alarm::Timg0AlarmInterrupt,
    },
    radio::ieee80211::{
        client::{OpenMac, PreparedMac},
        registers::{MacInterruptSeen, MacInterruptSeenSet, WifiRxDmaRegisters},
    },
    system::owner::{MacInterruptEventRegisters, MacPowerInterruptRegisters},
};
use oer_soc_espressif_family_interrupt_table::{Line, Open};
use oer_soc_espressif_family_platform_executor::{LevelLine, LevelNotify, Root, Waits};
use oer_soc_espressif_family_platform_runtime::name;
use oer_soc_espressif_family_radio_ieee80211_receive_keeper as keeper;

/// The ring: sixteen descriptors; the arena's other sixteen buffers
/// are the spares a lent unit is exchanged for. Each buffer is 256 octets
/// a frame's header of 64 before it: case C's 700- and 1 500-octet
/// frames are chains of three and of seven descriptors.
#[cfg(not(any(feature = "small-ring", feature = "buffers-1664")))]
pub(crate) const RING: usize = 16;
/// Six descriptors with `small-ring`: 1 280 bytes in the five that the walker's
/// list has at once, so the sender's broadcast of 1 150 octets, its header's 64
/// before it, is one chain over that whole list.
#[cfg(feature = "small-ring")]
pub(crate) const RING: usize = 6;
/// The decided geometry with `buffers-1664`: thirty-two descriptors of
/// 1 664 octets, one ordinary MPDU a buffer (1 600 octets behind the header),
/// and twenty-four spares, the probe's number for these runs.
#[cfg(feature = "buffers-1664")]
pub(crate) const RING: usize = 32;
/// The arena's geometry, from the arena itself.
/// The phase of a failure of the receive half's places.
const RECEIVE_PHASE: u32 = 12;

const SIZE: usize = <RingRx as oer_portable_memory_dma::arena::Brand>::SIZE;
const BUFFERS: usize = <RingRx as oer_portable_memory_dma::arena::Brand>::COUNT;
pub(crate) const BYTES: usize = BUFFERS * SIZE;
/// A long place: the longest unit joined, its header, then its frame with its
/// FCS and padding.
pub(crate) const COPY: usize = FRAME_AT + 1_600;
/// The longest unit the ring is sized for: the long place on the ring of
/// sixteen; on the ring of six, the walker's list of five but its tail.
#[cfg(not(feature = "small-ring"))]
const RING_LONGEST: usize = COPY;
#[cfg(feature = "small-ring")]
const RING_LONGEST: usize = (RING - 2) * SIZE;

#[cfg(not(feature = "buffers-1664"))]
oer_portable_memory_dma::arena! {
    /// The ring's buffers and the spares.
    pub(crate) RingRx: window DmaWindow, count 32, size 256, floor 56,
        placed by oer_soc_espressif_esp32s31_hal::dma_static
        in block "rx_ring_probe", for OfRx;
}
#[cfg(feature = "buffers-1664")]
oer_portable_memory_dma::arena! {
    /// The ring's buffers and the spares, of the decided geometry.
    pub(crate) RingRx: window DmaWindow, count 56, size 1664, floor 56,
        placed by oer_soc_espressif_esp32s31_hal::dma_static
        in block "rx_ring_probe", for OfRx;
}
oer_soc_espressif_esp32s31_hal::dma_static! {
    static RX_TABLE: RxDescriptors<DmaWindow, RING> = zeroed in block "rx_ring_probe_table", for OfRxTable;
}
/// The rights of the start's places, behind the radio's.
type OfHost = Next<First>;
type OfLink = Next<OfHost>;
type OfAsks = Next<OfLink>;
type OfCommands = Next<OfAsks>;
type OfOutcome = Next<OfCommands>;
type OfStart = Next<OfOutcome>;
type OfTold = Next<OfStart>;
type OfSeen = Next<OfTold>;
type OfFatal = Next<OfSeen>;
/// The rights of the DMA memory, behind them.
type OfSession = Next<OfFatal>;
type OfPort = Next<OfSession>;
type OfRest = Next<OfPort>;
type OfKeeperStart = Next<OfRest>;
type OfKeeperEnd = Next<OfKeeperStart>;
type OfRx = Next<OfKeeperEnd>;
type OfRxTable = Next<OfRx>;
pub(crate) type Ring = RxRing<RingRx, BYTES, RING, WifiRxDmaRegisters>;
static RING_PLACE: static_cell::StaticCell<MaybeUninit<Ring>> = static_cell::StaticCell::new();
/// The radio's domain, for the image's life: the program's first place.
static RADIO: Place<First, MaybeUninit<crate::radio::Radio>> = Place::new(MaybeUninit::uninit());

oer_soc_espressif_family_platform_runtime::interrupt_table! {
    byte: [oer_soc_espressif_esp32s31_hal::system::platform::LineEnable];
    contexts { app: 1; radio_task: 2; keeper: 3; radio_irq: 4; }
    wake: WakeToken = Wake0 => Wake0::enter, line 40, context app, hart 0, Hardware;
    radio: RadioTask = oer_soc_espressif_family_interrupt_table::TaskPart => RadioLevel, line 17, context radio_task, hart 0, Task;
    radio_alarm: RadioAlarm = RadioAlarmPart => radio_alarm, with here, line 18, context radio_irq, hart 0, Hardware;
    // Four words, no state: the handler's ends of its two hand-overs (the latch
    // of causes, the queue of the first fatal word) and the pends of the keeper and
    // of this task.
    wifi: WifiIrq = WifiPart => wifi_interrupt, with here, line 19, context radio_irq, hart 0, Hardware, words 4;
    keeper: KeeperTask = oer_soc_espressif_family_interrupt_table::TaskPart => crate::receive::KeeperLevel, line 20, context keeper, hart 0, Task;
    console_usb: ConsoleUsb = ConsoleInterrupt => crate::image::on_usb, line 41, context app, hart 0, Hardware;
    app_alarm: AppAlarm = Alarm0<SystimerAlarm1> => Alarm0::enter, line 42, context app, hart 0, Hardware;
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
pub type RadioWork = lent::Asks<'static, 'static, ReceiverCommand, Outcome, RadioNotify>;

/// What the radio level's task is started with, and what its end gives
/// back whole: a second start takes exactly what the first took.
pub struct RadioStart {
    parts: PortParts,
    questions: Questions<RadioNotify>,
    ring: RingParts,
    work: RadioWork,
    alarm: RadioAlarmProgram,
    /// What the level's timer reads.
    clock: SystemClock,
}

/// TIMG0 T0 as the radio task's alarm.
pub type RadioAlarmProgram = oer_soc_espressif_esp32s31_composition::level_alarm::Timg0LevelAlarm;

oer_soc_espressif_family_platform_executor::level_task! {
    RadioLevel: RadioTask, Esp32s31 {
        start: Occupied<'static, RadioStart>,
        future: SessionRun,
        output: Occupied<'static, RadioStart>,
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
static ALARMED_AT: crate::stamp::Stamp = crate::stamp::Stamp::new();

/// TIMG0 T0's handler: its alarm acknowledged, the radio task pended.
pub fn radio_alarm(
    alarm: &mut RadioAlarmPart,
    here: oer_soc_espressif_family_interrupt_table::Here<'_, RadioAlarm>,
) -> oer_soc_espressif_family_interrupt_table::Leaves {
    ALARMED_AT.set(oer_portable_machine_riscv::cycle32());
    ALARMS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    if alarm.part.acknowledge().pending {
        alarm.pend.from_handler(&here);
    }
    oer_soc_espressif_family_interrupt_table::Leaves::Over
}
/// The radio task's pend by the MAC handler, for a fatal assertion: this image starts no chain.
pub type RadioFromWifi = oer_soc_espressif_family_interrupt_table::Pend<
    RadioTask,
    WifiIrq,
    WakeToken,
    oer_soc_espressif_esp32s31_hal::system::platform::LinePend<'static, 0, 17>,
    0,
>;
/// The MAC bank's events with what their handler raises: the receive
/// port's `MacRaise` over the keeper's pend and the radio task's.
pub type WifiPart = oer_soc_espressif_family_interrupt_table::WithPend<
    MacInterruptEventRegisters,
    oer_soc_espressif_esp32s31_drivers_radio_ieee80211::MacRaise<
        crate::receive::KeeperPend,
        RadioFromWifi,
    >,
>;
/// What the MAC handler raised, as the window takes it.
pub type MacSeen = oer_soc_espressif_esp32s31_drivers_radio_ieee80211::MacSeen;

/// The latch of what the MAC handler saw, and its first fatal word: a
/// queue of depth one, which keeps the first word sent until its reader
/// takes it.
static MAC_SEEN: Place<OfSeen, Latch<MacInterruptSeenSet>> = Place::new(Latch::new());
static MAC_FATAL: Place<OfFatal, AffineSpscQueue<u32, 1>> = Place::new(AffineSpscQueue::new());

/// The MAC handler's entries and its longest run in CPU cycles, from its
/// first statement to its last: the probe's own record, taken by each
/// window.
static MAC_ENTRIES: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static MAC_LONGEST: crate::cells::Longest = crate::cells::Longest::new();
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
    entered: Reading<HartCycles, u64>,
    /// Whether a sample of this entry held a receive cause.
    receive: core::cell::Cell<bool>,
}

impl oer_soc_espressif_esp32s31_drivers_radio_ieee80211::MacEvents for Causes<'_> {
    /// The sample with what it holds, told once for the counts and for the handler.
    type Status = (
        <MacInterruptEventRegisters as oer_soc_espressif_esp32s31_drivers_radio_ieee80211::MacEvents>::Status,
        MacInterruptSeenSet,
    );
    type Cleared =
        <MacInterruptEventRegisters as oer_soc_espressif_esp32s31_drivers_radio_ieee80211::MacEvents>::Cleared;

    fn status(&self) -> Self::Status {
        use core::sync::atomic::Ordering::Relaxed;
        let status =
            oer_soc_espressif_esp32s31_drivers_radio_ieee80211::MacEvents::status(&*self.events);
        // The look behind a clear, which finds nothing but for an event that came meanwhile.
        if status.is_empty() {
            return (status, MacInterruptSeenSet::EMPTY);
        }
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
            self.receive.set(true);
        }
        (status, seen)
    }

    fn seen((_, seen): &Self::Status) -> MacInterruptSeenSet {
        *seen
    }

    fn acknowledge(&mut self, (status, _): Self::Status) -> Self::Cleared {
        oer_soc_espressif_esp32s31_drivers_radio_ieee80211::MacEvents::acknowledge(
            self.events,
            status,
        )
    }

    fn behind(
        (status, _): &Self::Status,
        cleared: Self::Cleared,
    ) -> oer_soc_espressif_esp32s31_drivers_radio_ieee80211::Behind {
        <MacInterruptEventRegisters as oer_soc_espressif_esp32s31_drivers_radio_ieee80211::MacEvents>::behind(status, cleared)
    }

    fn raw_word(&self) -> u32 {
        oer_soc_espressif_esp32s31_drivers_radio_ieee80211::MacEvents::raw_word(&*self.events)
    }
}

/// The MAC bank's handler: the receive port's (`wifi_interrupt`), which
/// pends the keeper from this handler's witness; around it the probe's own
/// record of the handler's entries and its longest run.
pub fn wifi_interrupt(
    part: &mut WifiPart,
    here: oer_soc_espressif_family_interrupt_table::Here<'_, WifiIrq>,
) -> oer_soc_espressif_family_interrupt_table::Leaves {
    use core::sync::atomic::Ordering::Relaxed;
    let entered = oer_portable_machine_riscv::cycle64();
    let mut causes = Causes {
        events: &mut part.part,
        entered,
        receive: core::cell::Cell::new(false),
    };
    let leaves = oer_soc_espressif_esp32s31_drivers_radio_ieee80211::wifi_interrupt(
        &mut causes,
        &mut part.pend,
        here,
    );
    MAC_ENTRIES.fetch_add(1, Relaxed);
    let left = oer_portable_machine_riscv::cycle32();
    MAC_LONGEST.with(left.since(entered.low()));
    if causes.receive.get() {
        crate::receive::stamps::exit(left);
    }
    leaves
}

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// The console, whose interrupt raises its endpoint's signal.
    static CONSOLE: Binding = Binding::new::<ConsoleUsb, WakeToken>(), in critical_data "console_usb";
}

/// The console's handler.
fn on_usb(part: &mut ConsoleInterrupt) -> oer_soc_espressif_family_interrupt_table::Leaves {
    CONSOLE.interrupt(part)
}

oer_soc_espressif_esp32s31_composition::entry!(main);

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

/// Bring the probe up and run it for good.
fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let last = chip.last();
    let (chip, interrupts, hart) = chip.adopt(InterruptTable)?;
    let on_hart = hart.on_hart();
    let factory = FactoryIdentity::read(chip.efuse);
    let station = factory.address(Interface::Station);
    let ap = factory.address(Interface::AccessPoint);
    let (radio_place, rights) = chip.rights.next();
    let (host, rights) = rights.next();
    let (link, rights) = rights.next();
    let (asks, rights) = rights.next();
    let (commands, rights) = rights.next();
    let (outcome, rights) = rights.next();
    let (level_start, rights) = rights.next();
    let (told, rights) = rights.next();
    let (seen, rights) = rights.next();
    let (fatal, rights) = rights.next();
    let (session_place, rights) = rights.next();
    let (port, rights) = rights.next();
    let (rest, rights) = rights.next();
    let (keeper_start, rights) = rights.next();
    let (keeper_end, dma) = rights.next();
    // The radio's level task has a timer of its own (TIMG0 T0).
    let time = Time::start(chip.system_timer)?;
    let waits = Waits::new();
    let own = hart.waits(&waits, time.clock, interrupts.app_alarm, time.alarm1);
    // The MAC bank's events bound to their handler above the radio task, its line closed until a
    // run listens; no line routes the power bank.
    let oer_soc_espressif_esp32s31_hal::system::owner::WifiInterruptBanks {
        mac_events,
        power: power_irq,
    } = chip.wifi_interrupts;
    let pend_lines = chip.pend_lines;
    // The receive keeper's level task (P3): its line bound disabled; its
    // pend by the MAC handler above it and by the radio task below it.
    let (keeper_line, keeper_resting, keeper_bound) =
        oer_soc_espressif_family_platform_executor::level::bind::<
            crate::receive::KeeperLevel,
            _,
            0,
            _,
        >(hart.router(), interrupts.keeper);
    let software = chip.software_interrupts;
    // The radio level's task: its line bound disabled, TIMG0 T0's
    // interrupt bound to its handler above it.
    let (mut radio_line, resting, radio_bound) =
        oer_soc_espressif_family_platform_executor::level::bind::<RadioLevel, _, 0, _>(
            hart.router(),
            interrupts.radio,
        );
    let (mac_raise, mac_seen) = oer_soc_espressif_esp32s31_drivers_radio_ieee80211::mac_hand_over(
        MAC_SEEN.take(seen),
        MAC_FATAL.take(fatal),
        crate::receive::KeeperPend::of_task(&keeper_bound, pend_lines.line::<20>()),
        RadioFromWifi::of_task(&radio_bound, pend_lines.line::<17>()),
    );
    let wifi_line = hart.router().bind(
        interrupts.wifi,
        WifiPart {
            part: mac_events,
            pend: mac_raise,
        },
    );
    let alarm_line = hart.router().bind(
        interrupts.radio_alarm,
        RadioAlarmPart {
            part: chip.timg0_alarm.interrupt,
            pend: RadioPend::of_task(&radio_bound, pend_lines.line::<17>()),
        },
    );
    let alarm = RadioAlarmProgram::new(chip.timg0_alarm.program, alarm_line, &on_hart);
    let pend = RadioPend::of_task(&radio_bound, pend_lines.line::<17>());
    let asked = RadioNotify::new(RadioPend::of_task(&radio_bound, pend_lines.line::<17>()));
    let mut entropy = Entropy::new(chip.entropy, chip.cycles);
    let boot = oer_hil_agent::boot_identity(&mut entropy)?;
    let seed = entropy.random().map_err(|_| name!("entropy"; 32))?;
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
        crate::receive::KeeperPlaces {
            start: KEEPER_START.take(keeper_start),
            end: KEEPER_END.take(keeper_end),
        },
    );
    let (_clocks, shares) = chip.clocks.running();
    let mut console = CONSOLE.device(
        hart.router(),
        chip.console,
        interrupts.console_usb,
        shares.console,
    );
    let console_hart = hart.on_hart();
    // The adopted rate's cycles of one microsecond, for the hand-over's
    // answer.
    let cycles_per_micro = chip
        .cycles
        .cycles(oer_portable_time_contracts_settle::SettleLimit::constant::<1>());
    // The owner's cold snapshot, read before the radio is split between its
    // two tasks.
    let HostPlace { writer, cold } = HOST.take(host);
    {
        let observed = chip.radio.observe_power();
        let platform = chip.radio.observe_platform_clocks(&observed.1);
        let agc_disable = pair::agc_disable(&chip.radio, &observed.1);
        pair::cold(
            cold,
            last.cause().code().get(),
            observed,
            chip.radio.observe_sensor_power_word(),
            agc_disable,
            platform,
            (console.compare(), pair::debugger_attached()),
        );
    }
    let mut observing = Observing { cold };
    let identity = Identity {
        seed,
        station,
        ap,
        slow_clock: oer_soc_espressif_esp32s31_composition::slow_clock_period()?,
    };
    let (session, parts) = split(
        RADIO.take(radio_place),
        chip.radio,
        power_irq,
        identity,
        chip.cycles,
    );
    let notify = || RadioNotify::new(RadioPend::of_task(&radio_bound, pend_lines.line::<17>()));
    let (link, mut session_link) = LINK.take(link).write(Link::new(notify)).split();
    let (asks, mut inbox) = ASKS.take(asks).split();
    let (commands, work) = COMMANDS.take(commands).write(lent::exchange(asked)).split();
    let commands = lent::Line::new(commands, lent::Blank::new(OUTCOME.take(outcome)));
    // The acceptance point: the radio level's task started, its line
    // enabled; its first entry comes once interrupts are enabled.
    start_level(
        (&mut radio_line, resting, &on_hart),
        (
            dma,
            (mac_seen, wifi_line),
            keeper,
            (PORT.take(port), REST.take(rest)),
        ),
        START.take(level_start),
        |ring| RadioStart {
            parts,
            questions: Questions::new(link),
            ring,
            work,
            alarm,
            clock: time.clock,
        },
    )?;
    let mut owner = Owner {
        commands,
        session: lent::Line::new(asks, lent::Blank::new(TOLD.take(told))),
        identity,
        cycles: chip.cycles,
        cycles_per_micro,
        radio: radio_line,
        pend,
        hart: on_hart,
        timer: own.timer(),
    };
    let timer = own.timer();
    // The radio's session, a root of its own that never ends.
    let session_place = SESSION.take(session_place);
    pinned!(
        life = crate::session::life(
            session,
            session_place,
            &mut session_link,
            &mut inbox,
            last.cause().code().get(),
            (&timer, time.clock),
        )
    );
    pinned!(session = async { match life.await {} });
    // The console, which hands each request to the radio level's worker through the mailbox and
    // writes the worker's answers. Its future is pinned where it is made; the root holds a
    // pointer to it, and ends in `()` by its type, though `serve` never ends.
    let console_timer = own.timer();
    pinned!(
        host = async {
            let mut console = console.on(&console_hart, &console_timer).await;
            oer_hil_agent::serve::<ReceiverRequest, _, _>(
                console.stream(),
                boot,
                &last,
                IMAGE,
                oer_hil_agent::Mount {
                    writer,
                    observer: &mut observing,
                    commander: &mut owner,
                    lanes: &mut oer_hil_agent::lanes::Lanes::none(),
                },
            )
            .await;
        }
    );
    hart.run(
        own,
        chip.watchdogs.rtc,
        software.line0,
        interrupts.wake,
        software.irq0,
        (Root::new(host), Root::new(session)),
    )
}

/// What the ring's parts are claimed from.
type RingClaim = (
    Rights<OfRx>,
    (MacSeen, Line<WifiIrq>),
    KeeperClaim,
    (
        &'static mut MaybeUninit<PortStored>,
        &'static mut MaybeUninit<RingRest>,
    ),
);

/// Claim the ring's parts, once an image, and start the radio level's task with them: in a frame of
/// its own, where what is handed over lies no longer than that.
#[inline(never)]
fn start_level(
    (line, resting, hart): (
        &mut RadioLine,
        oer_soc_espressif_family_platform_executor::Resting<RadioLevel>,
        &oer_portable_machine_riscv::OnHart<0>,
    ),
    (dma, seen, keeper, (stored, lies)): RingClaim,
    place: &'static mut MaybeUninit<RadioStart>,
    with: impl FnOnce(RingParts) -> RadioStart,
) -> Result<(), StartFault> {
    let ring = RingParts::claim(
        dma,
        seen,
        keeper,
        (stored.write(PortStored::default()), lies),
    )
    .map_err(|_| name!("ring"; 32))?;
    line.start(resting, Occupied::fill(place, with(ring)), hart);
    Ok(())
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
    headers: u32,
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
    /// MEASURE (768): the sender's Beacons and Probe Responses.
    stamped: u16,
    stamps: heapless::Vec<service::Stamp, { service::WINDOW_STAMPS }>,
    sender: [u8; 6],
}

impl AirMarks {
    fn clear(&mut self) {
        self.seen = 0;
        self.kept.clear();
        self.stamped = 0;
        self.stamps.clear();
    }

    /// MEASURE (768).
    fn stamp(&mut self, header: &[u8; FRAME_AT], frame: &[u8]) {
        let kind = frame.first().copied().unwrap_or(0);
        // A protected QoS Data frame's body, behind its header of 26 octets and the CCMP header.
        let sealed = kind == 0x88 && frame.get(1).is_some_and(|second| second & 0x40 != 0);
        let at = if sealed { 34 } else { 24 };
        if !(matches!(kind, 0x80 | 0x50) || sealed)
            || frame.get(10..16) != Some(self.sender.as_slice())
        {
            return;
        }
        let (Some(sequence), Some(timestamp), Some(local)) = (
            frame.get(22..24).and_then(|two| two.first_chunk::<2>()),
            frame
                .get(at..at + 8)
                .and_then(|eight| eight.first_chunk::<8>()),
            header.get(12..16).and_then(|four| four.first_chunk::<4>()),
        ) else {
            return;
        };
        self.stamped = self.stamped.saturating_add(1);
        // Those past the list are counted alone.
        let _kept = self.stamps.push(service::Stamp {
            kind,
            sequence: u16::from_le_bytes(*sequence),
            timestamp: u64::from_le_bytes(*timestamp),
            local: u32::from_le_bytes(*local),
        });
    }

    fn stamps(&self, page: u8) -> service::Stamped {
        service::Stamped::Page {
            seen: self.stamped,
            stamps: self
                .stamps
                .iter()
                .skip(usize::from(page).saturating_mul(service::PAGE_STAMPS))
                .take(service::PAGE_STAMPS)
                .copied()
                .collect(),
        }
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
            headers: self.headers,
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
            None => rounds.first_micros = crate::own_run::micros_between(self.opened, now),
            Some(last) => {
                rounds.longest_gap_micros = rounds
                    .longest_gap_micros
                    .max(crate::own_run::micros_between(last, now));
            }
        }
    }
}

/// What a window takes of the MAC handler's: each round's latch, the first
/// fatal word kept, and at its end the handler's own record.
trait TakeInterrupts {
    fn take_round(&mut self, seen: &mut MacSeen) -> Result<(), Failure>;
    fn take_record(&mut self);
}

impl TakeInterrupts for service::Interrupts {
    /// One round's take: each member it holds counted once. An entry that saw nothing, or a cause
    /// that stands, left the handler's line closed: the window fails.
    fn take_round(&mut self, seen: &mut MacSeen) -> Result<(), Failure> {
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
        if taken.contains(MacInterruptSeen::Standing) || taken.contains(MacInterruptSeen::Nothing) {
            return Err((RECEIVE_PHASE, 4));
        }
        Ok(())
    }

    /// The handler's entries and its longest run since the last take.
    fn take_record(&mut self) {
        use core::sync::atomic::Ordering::Relaxed;
        self.entries = MAC_ENTRIES.swap(0, Relaxed);
        self.longest_cycles = MAC_LONGEST.take().count();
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
    let length_agrees = word_padded(FRAME_AT + length) == FRAME_AT + written;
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

/// The recipient's Block Ack agreement with `sender` in the entry of the MAC that `request`
/// names, opened or closed as it asks: the entry after the opening, or before the removal.
fn agreement<Q>(
    access: &mut oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::OpenAccess<
        oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::Chip,
        Q,
    >,
    sender: [u8; 6],
    request: service::Agreement,
) -> service::Agreed {
    use oer_ip_espressif_wifi_mac_block::{MacRxAgreementIndex, MacRxAgreementWindow};
    use oer_portable_values_bounded::bits::U32;
    use oer_soc_espressif_esp32s31_hal::types::MacInterface;
    let mut hal = access.wifi_mac_hal();
    let (service::Agreement::Open { entry, .. }
    | service::Agreement::Close { entry }
    | service::Agreement::OpenAsAccessPoint { entry, .. }
    | service::Agreement::CloseAsAccessPoint { entry }) = request;
    let Some(entry) = MacRxAgreementIndex::try_from_byte(entry) else {
        return service::Agreed::Refused(Refusal::NoSuchWindow);
    };
    let asked = |tid: u8, start: u16, window: u8| {
        let window = U32::new(window.into()).ok()?;
        Some((
            U32::new(tid.into()).ok()?,
            U32::new(start.into()).ok()?,
            MacRxAgreementWindow::new(window)?,
        ))
    };
    match request {
        service::Agreement::Open {
            tid, start, window, ..
        } => {
            let Some((tid, start, window)) = asked(tid, start, window) else {
                return service::Agreed::Refused(Refusal::NoSuchWindow);
            };
            let station = MacInterface::Station;
            hal.program_rx_block_ack_entry(entry, station, sender, tid, start, window);
        }
        service::Agreement::OpenAsAccessPoint {
            address,
            tid,
            start,
            window,
            ..
        } => {
            let Some((tid, start, window)) = asked(tid, start, window) else {
                return service::Agreed::Refused(Refusal::NoSuchWindow);
            };
            let ap = MacInterface::AccessPoint;
            hal.program_interface_address(ap, address);
            hal.configure_access_point_receive_policy(address);
            hal.program_extra_softap_rx_block_ack_entry(entry, ap, sender, tid, start, window);
            return service::Agreed::AsAccessPoint;
        }
        service::Agreement::CloseAsAccessPoint { .. } => {
            hal.delete_extra_softap_rx_block_ack_entry(entry);
            hal.disable_access_point_receive_policy();
            return service::Agreed::AsAccessPoint;
        }
        service::Agreement::Close { .. } => {}
    }
    let held = hal.rx_block_ack_entry_snapshot(entry);
    if matches!(request, service::Agreement::Close { .. }) {
        hal.delete_rx_block_ack_entry(entry);
    }
    service::Agreed::Entry(service::AgreementEntry {
        live: if held.enabled {
            service::EntryIs::Live
        } else {
            service::EntryIs::Empty
        },
        tid: held.tid.to_u8(),
        window: held.window.to_u8(),
        current: held.current_sequence.to_u16(),
        loaded: held.loaded_start_sequence.to_u16(),
        bitmap: held.bitmap_status,
    })
}

/// What a window serves with: the port's ends, the arena its buffers lie
/// in, the MAC handler's latch, the two addresses and the hart's proof.
struct Service<'a> {
    receive: &'a mut crate::receive::Receive,
    running: &'a mut crate::receive::Running,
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
        .ok_or((RECEIVE_PHASE, 0))?;
    let mut counts = Counts::default();
    let mut pace = Pace {
        opened,
        last: None,
        units: None,
    };
    let Service {
        receive,
        running,
        arena,
        seen,
        station,
        sender,
        own,
    } = service;
    let hart = own.hart();
    let (arena, station, sender) = (*arena, *station, *sender);
    loop {
        // It stands until the stop: one, however often it is asked.
        counts.indications = u32::from(receive.needs_stop(running).is_raised());
        let mut back = false;
        while let Ok(down) = receive.ends.down.try_receive() {
            back = true;
            match down {
                keeper::Down::Rebound { buffer, len } => {
                    let len = len.get();
                    counts.singles = counts.singles.saturating_add(1);
                    let header = arena.floor(&buffer).copy::<FRAME_AT>();
                    let frame = arena.bytes(&buffer);
                    let seen = check(frame, len, station, sender);
                    if let Seen::Foreign = seen {
                        name(&mut counts, frame, len, service::UnitKind::Single);
                    }
                    take(&mut counts, marks.as_deref_mut(), (&header, frame), &seen);
                    tally(seen, &mut counts);
                    receive.ends.spares.put(buffer);
                }
                keeper::Down::Joined { place, len } => {
                    counts.chains = counts.chains.saturating_add(1);
                    // The unit from its first octet: its header, its frame.
                    let (header, frame) = place
                        .get(..len.get())
                        .and_then(<[u8]>::split_first_chunk::<FRAME_AT>)
                        .ok_or((RECEIVE_PHASE, 3))?;
                    let seen = check(frame, frame.len(), station, sender);
                    if let Seen::Foreign = seen {
                        name(&mut counts, frame, frame.len(), service::UnitKind::Joined);
                    }
                    if let Some(record) = chains.as_deref_mut() {
                        record.chain(&seen);
                    }
                    take(&mut counts, marks.as_deref_mut(), (header, frame), &seen);
                    tally(seen, &mut counts);
                    if receive.ends.places.try_send(place).is_err() {
                        // A slot for every place: not a case.
                        return Err((RECEIVE_PHASE, 2));
                    }
                }
            }
        }
        if back {
            // The keeper raises this task for what it sends down of it.
            let _: PortRest = receive.went_up(running, hart);
        }
        counts.interrupts.take_round(seen)?;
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

/// What a unit, checked as `seen`, adds from its receive header: a rebound
/// unit's and a joined one's lie the same.
fn take(
    counts: &mut Counts,
    mut marks: Option<&mut AirMarks>,
    (header, frame): (&[u8; FRAME_AT], &[u8]),
    seen: &Seen,
) {
    if let Some(marks) = marks.as_deref_mut() {
        marks.stamp(header, frame);
    }
    match seen {
        Seen::Foreign => {}
        Seen::Group { mark } => {
            if let (Some(marks), Some(mark)) = (marks, *mark) {
                marks.take(mark);
            }
        }
        Seen::Sender { .. } | Seen::Pattern { .. } => {
            rate(counts, header);
            told(counts, header, frame);
        }
        Seen::Stream { .. } => {
            rate(counts, header);
            came(&mut counts.stream, header);
            told(counts, header, frame);
        }
    }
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
fn rate(counts: &mut Counts, header: &[u8; FRAME_AT]) {
    use oer_ip_espressif_wifi_mac_block::MacLegacyRate;
    use oer_portable_values_bounded::bits::U32;
    use oer_soc_espressif_esp32s31_hal::layouts::WifiRxControlPrefix;
    let Some(prefix) = header.first_chunk::<{ WifiRxControlPrefix::SIZE }>() else {
        return;
    };
    let prefix = WifiRxControlPrefix::new(prefix);
    counts
        .signal
        .count(i8::from_le_bytes([prefix.rssi().value()]));
    let code = U32::field::<0>(u32::from(prefix.rate().rate()));
    let at = match MacLegacyRate::from_code(code) {
        Some(MacLegacyRate::Ofdm6M) => &mut counts.rates.ofdm_6m,
        Some(MacLegacyRate::Ofdm54M) => &mut counts.rates.ofdm_54m,
        _ => &mut counts.rates.other,
    };
    *at = at.saturating_add(1);
}

/// Whether the port vouches for the unit by its header: a state of success, and lengths that agree
/// with what the ring gave. A tail that came after the copy leaves an earlier unit's.
fn told(counts: &mut Counts, header: &[u8; FRAME_AT], frame: &[u8]) {
    use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::received;
    let vouched = received::frame(
        header,
        oer_ip_espressif_wifi_mac_receive_order::FrameBytes::new(frame.len()),
    );
    counts.headers = counts.headers.saturating_add(u32::from(vouched.is_err()));
}

/// How a `stream` frame came, by its receive header: kept of the first, and
/// of a later one counted where its format or its HE-SIG-A1 is another. An
/// HT PPDU's HT-SIG holds its length, which is each PPDU's own.
fn came(units: &mut service::StreamUnits, header: &[u8; FRAME_AT]) {
    use oer_protocols_ieee80211_contracts_lower_mac::{Aggregation, RxEvidence};
    use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::received;
    use oer_soc_espressif_esp32s31_hal::layouts::{
        WifiRxControlPrefix, wifi_rx_control_prefix::bb_format::BbFormat,
    };
    let Some(header) = header.first_chunk::<{ WifiRxControlPrefix::SIZE }>() else {
        return;
    };
    let prefix = WifiRxControlPrefix::new(header);
    let air = service::UnitAir {
        format: match prefix.bb_format().bb_format_variant() {
            Some(BbFormat::DsssCck) => service::UnitFormat::DsssCck,
            Some(BbFormat::Ofdm) => service::UnitFormat::Ofdm,
            Some(BbFormat::Ht) => service::UnitFormat::Ht,
            Some(BbFormat::HeSu) => service::UnitFormat::HeSu,
            Some(_) | None => service::UnitFormat::Other(prefix.bb_format().bb_format()),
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
    pinned!(mut due = timer.wait_until(end));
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
        cycles.cycles(oer_portable_time_contracts_settle::SettleLimit::constant::<1>());
    let micros = u64::from(request.micros);
    let mut waits = heapless::Vec::new();
    let idle_before = idle_now();
    for _ in 0..usize::from(request.count).min(service::LEVEL_WAITS) {
        let alarms = ALARMS.load(Relaxed);
        // An alarm before this wait is none of its own.
        let _earlier = ALARMED_AT.take();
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
                pinned!(mut first = timer.wait_until(half));
                pinned!(mut last = timer.wait_until(full));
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
                    pinned!(mut first = timer.wait_until(half));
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
            systimer_micros: ended.saturating_duration_since(began).record_micros(),
            cycles: ended_cycles.since(began_cycles).count(),
            alarm_to_poll_cycles: ALARMED_AT
                .take()
                .map(|alarmed| ended_cycles.since(alarmed).count()),
            alarms: ALARMS.load(Relaxed).wrapping_sub(alarms),
        });
    }
    let idle_after = idle_now();
    service::LevelWaited::Waited {
        waits,
        cycles_per_micro: cycles_per_micro.count(),
        idle: idle_before
            .zip(idle_after)
            .map(|(before, after)| service::IdleSpan {
                wakes: after.wakes.wrapping_sub(before.wakes),
                micros: after.idle.saturating_sub(before.idle).record_micros(),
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
pub(crate) async fn wait_micros(timer: &impl Timer, micros: u64) {
    if let Some(at) = timer.now().checked_add(Duration::from_micros(micros)) {
        timer.wait_until(at).await;
    }
}

/// The microseconds since `since`.
fn micros_since(clock: &impl Clock, since: Instant) -> u32 {
    clock.now().saturating_duration_since(since).record_micros()
}

// ---------------------------------------------------------------- host

oer_protocols_hil_agent::image_keys! {
    /// The receiver: the base module and the receiver's requests.
    KEYS = [ReceiverRequest]
}

/// What the receiver announces in its Hello.
const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image {
    keys: KEYS,
    well: oer_hil_agent::SaysWell::Link,
};

/// What the console keeps where it lies: the console's writer, and the
/// cold snapshot, which the start fills before the console runs.
struct HostPlace {
    writer: oer_hil_agent::Writer,
    cold: pair::Readings,
}

static HOST: Place<OfHost, HostPlace> = Place::new(HostPlace {
    writer: oer_hil_agent::Writer::new(),
    cold: pair::Readings::new(),
});

/// What the radio level's task gives for a command: one variant an
/// endpoint's answer, a refusal included. It is made in its maker's frame and
/// copied once, a payload, into its place, where the owner reads it.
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
    Marked(service::Marked),
    Stamped(service::Stamped),
    KeyHeld(service::KeyHeld),
}

impl From<service::Agreed> for Answer {
    fn from(answer: service::Agreed) -> Self {
        Self::Agreed(answer)
    }
}

impl From<service::KeyHeld> for Answer {
    fn from(answer: service::KeyHeld) -> Self {
        Self::KeyHeld(answer)
    }
}

impl From<service::Stamped> for Answer {
    fn from(answer: service::Stamped) -> Self {
        Self::Stamped(answer)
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
    taken: crate::cells::Handed,
    answering: crate::cells::Handed,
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
            Self::Marked(answer) => frame.write(answer),
            Self::Stamped(answer) => frame.write(answer),
            Self::KeyHeld(answer) => frame.write(answer),
        }
    }
}

/// The radio's owner, running on the application's level: the console calls
/// it for each command, and it commands the radio level's task through the
/// radio's hand-over, whose asking end it holds alone.
pub(crate) struct Owner<'t> {
    commands: lent::Line<'static, 'static, ReceiverCommand, Outcome, RadioNotify>,
    /// The application's questions of the radio's session.
    session: lent::Line<'static, 'static, Ask, Told>,
    identity: Identity,
    /// The radio level's task, running: its retirement is the owner's.
    radio: RadioLine,
    /// The owner's own pend of the radio level's line: a restart's late
    /// pend and its control.
    pend: RadioPend,
    /// The proof that the owner runs on hart 0, the radio level's.
    hart: oer_portable_machine_riscv::OnHart<0>,
    /// The application level's timer, by which a restart settles.
    timer: AppTimer<'t>,
    /// The hart's cycle counter, a copy as the drivers have theirs: the
    /// hand-over's two ends are on this hart.
    cycles: oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
    /// The adopted rate's cycles of one microsecond, rounded up.
    cycles_per_micro: Ticks<HartCycles>,
}

/// A command's answer: where the port's or the session's task laid it, the port's with what the
/// session adds, or the owner's own.
pub(crate) enum Given<'c> {
    Lies(&'c Answer),
    BroughtUp(Identity, &'c StartWaits, &'c service::BroughtUpPhy),
    Turned(&'c PortTurn, &'c crate::session::TurnRead),
    Stopped(&'c service::Stopped),
    TakenDown(service::TakenDown),
    HandedOver(service::HandedOver),
    Restarted(service::LevelRestarted),
}

impl oer_hil_agent::serve::Answer for Given<'_> {
    fn write<'f>(
        &self,
        frame: oer_hil_agent::serve::Frame<'f>,
    ) -> oer_hil_agent::serve::Written<'f> {
        match self {
            Self::Lies(answer) => answer.write(frame),
            Self::BroughtUp(identity, waited, phy) => frame.write(&service::BroughtUp::Up {
                station: identity.station,
                ap: identity.ap,
                lent_micros: waited.lent,
                channel_micros: waited.channel,
                phy: Some(**phy),
            }),
            Self::Turned(turn, read) => frame.write(&service::Turned::Turned {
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
            }),
            Self::Stopped(answer) => frame.write(*answer),
            Self::TakenDown(answer) => frame.write(answer),
            Self::HandedOver(answer) => frame.write(answer),
            Self::Restarted(answer) => frame.write(answer),
        }
    }
}

impl<'t> oer_hil_agent::serve::Run<Owner<'t>> for ReceiverCommand {
    type Answer<'c>
        = Given<'c>
    where
        Owner<'t>: 'c;
    type Trap = core::convert::Infallible;
    async fn run<'c>(
        self,
        owner: &'c mut Owner<'t>,
    ) -> oer_hil_agent::serve::Ran<Given<'c>, Self::Trap> {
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
                Told::Answer(answer) => Ok((Given::Lies(answer), After::Nothing)),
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
            // The port stopped, or refused to: the PHY goes down, as `taking` says for a take-down.
            Outcome::Answer(Answer::Stopped(stopped)) => match taking {
                None => {
                    if let service::Stopped::Stopped { .. } = stopped {
                        let _released = owner.session.call(Ask::Release).await;
                    }
                    Given::Stopped(stopped)
                }
                Some(kind) => Given::TakenDown(taken_down(&mut owner.session, kind, stopped).await),
            },
            Outcome::Answer(answer) => Given::Lies(answer),
            // What the session adds to it is asked for beside it.
            Outcome::Started(waited) => match owner.session.call(Ask::BroughtUp).await {
                Told::BroughtUp(phy) => Given::BroughtUp(owner.identity, waited, phy),
                _ => return Err(Unanswered),
            },
            Outcome::Turned(turn) => match owner.session.call(Ask::Turned).await {
                Told::Turned(read) => Given::Turned(turn, read),
                _ => return Err(Unanswered),
            },
            // The radio level's task ended at rest: the owner retires it and
            // starts it again with what it gave back.
            Outcome::Ending => {
                let Some(disabled) = restart else {
                    return Err(Unanswered);
                };
                let pend = &owner.pend;
                let restarted = crate::restart::restart(
                    &mut owner.radio,
                    &owner.timer,
                    &owner.hart,
                    |hart| pend.from_task(hart),
                    &POLLS,
                    disabled,
                )
                .await;
                Given::Restarted(restarted)
            }
            Outcome::Marks(Marks { taken, answering }) => {
                let (taken, answering) = (taken.reading(), answering.reading());
                Given::HandedOver(service::HandedOver::Spans {
                    down: taken.since(asked).count(),
                    held: answering.since(taken).count(),
                    up: answered.since(answering).count(),
                    cycles_per_micro: owner.cycles_per_micro.count(),
                })
            }
        };
        Ok((answer, After::Nothing))
    }
}

/// The PHY down as `kind` asks, behind the port's stop.
async fn taken_down(
    session: &mut lent::Line<'static, 'static, Ask, Told>,
    kind: service::TakeDownKind,
    stopped: &service::Stopped,
) -> service::TakenDown {
    let keeper = match stopped {
        service::Stopped::Stopped { keeper, .. } => keeper.unwrap_or_default(),
        service::Stopped::Refused(refusal) => return service::TakenDown::Refused(*refusal),
        service::Stopped::Failed(failure) => return service::TakenDown::Failed(*failure),
    };
    match session.call(Ask::TakeDown(kind)).await {
        Told::TakenDown(taken) => service::TakenDown::Down {
            record: taken.record,
            cycles: taken.cycles.count(),
            polls: taken.polls,
            finished: taken.finished,
            keeper,
        },
        Told::Refused(refusal) => service::TakenDown::Refused(*refusal),
        _ => service::TakenDown::Failed(service::Failure {
            phase: TAKE_DOWN,
            index: 1,
        }),
    }
}

/// What the radio's owner gives at once: its cold snapshot, read at the
/// composition before the radio's parts went to the radio level's task.
pub(crate) struct Observing {
    cold: &'static pair::Readings,
}

impl service::ReceiverObserver for Observing {
    fn snapshot_cold(&mut self, request: service::SnapshotCold) -> service::SnapshotPage {
        pair::page(self.cold, request.page)
    }
}

/// The radio's hand-over between its owner and the radio level's task.
static COMMANDS: Place<
    OfCommands,
    MaybeUninit<lent::Lent<'static, ReceiverCommand, Outcome, RadioNotify>>,
> = Place::new(MaybeUninit::uninit());
/// The level's start, there but for the task's life, which takes it out and puts it back.
static START: Place<OfStart, MaybeUninit<RadioStart>> = Place::new(MaybeUninit::uninit());
/// The place of every outcome. What lies there first is nobody's answer.
static OUTCOME: Place<OfOutcome, Outcome> = Place::new(Outcome::Ending);

/// The link of the port and the session, for the image's life.
static LINK: Place<OfLink, MaybeUninit<Link<RadioNotify>>> = Place::new(MaybeUninit::uninit());
/// The owner's questions of the session. Both ends are tasks of the application's
/// executor, so an ordinary waker tells either.
static ASKS: Place<OfAsks, lent::Lent<'static, Ask, Told>> = Place::new(lent::Lent::new());
/// The place of all that the session tells. What lies there first is nobody's answer.
static TOLD: Place<OfTold, Told> = Place::new(Told::Released);

/// The session's readings and its book of waits.
static SESSION: Place<OfSession, crate::session::SessionPlace> =
    Place::new(crate::session::SessionPlace::new());
/// What the port keeps for the host's questions.
static PORT: Place<OfPort, MaybeUninit<PortStored>> = Place::new(MaybeUninit::uninit());
/// The keeper's start and its end, each there while it crosses the keeper's level.
static KEEPER_START: Place<OfKeeperStart, MaybeUninit<crate::receive::KeeperStart>> =
    Place::new(MaybeUninit::uninit());
static KEEPER_END: Place<OfKeeperEnd, MaybeUninit<crate::receive::KeeperEnd>> =
    Place::new(MaybeUninit::uninit());
/// The ring at rest, there whenever no run has it.
static REST: Place<OfRest, MaybeUninit<RingRest>> = Place::new(MaybeUninit::uninit());

type SessionRun = impl core::future::Future<Output = Occupied<'static, RadioStart>>;

/// The radio level's one task: the port, each step as the host asks for it,
/// under its timer's driver, its polls counted. Ended at rest by a restart, it
/// gives its start back whole.
#[define_opaque(SessionRun)]
fn session_future(
    start: Occupied<'static, RadioStart>,
    own: oer_soc_espressif_family_platform_executor::OwnLevel,
) -> SessionRun {
    async move {
        // Out of its place, which stays empty until the end fills it again. Whole: taken apart
        // here, all of it would cross this poll's frame.
        let (start, place) = start.vacate();
        let clock = start.clock;
        // Out of the start, whose other parts are the worker's: none of it lies here behind them.
        let mut alarm = start.alarm;
        let timer = TaskTimer::new(clock);
        // Made in this future's own state, once: each poll counted. Its
        // borrow of the alarm ends with the block.
        let Returned {
            parts,
            questions,
            ring,
            work,
        } = {
            pinned!(
                body = worker(
                    start.parts,
                    start.questions,
                    start.ring,
                    start.work,
                    &timer,
                    &own
                )
            );
            pinned!(mut driven = oer_soc_espressif_family_platform_executor::level::drive(
                &timer,
                &mut alarm,
                body,
            ));
            core::future::poll_fn(|cx| {
                POLLS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
                driven.as_mut().poll(cx)
            })
            .await
        };
        Occupied::fill(
            place,
            RadioStart {
                parts,
                questions,
                ring,
                work,
                alarm,
                clock,
            },
        )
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
        rx_active: words.priorities.receive.field().to_u8(),
        rx_ack: words.priorities.receive_ack.field().to_u8(),
        wifi_default: words.priorities.default.field().to_u8(),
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
type Reply<'e> = lent::Owes<'e, 'static, 'static, ReceiverCommand, Outcome, RadioNotify>;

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
        ReceiverCommand::Stamps(_) => service::Stamped::Refused(refusal).into(),
        ReceiverCommand::HoldKey(_) => service::KeyHeld::Refused(refusal).into(),
        ReceiverCommand::Agreement(_) => service::Agreed::Refused(refusal).into(),
    }
}

/// The ring's parts, claimed once at the composition: they ride in the
/// radio level's start and come back with its end (the table holds its
/// descriptors exclusively, so they are `Send`).
pub struct RingParts {
    table: RxTable<DmaWindow, RING>,
    arena: Arena<RingRx, BYTES>,
    handles: [Handle<RingRx>; RING],
    place: &'static mut MaybeUninit<Ring>,
    /// What the MAC handler raised, which each window takes, and the right to that handler.
    seen: MacSeen,
    wifi_line: Line<WifiIrq>,
    /// The receive port's own parts, and its keeper at rest.
    receive: crate::receive::Receive,
    keeper: crate::receive::AtRest,
    question: crate::receive::StateQuestion,
    /// Where the port keeps what the host asks to be told.
    stored: &'static mut PortStored,
    /// Where the ring rests.
    lies: &'static mut MaybeUninit<RingRest>,
}

/// What the receive port's claim takes: the keeper's line, the proof of its
/// rest, the pend of the radio task it raises, and where its start and its end lie.
type KeeperClaim = (
    oer_soc_espressif_family_platform_executor::LevelLine<
        crate::receive::KeeperLevel,
        oer_soc_espressif_esp32s31_hal::system::platform::TaskControl<0>,
    >,
    oer_soc_espressif_family_platform_executor::Resting<crate::receive::KeeperLevel>,
    crate::receive::RadioFromKeeper,
    crate::receive::KeeperPlaces,
);

impl RingParts {
    /// The ring's parts, claimed once an image, with the reader's ends of
    /// what the MAC handler raises.
    fn claim(
        dma: Rights<OfRx>,
        (seen, wifi_line): (MacSeen, Line<WifiIrq>),
        keeper: KeeperClaim,
        (stored, lies): (&'static mut PortStored, &'static mut MaybeUninit<RingRest>),
    ) -> Result<Self, Failure> {
        let (rx, dma) = dma.next();
        let (rx_table, _left) = dma.next();
        let table = RxTable::new(RX_TABLE.share(rx_table));
        let (arena, mut fresh) = Arena::<RingRx, BYTES>::claim(rx);
        let handles: [Handle<RingRx>; RING] = first_of(&mut fresh).ok_or((phase::RING, 3))?;
        let (line, resting, pend, places) = keeper;
        // Every spare put to rest, once an image.
        let (receive, keeper, question) = crate::receive::claim(line, resting, pend, places, fresh)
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
            wifi_line,
            receive,
            keeper,
            question,
            stored,
            lies,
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

/// What the port keeps for the host's questions through every run of one start.
#[derive(Default)]
struct PortStored {
    /// The window before the turn in work.
    before: service::Counts,
    /// The ring as the last run left it, before the block's reset; empty before
    /// the first.
    last_ring: service::RingState,
    /// The words `hal_deinit` takes back, after the first reset.
    first_words: Option<service::TakenBack>,
    /// The same words around the last stop.
    stop_words: Option<StopWords>,
    /// The last window's marks, written by the window where they are kept.
    marks: AirMarks,
    /// The sender the host named.
    sender: Option<[u8; 6]>,
}

/// What the port keeps in its place through every run: the reader's ends, the
/// cold start's inputs, the questions of the session and what the host asks to
/// be told.
struct Kept<'a> {
    timer: RadioTimer<'a>,
    cycles: oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
    /// The radio task's own level: its hart and its wait.
    own: &'a oer_soc_espressif_family_platform_executor::OwnLevel,
    questions: Questions<RadioNotify>,
    identity: Identity,
    arena: Arena<RingRx, BYTES>,
    seen: MacSeen,
    receive: crate::receive::Receive,
    stored: &'static mut PortStored,
}

impl Kept<'_> {
    /// The window of `millis` over the ring, from the named sender.
    async fn window(
        &mut self,
        running: &mut crate::receive::Running,
        sender: [u8; 6],
        millis: u32,
    ) -> Result<Counts, Failure> {
        // A turn's windows record no marks; a window of the host's does.
        let mut service = Service {
            receive: &mut self.receive,
            running,
            arena: self.arena,
            seen: &mut self.seen,
            station: self.identity.station,
            sender,
            own: self.own,
        };
        window(&mut service, millis, None, None, &self.timer).await
    }

    /// The spares at rest.
    fn spares(&self) -> usize {
        self.receive.ends.spares.resting()
    }
}

/// The ring at rest: its parts with every handle, its place, the keeper.
struct RingRest {
    parts: RxRingParts<RingRx, BYTES, RING, WifiRxDmaRegisters>,
    place: &'static mut MaybeUninit<Ring>,
    at: crate::receive::AtRest,
    question: crate::receive::StateQuestion,
}

/// The right to the MAC's handler, which a run opens, and the power bank, which stays closed, in the
/// worker's frame.
struct Banks {
    line: Line<WifiIrq>,
    power: MacPowerInterruptRegisters,
}

/// The port up: the keeper running over the published ring, and the MAC's run,
/// which sends nothing.
struct RingUp<'e> {
    running: crate::receive::Running,
    /// The line of the MAC's handler.
    line: Open<'e, WifiIrq, 0>,
    reader: crate::receive::StateReader,
    run: crate::own_run::MacRun<Silent>,
    /// Where the ring rested, empty until the stop.
    lies: &'static mut MaybeUninit<RingRest>,
}

/// The MAC of the session, its cold preparation and its first channel, with the powers there. A
/// failure leaves the MAC home and the ring at rest where it lies.
async fn prepared(
    walker: &mut WifiRxDmaRegisters,
    kept: &mut Kept<'_>,
) -> Result<((PreparedMac, TxPowerTable), StartWaits), Failure> {
    let mut cold = Cold::of(kept.identity)?;
    let first = &mut kept.stored.first_words;
    let (mac, waited) = apart!(kept.questions.start(walker, &mut cold, &kept.timer, |mac| {
        first.get_or_insert_with(|| taken_back(&mac.readings().taken_back_words()));
    },))?;
    Ok(((mac, *cold.powers.table()), waited))
}

/// The port's start behind its prepared MAC: the core, the ring's publication,
/// the walker, the MAC's receive; then the keeper started with the ring and the
/// line of the MAC's handler opened.
fn begun<'e, 'a: 'e>(
    rest: Occupied<'static, RingRest>,
    (prepared, powers): (PreparedMac, TxPowerTable),
    banks: &'e mut Banks,
    kept: &mut Kept<'a>,
) -> RingUp<'e> {
    let (
        RingRest {
            parts,
            place,
            at,
            question: crate::receive::StateQuestion { reader, answerer },
        },
        lies,
    ) = rest.vacate();
    // Nobody of this image opens the power bank.
    banks.power.mask_all_power_interrupts();
    let (run, ring, enabled) = begin::<_, BYTES, RING, RING_LONGEST, _>(
        (prepared, &powers),
        OpenMac::without_transmit,
        place,
        parts,
    );
    let running = kept.receive.start(
        at,
        crate::receive::Stamped::new(
            oer_soc_espressif_esp32s31_drivers_radio_ieee80211::HalRing::new(ring, kept.cycles),
            answerer,
        ),
        enabled,
        kept.own.hart(),
    );
    let line = kept.seen.listen(banks.line.closed(kept.own.hart()));
    RingUp {
        running,
        line,
        reader,
        run,
        lies,
    }
}

/// The port down: the ring at rest, the MAC home.
struct RingDown {
    ring: Occupied<'static, RingRest>,
    keeper: service::KeeperRecord,
}

/// The one stop of a run: the line of the MAC's handler closed, the keeper's end,
/// the MAC's halt and its block's reset, the ring's release, what the keeper sent down given back up,
/// and the MAC home.
async fn stop(up: RingUp<'_>, kept: &mut Kept<'_>) -> RingDown {
    let RingUp {
        running,
        line,
        reader,
        run,
        lies,
    } = up;
    let line = line.close();
    let Ended {
        at,
        ring,
        edge,
        record,
        outcome,
    } = kept.receive.stopped(running, kept.own.hart()).await;
    let words = taken_back(&run.readings().taken_back_words());
    let (mut ring, answerer) = ring.into_parts();
    // The ring as the run left it, before the reset: after an anomaly no service
    // tells it.
    kept.stored.last_ring = {
        let told = crate::receive::words(ring.standing(), ring.descriptor_controls());
        let (standing, controls, seats) = crate::receive::ring_report(&told);
        pair::ring_state(standing, controls, seats)
    };
    let crate::own_run::Stopped { mac, parts, place } =
        stop_after_edge(&mut kept.questions, run, &line, ring, edge, kept.cycles).await;
    kept.stored.stop_words = Some((words, taken_back(&mac.readings().taken_back_words())));
    kept.questions
        .home
        .call(oer_soc_espressif_esp32s31_drivers_radio_ieee80211::link::Home::Ended(mac.into()))
        .await;
    RingDown {
        ring: Occupied::fill(
            lies,
            RingRest {
                parts,
                place,
                at,
                question: crate::receive::StateQuestion { reader, answerer },
            },
        ),
        keeper: crate::receive::record_of(&record, outcome),
    }
}

/// The port's worker: at rest until the host's bring-up, then a run until its
/// stop, and at rest again. A restart asked at rest ends it.
///
/// No `async fn`: one keeps what it is given twice, as it came and as it is used.
fn worker<'a>(
    parts: PortParts,
    questions: Questions<RadioNotify>,
    ring: RingParts,
    mut inbox: RadioWork,
    waits: &'a TaskTimer,
    own: &'a oer_soc_espressif_family_platform_executor::OwnLevel,
) -> impl Future<Output = Returned> + 'a {
    let PortParts {
        walker,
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
        wifi_line,
        receive,
        keeper,
        question,
        stored,
        lies,
    } = ring;
    // What an earlier start kept is another's.
    *stored = PortStored::default();
    let mut banks = Banks {
        line: wifi_line,
        power: power_irq,
    };
    let mut kept = Kept {
        timer: RadioTimer::new(waits, cycles),
        cycles,
        own,
        questions,
        identity,
        arena,
        seen,
        receive,
        stored,
    };
    let mut rest = Occupied::fill(
        lies,
        RingRest {
            parts: RxRingParts {
                table,
                walker,
                arena,
                ring: handles,
            },
            place,
            at: keeper,
            question,
        },
    );
    async move {
        let mut commands = &mut inbox;
        loop {
            let bring = loop {
                let (request, id) = lent::next(commands).await;
                commands = match request {
                    ReceiverCommand::BringUp(_) => break id,
                    ReceiverCommand::LevelWait(request) => {
                        let waited = level_wait(&kept.timer, cycles, request).await;
                        answer(id, || waited)
                    }
                    // At rest: the end, answered before the task returns.
                    ReceiverCommand::LevelRestart(_) => {
                        id.answer(Outcome::Ending);
                        let (
                            RingRest {
                                parts:
                                    RxRingParts {
                                        table,
                                        walker,
                                        arena,
                                        ring: handles,
                                    },
                                place,
                                at,
                                question,
                            },
                            lies,
                        ) = rest.vacate();
                        let Banks { line, power } = banks;
                        return Returned {
                            parts: PortParts {
                                walker,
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
                                wifi_line: line,
                                receive: kept.receive,
                                keeper: at,
                                question,
                                stored: kept.stored,
                                lies,
                            },
                            work: inbox,
                        };
                    }
                    ReceiverCommand::ReceiveCounters(_) => {
                        let ring = kept.stored.last_ring.clone();
                        answer(id, || service::Counters::AtRest { ring })
                    }
                    other => answer(id, || refused(other, Refusal::NotUp)),
                };
            };
            let mut begins = Begins::BringUp(bring);
            commands = loop {
                match prepared(&mut rest.parts.walker, &mut kept).await {
                    Ok((mac, waited)) => {
                        let up = begun(rest, mac, &mut banks, &mut kept);
                        let (down, end) = apart!(running(up, waited, begins, &mut kept));
                        rest = down;
                        match end {
                            RunEnd::Rest(commands) => break commands,
                            RunEnd::Turn(turning) => begins = Begins::Turn(turning),
                        }
                    }
                    Err((phase, index)) => {
                        let failure = service::Failure { phase, index };
                        break match begins {
                            Begins::BringUp(id) => {
                                answer(id, || service::BroughtUp::Failed(failure))
                            }
                            Begins::Turn(turning) => {
                                answer(turning.id, || service::Turned::Failed(failure))
                            }
                        };
                    }
                }
            };
        }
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
    /// The ring's handles and the spares at rest.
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
) -> (Occupied<'static, RingRest>, RunEnd<'x>) {
    let mut commands = match begins {
        Begins::BringUp(id) => id.answer(Outcome::Started(waited)),
        Begins::Turn(turning) => turned(turning, waited, &mut up.running, kept).await,
    };
    loop {
        let came = {
            pinned!(mut asked = commands.arrived());
            pinned!(mut needed = kept.questions.stop_needed());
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
        let (request, id) = lent::next(commands).await;
        // Taken: the command is this task's.
        let taken = crate::cells::Handed::of(kept.cycles.sample());
        commands = match request {
            ReceiverCommand::HandOver(_) => {
                // A command that does no work: its answer is the two marks.
                let answering = crate::cells::Handed::of(kept.cycles.sample());
                id.answer(Outcome::Marks(Marks { taken, answering }))
            }
            ReceiverCommand::Marks(request) => answer(id, || kept.stored.marks.page(request.page)),
            ReceiverCommand::HoldKey(request) => {
                use oer_ip_espressif_wifi_mac_block::{
                    MacCcmpKeyIdentity, MacCryptoInterface, MacInterfaceCipher,
                    registers::dictionaries::SppAmsdu,
                };
                use oer_portable_values_bounded::Index;
                use oer_protocols_ieee80211_contracts_lower_mac::{ChainKey, PairwiseAt, VifRole};
                use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::transmit::entries;
                let key = match request {
                    service::HoldKey::Pairwise => Some(crate::case_c::TEMPORAL_KEY),
                    service::HoldKey::Group => Some([0x6b; 16]),
                    service::HoldKey::None => None,
                };
                let entry = entries::entry(
                    VifRole::Station,
                    ChainKey::Pairwise(PairwiseAt::at(Index::<1>::FIRST)),
                );
                let mut hal = up.run.access().wifi_mac_hal();
                if let Some(key) = key {
                    hal.configure_ccmp_association(
                        MacCryptoInterface::Station,
                        SppAmsdu::Unauthenticated,
                    );
                    hal.install_ccmp_entry(
                        MacCryptoInterface::Station,
                        entry,
                        MacCcmpKeyIdentity::Pairwise {
                            peer: kept.stored.sender.unwrap_or_default(),
                        },
                        &key,
                        MacInterfaceCipher::Ccmp(SppAmsdu::Unauthenticated),
                    );
                } else {
                    hal.clear_ccmp_entry(entry);
                }
                answer(id, || service::KeyHeld::Held)
            }
            ReceiverCommand::Stamps(request) => {
                answer(id, || kept.stored.marks.stamps(request.page))
            }
            ReceiverCommand::ResetWords(_) => answer(id, || {
                match (kept.stored.first_words, kept.stored.stop_words) {
                    (Some(first), Some((running, reset))) => service::ResetWordsRead::Read {
                        first,
                        running,
                        reset,
                    },
                    _ => service::ResetWordsRead::NoTurn,
                }
            }),
            ReceiverCommand::ReceiveCounters(_) => {
                // The ring's state is its keeper's to read: asked, and its one
                // answer awaited.
                let (words, reader) = up
                    .reader
                    .read((&kept.receive, &up.running), kept.own, &kept.timer)
                    .await;
                up.reader = reader;
                let ring = words.map(|words| {
                    let (standing, controls, seats) = crate::receive::ring_report(&words);
                    pair::ring_state(standing, controls, seats)
                });
                answer(id, || pair::counters(up.run.readings(), ring))
            }
            ReceiverCommand::Stop(_) => {
                let began = kept.timer.now();
                let down = stop(up, kept).await;
                let commands = answer(id, || service::Stopped::Stopped {
                    micros: micros_since(&kept.timer, began),
                    keeper: Some(down.keeper),
                });
                return (down.ring, RunEnd::Rest(commands));
            }
            ReceiverCommand::WarmReset(request) => {
                answer(id, || service::Resetting::Resetting);
                // The answer leaves the console before the reset.
                wait_micros(&kept.timer, 20_000).await;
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
                let Some(sender) = kept.stored.sender else {
                    commands = answer(id, || service::Turned::Refused(Refusal::NoSender));
                    continue;
                };
                let failed = |(phase, index): Failure| {
                    service::Turned::Failed(service::Failure { phase, index })
                };
                match kept.window(&mut up.running, sender, request.millis).await {
                    Ok(before) => kept.stored.before = before.to_service(),
                    Err(failure) => {
                        commands = answer(id, || failed(failure));
                        continue;
                    }
                }
                let began = kept.timer.now();
                let down = stop(up, kept).await;
                let stopped = micros_since(&kept.timer, began);
                if let service::TurnKind::PowerTurn = request.kind {
                    // Past the time the session keeps RF open for.
                    wait_micros(&kept.timer, 2 * crate::radio::POLICY.rf_idle.as_micros()).await;
                }
                let turning = Turning {
                    id,
                    sender,
                    millis: request.millis,
                    keeper: down.keeper,
                    stopped,
                    handles: down.ring.parts.ring.len() + kept.spares(),
                    asked: kept.timer.now(),
                };
                return (down.ring, RunEnd::Turn(turning));
            }
            ReceiverCommand::Expect(expect) => {
                kept.stored.sender = Some(expect.sender);
                answer(id, || service::Expecting::Expecting)
            }
            ReceiverCommand::Window(request) => {
                window_asked(id, request, &mut up.running, kept).await
            }
            ReceiverCommand::Agreement(request) => {
                let agreed = match kept.stored.sender {
                    Some(sender) => agreement(up.run.access(), sender, request),
                    None => service::Agreed::Refused(Refusal::NoSender),
                };
                answer(id, || agreed)
            }
            ReceiverCommand::Stall(request) => {
                // The spares withheld: no window takes the keeper's
                // units or gives its spares back, so the ring fills.
                wait_micros(&kept.timer, u64::from(request.millis) * 1_000).await;
                let (words, reader) = up
                    .reader
                    .read((&kept.receive, &up.running), kept.own, &kept.timer)
                    .await;
                up.reader = reader;
                let stood = words.map_or(service::Stood::Refused(Refusal::NotServed), |words| {
                    let (standing, _, _) = crate::receive::ring_report(&words);
                    service::Stood::Standing(pair::standing_of(standing))
                });
                answer(id, || stood)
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
    running: &mut crate::receive::Running,
    kept: &mut Kept<'_>,
) -> &'x mut RadioWork {
    let start_micros = micros_since(&kept.timer, turning.asked);
    let Turning {
        id,
        sender,
        millis,
        keeper,
        stopped,
        handles,
        asked: _,
    } = turning;
    match kept.window(running, sender, millis).await {
        Ok(after) => id.answer(Outcome::Turned(PortTurn {
            before: kept.stored.before,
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
    let mut powers = HomePowers::new()?;
    let Run::Up(running) = up.run.now() else {
        return Err((MOVE, 1));
    };
    let asked = kept.cycles.sample();
    let quiet = running
        .quiet_unsent(&kept.cycles)
        .map_err(|busy| (MOVE, 0x10 | u32::from(busy.activity.number())))?;
    let quiet_cycles = kept.cycles.sample().since(asked).count();
    let began = kept.timer.now();
    for (channel, index) in [(away, 2), (crate::channel::CHANNEL, 3)] {
        let cap = kept
            .questions
            .channel
            .call(channel)
            .await
            .map_err(|_| (MOVE, index))?;
        powers.tuned(cap);
    }
    let _up = quiet.resume(powers.table());
    Ok(service::Moved::Moved {
        quiet_cycles,
        deaf_micros: crate::own_run::micros_between(began, kept.timer.now()),
    })
}

/// One window the host asked for, answered.
async fn window_asked<'x>(
    id: Reply<'x>,
    request: service::Window,
    running: &mut crate::receive::Running,
    kept: &mut Kept<'_>,
) -> &'x mut RadioWork {
    let Some(sender) = kept.stored.sender else {
        return answer(id, || service::Windowed::Refused(Refusal::NoSender));
    };
    let mut record = ChainRecord {
        cases: [ChainCase::default(); CASES.len()],
    };
    let chains = match request.record {
        service::Record::Chains => Some(&mut record),
        service::Record::Counts => None,
    };
    kept.stored.marks.clear();
    kept.stored.marks.sender = sender;
    let counted = {
        let mut service = Service {
            receive: &mut kept.receive,
            running,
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
            Some(&mut kept.stored.marks),
            &kept.timer,
        )
        .await
    };
    match counted {
        Ok(counts) => answer(id, || service::Windowed::Counted {
            counts: counts.to_service(),
            signal: counts.signal,
            // The spares at rest.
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
                _,
            >(|_, _| ())
        }
        service::WarmResetKind::Watchdog => loop {
            core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
        },
    }
}
