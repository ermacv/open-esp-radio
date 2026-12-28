//! The handler over the interrupt table's fixtures: its entry's vector
//! lends the part and the witness, and the keeper's pend is a real `Pend`
//! over a line of the tests that counts its pends.

extern crate std;

use core::sync::atomic::{AtomicU32, Ordering};
use oer_ip_espressif_wifi_mac_block::events::{
    Behind, MacEvents, MacInterruptSeen, MacInterruptSeenSet,
};
use std::boxed::Box;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};
use std::vec::Vec;

use oer_portable_memory_hand_over::{AffineSpscQueue, Latch};
use oer_soc_espressif_family_interrupt_table::{Here, Leaves, Pend, PendLine, Router, WithPend};

use crate::wifi::tests::asks;

use super::{LOOKS, MacRaise, OpenLine, mac_hand_over, wifi_interrupt};

oer_soc_espressif_family_interrupt_table::__fake_parts!();
oer_soc_espressif_family_interrupt_table::__fake_controller!();

/// What the tests' bank was told.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Did {
    Acknowledged(MacInterruptSeenSet),
    Closed,
}
use Did::{Acknowledged, Closed};

/// The samples the bank gives at its next entry, in their order, and none behind them; its RAW
/// word; and what was done.
static SEEN: Mutex<VecDeque<MacInterruptSeenSet>> = Mutex::new(VecDeque::new());
static RAW: AtomicU32 = AtomicU32::new(0);
static DID: Mutex<Vec<Did>> = Mutex::new(Vec::new());

/// The tests' MAC bank.
pub struct Bank;

impl oer_soc_espressif_family_interrupt_table::InterruptSource for Bank {
    const SOURCE: oer_soc_espressif_family_interrupt_table::SourceNumber =
        oer_soc_espressif_family_interrupt_table::SourceNumber::new(3);
}

impl MacEvents for Bank {
    type Status = MacInterruptSeenSet;
    type Cleared = MacInterruptSeenSet;

    fn status(&self) -> MacInterruptSeenSet {
        SEEN.lock().unwrap().pop_front().unwrap_or_default()
    }

    fn seen(status: &MacInterruptSeenSet) -> MacInterruptSeenSet {
        *status
    }

    fn acknowledge(&mut self, status: MacInterruptSeenSet) -> MacInterruptSeenSet {
        DID.lock().unwrap().push(Acknowledged(status));
        status
    }

    fn behind(status: &MacInterruptSeenSet, cleared: MacInterruptSeenSet) -> Behind {
        if status.intersection(cleared).is_empty() {
            Behind::Down
        } else {
            Behind::UpAgain
        }
    }

    fn raw_word(&self) -> u32 {
        RAW.load(Ordering::Relaxed)
    }
}

/// The keeper's line of the tests: its pends counted.
pub struct KeeperLine;
static PENDS: AtomicU32 = AtomicU32::new(0);

impl PendLine<0> for KeeperLine {
    const LINE: u8 = 34;
    fn pend(&self, _hart: &oer_portable_machine_riscv::OnHart<0>) {
        PENDS.fetch_add(1, Ordering::Relaxed);
    }
}

/// The port's line of the tests: its pends counted.
pub struct PortLine;
static PORT_PENDS: AtomicU32 = AtomicU32::new(0);

impl PendLine<0> for PortLine {
    const LINE: u8 = 35;
    fn pend(&self, _hart: &oer_portable_machine_riscv::OnHart<0>) {
        PORT_PENDS.fetch_add(1, Ordering::Relaxed);
    }
}

/// The MAC entry's part: the bank and what its handler raises.
pub type MacPart = WithPend<
    Bank,
    MacRaise<
        Pend<KeeperToken, MacToken, PortToken, KeeperLine, 0>,
        Pend<PortToken, MacToken, RadioToken, PortLine, 0>,
    >,
>;

/// The MAC entry's handler: the port's, with the entry's witness.
pub fn on_mac(part: &mut MacPart, here: Here<'_, MacToken>) -> Leaves {
    wifi_interrupt(&mut part.part, &mut part.pend, here)
}

pub fn on_keeper(_: &mut KeeperPart) -> Leaves {
    Leaves::Over
}

/// The port's level task's part.
#[derive(Default)]
pub struct PortPart;

impl oer_soc_espressif_family_interrupt_table::InterruptSources for PortPart {
    const SOURCES: &'static [oer_soc_espressif_family_interrupt_table::SourceNumber] = &[];
}

pub fn on_port(_: &mut PortPart) -> Leaves {
    Leaves::Over
}

oer_soc_espressif_family_interrupt_table::interrupt_table! {
    lines: FAKE_LINES,
    handler_attributes: [];
    byte: [FakeByte];
    contexts { application: 1; port: 2; keeper: 3; mac: 4; }
    radio: RadioToken = RadioIrq => on_executor, line 17, context application, hart 0, Hardware;
    mac: MacToken = MacPart => on_mac, with here, line 21, context mac, hart 0, Hardware;
    keeper: KeeperToken = KeeperPart => on_keeper, line 34, context keeper, hart 0, LevelTask;
    port: PortToken = PortPart => on_port, line 35, context port, hart 0, LevelTask;
    whole: WholeToken = WholePart => on_whole, with here, line 22, context mac, hart 0, Hardware;
}

/// The part of the MAC's line under the port whole, whose bank and raise are the test's own
/// ([`asks`]).
pub struct WholePart;

impl oer_soc_espressif_family_interrupt_table::InterruptSource for WholePart {
    const SOURCE: oer_soc_espressif_family_interrupt_table::SourceNumber =
        oer_soc_espressif_family_interrupt_table::SourceNumber::new(6);
}

pub fn on_whole(_: &mut WholePart, here: Here<'_, WholeToken>) -> Leaves {
    asks::entered(here)
}

/// The tokens of the table's lines, for the test that takes each: a program has one table, and its
/// tokens come once.
pub(crate) struct Tokens {
    pub(crate) keeper: Option<KeeperToken>,
    pub(crate) port: Option<PortToken>,
    pub(crate) mac: Option<MacToken>,
    pub(crate) whole: Option<WholeToken>,
}

/// `take` over the tokens that nobody took yet.
pub(crate) fn tokens<T>(take: impl FnOnce(&mut Tokens) -> T) -> T {
    static TOKENS: Mutex<Option<Tokens>> = Mutex::new(None);
    let mut tokens = TOKENS.lock().unwrap_or_else(PoisonError::into_inner);
    take(tokens.get_or_insert_with(|| {
        let (tokens, _) = oer_soc_espressif_family_interrupt_table::__tokens!();
        Tokens {
            keeper: Some(tokens.keeper),
            port: Some(tokens.port),
            mac: Some(tokens.mac),
            whole: Some(tokens.whole),
        }
    }))
}

/// The stores of the MAC line's enable byte: whether each opened it.
type Bytes = Arc<Mutex<Vec<(u8, bool)>>>;

/// One entry of the MAC line that finds `samples` one behind another: what it did to the bank and
/// its line, and the pends it made of the keeper and of the port.
fn enter(bytes: &Bytes, samples: &[MacInterruptSeenSet]) -> (Vec<Did>, [u32; 2]) {
    *SEEN.lock().unwrap() = samples.iter().copied().collect();
    DID.lock().unwrap().clear();
    bytes.lock().unwrap().clear();
    let pends = || [&PENDS, &PORT_PENDS].map(|count| count.load(Ordering::Relaxed));
    let before = pends();
    oer_soc_espressif_family_interrupt_table::__enter!(MacToken);
    let after = pends();
    let mut did = DID.lock().unwrap().clone();
    did.extend(bytes.lock().unwrap().iter().map(|byte| {
        assert_eq!(*byte, (21, false), "an entry only closes its own line");
        Closed
    }));
    (did, [after[0] - before[0], after[1] - before[1]])
}

#[test]
fn each_kind_of_sample_is_latched_acknowledged_and_pends_whom_it_names() {
    let controller = FakeController::<0>::new();
    let bytes: Bytes = Arc::clone(&controller.bytes.log);
    let router = Router::<_, 0, _>::install(controller, InterruptTable);
    let (keeper, port, mac) = tokens(|tokens| {
        let taken = (tokens.keeper.take(), tokens.port.take(), tokens.mac.take());
        (taken.0.unwrap(), taken.1.unwrap(), taken.2.unwrap())
    });
    let keeper = router.bind(keeper, KeeperPart::default());
    let port = router.bind(port, PortPart);
    let (raise, mut seen) = mac_hand_over(
        Box::leak(Box::new(Latch::new())),
        Box::leak(Box::new(AffineSpscQueue::new())),
        Pend::new(&keeper, KeeperLine),
        Pend::new(&port, PortLine),
    );
    let mut mac = router.bind(
        mac,
        WithPend {
            part: Bank,
            pend: raise,
        },
    );
    let enter = |samples: &[MacInterruptSeenSet]| enter(&bytes, samples);

    // A receive: latched, its sample acknowledged, the keeper pended, the line open.
    let rx = MacInterruptSeen::RxSuccess.set();
    assert_eq!(enter(&[rx]), (std::vec![Acknowledged(rx)], [1, 0]));
    assert_eq!(seen.take(), rx);
    assert_eq!(seen.fatal_word(), None);

    // An auxiliary event pends nobody: its receive comes behind it.
    let auxiliary = MacInterruptSeen::Auxiliary.set();
    assert_eq!(
        enter(&[auxiliary]),
        (std::vec![Acknowledged(auxiliary)], [0, 0])
    );
    assert_eq!(seen.take(), auxiliary);

    // A chain's end, completed, timed out or lost to another queue: latched, and the port pended
    // alone.
    for end in [
        MacInterruptSeen::TxComplete,
        MacInterruptSeen::TxTimeout,
        MacInterruptSeen::TxQueueCollision,
    ] {
        let end = end.set();
        assert_eq!(enter(&[end]), (std::vec![Acknowledged(end)], [0, 1]));
        assert_eq!(seen.take(), end);
    }

    // A chain's end with a receive pends both; an unhandled cause nobody.
    let both = rx.union(MacInterruptSeen::TxComplete.set());
    assert_eq!(enter(&[both]).1, [1, 1]);
    let unhandled = MacInterruptSeen::Unhandled.set();
    assert_eq!(enter(&[unhandled]).1, [0, 0]);
    assert_eq!(seen.take(), both.union(unhandled));

    // Another cause behind the clear is left for an entry of its own.
    assert_eq!(
        enter(&[rx, auxiliary]),
        (std::vec![Acknowledged(rx)], [1, 0])
    );
    assert_eq!(seen.take(), rx);

    // The same cause behind the clear is taken again, and the line stays open while a look finds it
    // down.
    let looks = std::vec![rx; LOOKS];
    assert_eq!(
        enter(&looks),
        (std::vec![Acknowledged(rx); LOOKS], [LOOKS as u32, 0])
    );
    assert_eq!(seen.take(), rx);

    // One that is up behind the last clear stands: the line closes and the port hears of it.
    let stands = std::vec![rx; LOOKS + 1];
    let mut did = std::vec![Acknowledged(rx); LOOKS];
    did.push(Closed);
    assert_eq!(enter(&stands), (did, [LOOKS as u32, 1]));
    assert_eq!(seen.take(), rx.union(MacInterruptSeen::Standing.set()));

    // An entry that finds nothing clears nothing, closes the line and says so.
    assert_eq!(enter(&[]), (std::vec![Closed], [0, 1]));
    assert_eq!(seen.take(), MacInterruptSeen::Nothing.set());

    // A fatal assertion with a receive: the RAW word kept, the sample latched and acknowledged, the
    // receive still pends, the port is pended for its stop, and the line closes at the first look.
    let fatal = MacInterruptSeen::FatalAssertion.set();
    RAW.store(7, Ordering::Relaxed);
    let with = rx.union(fatal);
    assert_eq!(
        enter(&[with, with]),
        (std::vec![Acknowledged(with), Closed], [1, 1])
    );
    assert_eq!(seen.take(), with);

    // A second while the first word lies: not kept, and said so.
    RAW.store(9, Ordering::Relaxed);
    assert_eq!(
        enter(&[fatal]),
        (std::vec![Acknowledged(fatal), Closed], [0, 1])
    );
    assert_eq!(
        seen.take(),
        fatal.union(MacInterruptSeen::FatalWordNotKept.set())
    );
    assert_eq!(seen.fatal_word(), Some(7), "the first is kept");

    // Its reader took it: the next is kept again, also one that rises behind a clear.
    RAW.store(11, Ordering::Relaxed);
    assert_eq!(
        enter(&[rx, with]),
        (
            std::vec![Acknowledged(rx), Acknowledged(with), Closed],
            [2, 1]
        )
    );
    assert_eq!(seen.take(), with);

    // A run that begins hears nothing of what lies there, and its line opens then.
    bytes.lock().unwrap().clear();
    let hart = oer_portable_machine_riscv::OnHart::<0>::host();
    let again = {
        enter(&[fatal]);
        bytes.lock().unwrap().clear();
        let line = mac.closed(&hart);
        let open = seen.listen(line);
        assert_eq!(*bytes.lock().unwrap(), [(21, false), (21, true)]);
        open
    };
    assert_eq!(seen.take(), MacInterruptSeenSet::EMPTY);
    assert_eq!(seen.fatal_word(), None);
    OpenLine::again(&again);
    drop(OpenLine::close(again));
    assert_eq!(bytes.lock().unwrap().last(), Some(&(21, false)));
}
