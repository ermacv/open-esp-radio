//! The MAC's run over the HAL's own registers, placed on a journal: the
//! order of a stop's writes, the quiet and its release, and a MAC that does
//! not go idle.

extern crate std;

use oer_ip_espressif_wifi_mac_block::receive::{WalkerEdge, WalkerEnabled};
use oer_ip_espressif_wifi_mac_block::transmit::Silent;
use oer_ip_espressif_wifi_mac_block::{TX_POWER_ENTRY_COUNT, TxPowerIndex, TxPowerPair};
use oer_ip_espressif_wifi_mac_model::activity::{BusyFor, MacActivityModel};
use oer_portable_machine_model::JournalPlaces;
use oer_portable_machine_model::preempted::{Preempted, Preempts, every_moment};
use oer_portable_machine_model::{Access, Direction, JournalLog, Place, RunDuration, Unmarked};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{OpenMac, WifiOn};
use oer_soc_espressif_esp32s31_hal::radio::phy::PhyChannelWidth;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::regions;
use oer_soc_espressif_esp32s31_testing_radio::running;
use oer_soc_espressif_esp32s31_testing_radio::{MacParts, with_mac_parts};
use std::vec::Vec;

use oer_ip_espressif_wifi_mac_block::events::{MacInterruptSeen, MacInterruptSeenSet};
use oer_ip_espressif_wifi_mac_block::registers::status;
use oer_ip_espressif_wifi_mac_model::interrupts::MacInterruptBank;
use oer_portable_machine_mmio::hook::HookedPlaces;
use oer_portable_memory_hand_over::{AffineSpscQueue, Latch, LatchRaise};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::MacInterruptEventRegisters;
use oer_soc_espressif_family_interrupt_table::Leaves;
use std::boxed::Box;
use std::cell::{Cell, RefCell};

use super::*;
use crate::{ClosedLine, HandlerRaise, MacSeen, NoHandler, OpenLine, mac_entry};

type Model = MacActivityModel<FromFacts>;
type Log = JournalLog<Model, Unmarked>;
type Placement<'l> = JournalPlaces<'l, Model, Unmarked>;
type TestRun<'l> = MacRun<Placement<'l>, Silent>;

const READY: BusyFor = BusyFor::Time(RunDuration::from_micros(3));

/// `body` over the parts of a run on a fresh journal whose words are `fill`.
fn over<R>(
    busy: BusyFor,
    fill: u32,
    body: impl for<'l> FnOnce(&'l Log, MacParts<'l, Log>) -> R,
) -> R {
    let log = Log::new(MacActivityModel::new(
        regions::wifi_mac::REGION,
        busy,
        FromFacts,
    ));
    log.fill(fill);
    let log = &log;
    with_mac_parts(log, |parts| body(log, parts))
}

/// The writes `log` holds from access `from` on.
fn writes(log: &Log, from: usize) -> Vec<Access> {
    log.accesses()
        .into_iter()
        .skip(from)
        .filter(|access| access.direction == Direction::Write)
        .collect()
}

/// Where `steps` were made.
fn places(steps: &[Access]) -> Vec<Place> {
    steps.iter().map(Access::place).collect()
}

/// The writes `body` makes.
fn writes_of(log: &Log, body: impl FnOnce()) -> Vec<Access> {
    let from = log.accesses().len();
    body();
    writes(log, from)
}

/// A run up over the parts, which sends nothing, its walker taken as started.
fn up(access: OpenMac<Placement<'_>>) -> TestRun<'_> {
    MacRun::start(
        running(access).without_transmit(),
        &WalkerEnabled::of_modelled_ring(),
    )
}

/// A stop's writes are its steps' in their order: the walker's edge, the
/// station's TBTT and TSF and the access point's TSF, the MAC's banks closed and
/// cleared with its request, the block's reset last. The
/// words begin as ones, as if every beat ran and every cause was enabled, and
/// end as each step leaves them.
#[test]
fn a_stop_closes_the_banks_behind_the_edge_and_resets_the_block_last() {
    let one_by_one = over(READY, u32::MAX, |log, parts| {
        let MacParts {
            mut radio,
            access,
            mut walker,
            ..
        } = parts;
        let mut steps = Vec::new();
        let mut mac = running(access);
        let mut edge = None;
        steps.extend(writes_of(log, || {
            edge = Some(WalkerEdge::of_modelled_ring(&mut walker));
        }));
        let mut timers = writes_of(log, || mac.power_words().stop_station_tbtt());
        timers.extend(writes_of(log, || mac.power_words().stop_station_tsf()));
        timers.extend(writes_of(log, || mac.power_words().stop_softap_tsf()));
        let mut halted = None;
        let halt = writes_of(log, || {
            let edge = edge.take().expect("the edge was made");
            halted = Some(mac.halt(edge, log));
        });
        // The halt makes the three itself, first of all: they are not made twice.
        let (stops, rest) = halt.split_at(timers.len());
        assert_eq!(places(stops), places(&timers));
        assert!(!rest.is_empty());
        steps.extend(timers);
        steps.extend(rest);
        steps.extend(writes_of(log, || {
            let halted = halted.take().expect("the MAC was halted");
            let _reset =
                WifiOn::opened(&mut radio, &()).reset_halted(halted, PhyChannelWidth::Mhz20);
        }));
        (steps, log.words())
    });
    let whole = over(READY, u32::MAX, |log, parts| {
        let MacParts {
            mut radio,
            access,
            mut walker,
            ..
        } = parts;
        let run = up(access);
        // The words again as the other journal's stop finds them.
        let from = log.accesses().len();
        let edge = WalkerEdge::of_modelled_ring(&mut walker);
        let halted = run.halt(&NoHandler, edge, log);
        let _reset = WifiOn::opened(&mut radio, &()).reset_halted(halted, PhyChannelWidth::Mhz20);
        (writes(log, from), log.words())
    });
    assert_eq!(places(&whole.0), places(&one_by_one.0));
    let words = |(steps, words): &(Vec<Access>, Vec<(Place, u32)>)| -> Vec<Option<u32>> {
        let held = |place| words.iter().find(|(at, _)| *at == place);
        steps
            .iter()
            .map(|step| held(step.place()).map(|(_, word)| *word))
            .collect()
    };
    assert_eq!(words(&whole), words(&one_by_one));
}

/// The quiet and its release, as the view offers them: up, quiet, up.
#[test]
fn a_quiet_run_offers_its_release_and_a_released_one_its_quiet() {
    over(READY, 0, |log, parts| {
        let MacParts { access, .. } = parts;
        let mut run = up(access);
        for _ in 0..2 {
            let Run::Up(up) = run.now() else {
                panic!("the MAC runs")
            };
            let _quiet = up.quiet_unsent(log).expect("the MAC goes idle");
            let Run::Quiet(quiet) = run.now() else {
                panic!("the MAC is quiet")
            };
            let _up = quiet.resume(&powers());
        }
        assert!(matches!(run.now(), Run::Up(_)));
    });
}

/// A table that no word of the MAC holds.
fn powers() -> TxPowerTable {
    let power = TxPowerIndex::new(5);
    TxPowerTable::new(
        [TxPowerPair {
            primary: power,
            alternate: power,
        }; TX_POWER_ENTRY_COUNT],
    )
}

/// A run whose MAC is quiet.
fn quiet<'l>(log: &Log, access: OpenMac<Placement<'l>>) -> TestRun<'l> {
    let mut run = up(access);
    let Run::Up(up) = run.now() else {
        panic!("the MAC runs")
    };
    let _quiet = up.quiet_unsent(log).expect("the MAC goes idle");
    run
}

/// The powers of the channel are in the MAC's words before it is let go.
#[test]
fn a_quiet_mac_takes_the_powers_before_it_runs() {
    let whole = over(READY, 0, |log, MacParts { access, .. }| {
        let mut run = quiet(log, access);
        writes_of(log, || {
            let Run::Quiet(quiet) = run.now() else {
                panic!("the MAC is quiet")
            };
            let _up = quiet.resume(&powers());
        })
    });
    let one_by_one = over(READY, 0, |log, MacParts { access, .. }| {
        let mut run = quiet(log, access);
        writes_of(log, || {
            run.open().set_powers(&powers());
            run.open().resume();
        })
    });
    assert!(!whole.is_empty());
    assert_eq!(whole, one_by_one);
}

/// A MAC that does not go idle leaves a run that offers nothing, and its halt
/// goes as a healthy one's.
#[test]
fn a_busy_mac_leaves_a_run_that_only_halts() {
    over(BusyFor::Ever, 0, |log, parts| {
        let MacParts {
            mut radio,
            access,
            mut walker,
            ..
        } = parts;
        let mut run = up(access);
        let Run::Up(up) = run.now() else {
            panic!("the MAC runs")
        };
        assert!(up.quiet_unsent(log).is_err());
        assert!(matches!(run.now(), Run::Out));
        let edge = WalkerEdge::of_modelled_ring(&mut walker);
        let halted = run.halt(&NoHandler, edge, log);
        let _reset = WifiOn::opened(&mut radio, &()).reset_halted(halted, PhyChannelWidth::Mhz20);
    });
}

/// A run's start clears and opens the MAC's banks before the MAC receives: what it raises then is
/// this run's.
#[test]
fn a_start_opens_the_banks_before_the_receive() {
    let mut steps = Vec::new();
    over(READY, u32::MAX, |log, parts| {
        let mut open = running(parts.access).without_transmit();
        steps.extend(writes_of(log, || open.mac_mut().open_interrupts()));
        steps.extend(writes_of(log, || {
            open.start_receive(&WalkerEnabled::of_modelled_ring());
        }));
    });
    over(READY, u32::MAX, |log, parts| {
        let MacParts { access, .. } = parts;
        let made = writes_of(log, || {
            let open = running(access).without_transmit();
            let run = MacRun::start(open, &WalkerEnabled::of_modelled_ring());
            drop(run);
        });
        assert_eq!(made.get(..steps.len()), Some(steps.as_slice()));
    });
}

/// A run let go stops the MAC's three timers, which no reset of its block reaches, whichever of them
/// ran, and writes nothing else.
#[test]
fn a_run_let_go_stops_the_timers() {
    let stops = over(READY, u32::MAX, |log, parts| {
        let mut mac = running(parts.access);
        let stops = writes_of(log, || mac.power_words().stop_station_tbtt())
            .into_iter()
            .chain(writes_of(log, || mac.power_words().stop_station_tsf()))
            .chain(writes_of(log, || mac.power_words().stop_softap_tsf()))
            .collect::<Vec<_>>();
        assert!(!stops.is_empty());
        stops
    });
    over(READY, u32::MAX, |log, parts| {
        let run = up(parts.access);
        assert_eq!(writes_of(log, || drop(run)), stops);
    });
}

/// A MAC that went through its halt has nothing left to stop: its registers let go at rest, whose
/// clock may be closed, touch nothing.
#[test]
fn a_halted_mac_let_go_touches_nothing() {
    over(READY, u32::MAX, |log, parts| {
        let MacParts {
            access, mut walker, ..
        } = parts;
        let run = up(access);
        let edge = WalkerEdge::of_modelled_ring(&mut walker);
        let halted = run.halt(&NoHandler, edge, log);
        let from = log.accesses().len();
        drop(halted);
        assert_eq!(log.accesses().len(), from);
    });
}

/// A start opens nothing of the power bank: no run touches its words.
#[test]
fn a_run_leaves_the_power_bank_closed() {
    over(READY, 0, |log, parts| {
        let MacParts {
            mut access,
            mut walker,
            ..
        } = parts;
        let bank: Vec<_> = {
            let from = log.accesses().len();
            access.power_interrupts().clear_standing_power_interrupts();
            let touched = log.accesses().into_iter().skip(from);
            touched.map(|access| access.place()).collect()
        };
        let from = log.accesses().len();
        let run = up(access);
        let edge = WalkerEdge::of_modelled_ring(&mut walker);
        let _halted = run.halt(&NoHandler, edge, log);
        let made = log.accesses().split_off(from);
        assert!(made.iter().all(|access| !bank.contains(&access.place())));
    });
}

/// The MAC's bank over a start, and its handler, which a line of the test's lets in.
type Raising = MacInterruptBank<FromFacts>;
type Bank = JournalLog<Raising>;

/// The hart as a start runs on it: a cause rises behind one of its steps, and the handler enters whenever the bank is
/// up and its line open.
struct Hart<'l> {
    log: &'l Bank,
    events: RefCell<MacInterruptEventRegisters<JournalPlaces<'l, Raising, Unmarked>>>,
    hears: RefCell<Hears>,
    open: Cell<bool>,
    /// The cause, and the step that it rises behind.
    rises: (u32, usize),
    entries: Cell<usize>,
}

/// What the handler raises: the latch alone.
struct Hears(LatchRaise<MacInterruptSeenSet>);

impl HandlerRaise for Hears {
    fn raise(&mut self, seen: MacInterruptSeenSet) {
        self.0.raise(seen);
    }
    fn raise_fatal(&mut self, seen: MacInterruptSeenSet, _: impl FnOnce() -> u32) {
        self.0.raise(seen);
    }
}

impl Preempts for Hart<'_> {
    fn comes(&self, moment: usize) {
        let bank = self.log.answers();
        let (cause, behind) = self.rises;
        if moment == behind {
            bank.raise(cause);
        }
        while self.open.get() && bank.is_up() {
            self.entries.set(self.entries.get() + 1);
            assert!(self.entries.get() < 10, "the handler enters without end");
            let mut events = self.events.borrow_mut();
            if mac_entry(&mut *events, &mut *self.hears.borrow_mut()) == Leaves::Stands {
                self.open.set(false);
            }
        }
    }
}

type Before<'l> = Preempted<'l, Raising, Unmarked, Hart<'l>>;

/// The handler's line, closed and open.
struct Line<'l>(&'l Before<'l>, &'l Hart<'l>);

impl<'l> ClosedLine for Line<'l> {
    type Open = Line<'l>;
    fn open(self) -> Line<'l> {
        self.again();
        self
    }
}

impl<'l> OpenLine for Line<'l> {
    type Closed = Line<'l>;
    fn again(&self) {
        self.1.open.set(true);
        self.0.step();
    }
    fn close(self) -> Line<'l> {
        self.1.open.set(false);
        self
    }
}

/// What a start's reader finds in its latch, how often the handler entered, whether its line stands open and how many
/// steps the start made, where `rises` rises. An ended run left a cause in the latch and another in the bank.
fn started(rises: (u32, usize)) -> (MacInterruptSeenSet, usize, bool, usize) {
    let log = &Bank::new(Raising::at_reset(regions::wifi_mac::REGION, FromFacts));
    log.answers().raise(status::TX_TIMEOUT_MASK);
    let latch: &'static mut Latch<_> = Box::leak(Box::new(Latch::new()));
    let (raise, seen) = latch.split();
    let fatal: &'static mut AffineSpscQueue<u32, 1> = Box::leak(Box::new(AffineSpscQueue::new()));
    let (_send, fatal) = fatal.split();
    let mut hears = Hears(raise);
    hears.raise(MacInterruptSeen::TxTimeout.set());
    let hart = &Hart {
        log,
        events: RefCell::new(MacInterruptEventRegisters::<JournalPlaces<'_, _, _>>::hooked(log)),
        hears: RefCell::new(hears),
        open: Cell::new(false),
        rises,
        entries: Cell::new(0),
    };
    let before = &Before::new(log, hart);
    let mut seen = MacSeen { seen, fatal };
    with_mac_parts(before, |parts: MacParts<'_, Before<'_>>| {
        let run: MacRun<HookedPlaces<'_, Before<'_>>, Silent> = MacRun::start(
            running(parts.access).without_transmit(),
            &WalkerEnabled::of_modelled_ring(),
        );
        let _line = seen.listen(Line(before, hart));
        drop(run);
    });
    (
        seen.take(),
        hart.entries.get(),
        hart.open.get(),
        before.made(),
    )
}

/// A cause that rises behind any step of a start is told once, by one entry, from the moment on at which the start
/// has cleared the bank; one before that is an ended run's, as what lay in the latch, and enters nobody. So the latch
/// is emptied before the line opens. A fatal assertion is told as well, and leaves the line closed: it does not enter
/// again and again.
#[test]
fn a_cause_that_rises_behind_any_step_of_a_start_is_told_once() {
    // The steps of the closing alone: behind them the bank is clear for certain.
    let cleared = {
        let log = Bank::new(Raising::at_reset(regions::wifi_mac::REGION, FromFacts));
        with_mac_parts(&log, |parts| {
            running(parts.access).mac_mut().close_interrupts();
        });
        log.entries().len()
    };
    for (cause, tells, stays_open) in [
        (
            status::TX_COMPLETE_MASK,
            MacInterruptSeen::TxComplete.set(),
            true,
        ),
        (
            status::FATAL_ASSERTION_MASK,
            MacInterruptSeen::FatalAssertion.set(),
            false,
        ),
    ] {
        let mut told = Vec::new();
        let moments = every_moment(|moment| {
            let (seen, entries, open, made) = started((cause, moment));
            let is_told = seen == tells;
            assert!(is_told || seen.is_empty(), "step {moment}: {seen:?}");
            assert_eq!(entries, usize::from(is_told), "step {moment}");
            assert_eq!(open, !is_told || stays_open, "step {moment}");
            told.push(is_told);
            made
        })
        .expect("a start makes steps, and ends");
        assert!(cleared < moments);
        assert!(!told[0], "it is cleared with what the ended run left");
        assert!(told[cleared..moments].iter().all(|told| *told), "{told:?}");
        assert!(told[..moments].is_sorted(), "{told:?}");
        assert!(!told[moments], "nothing rose");
    }
}
