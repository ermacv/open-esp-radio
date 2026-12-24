//! The handler over the interrupt table's fixtures: its entry's vector
//! lends the part and the witness, and the keeper's pend is a real `Pend`
//! over a line of the tests that counts its pends.

extern crate std;

use core::sync::atomic::{AtomicU32, Ordering};
use std::boxed::Box;
use std::sync::Mutex;
use std::vec::Vec;

use oer_portable_memory_hand_over::{AffineSpscQueue, Latch};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::{
    MacInterruptSeen, MacInterruptSeenSet,
};
use oer_soc_espressif_family_interrupt_table::{Here, Leaves, Pend, PendLine, Router, WithPend};

use super::{MacEvents, MacRaise, mac_hand_over, wifi_interrupt};

oer_soc_espressif_family_interrupt_table::__fake_parts!();
oer_soc_espressif_family_interrupt_table::__fake_controller!();

/// What the tests' bank was told.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Ack {
    Raw(Option<u32>),
    Status(MacInterruptSeenSet),
}

/// The sample the bank gives at its next entry, and what it was told.
static FATAL: Mutex<Option<u32>> = Mutex::new(None);
static SEEN: Mutex<MacInterruptSeenSet> = Mutex::new(MacInterruptSeenSet::EMPTY);
static ACKS: Mutex<Vec<Ack>> = Mutex::new(Vec::new());

/// The tests' MAC bank: one sample of RAW (its fatal word) and of STATUS.
pub struct Bank;

impl oer_soc_espressif_family_interrupt_table::InterruptSource for Bank {
    const SOURCE: oer_soc_espressif_family_interrupt_table::SourceNumber =
        oer_soc_espressif_family_interrupt_table::SourceNumber::new(3);
}

impl MacEvents for Bank {
    type Raw = Option<u32>;
    type Status = MacInterruptSeenSet;

    fn raw(&self) -> Option<u32> {
        *FATAL.lock().unwrap()
    }

    fn status(&self) -> MacInterruptSeenSet {
        *SEEN.lock().unwrap()
    }

    fn fatal_word(raw: &Option<u32>) -> Option<u32> {
        *raw
    }

    fn seen(status: &MacInterruptSeenSet) -> MacInterruptSeenSet {
        *status
    }

    fn acknowledge_raw(&mut self, raw: Option<u32>) {
        ACKS.lock().unwrap().push(Ack::Raw(raw));
    }

    fn acknowledge_status(&mut self, status: MacInterruptSeenSet) {
        ACKS.lock().unwrap().push(Ack::Status(status));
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
}

/// One entry of the MAC line with `fatal` and `seen` sampled: what the bank
/// was told, and the pends it made of the keeper and of the port.
fn enter(fatal: Option<u32>, seen: MacInterruptSeenSet) -> (Vec<Ack>, [u32; 2]) {
    *FATAL.lock().unwrap() = fatal;
    *SEEN.lock().unwrap() = seen;
    ACKS.lock().unwrap().clear();
    let pends = || [&PENDS, &PORT_PENDS].map(|count| count.load(Ordering::Relaxed));
    let before = pends();
    oer_soc_espressif_family_interrupt_table::__enter!(MacToken);
    let acks = ACKS.lock().unwrap().clone();
    let after = pends();
    (acks, [after[0] - before[0], after[1] - before[1]])
}

#[test]
fn each_kind_of_sample_is_latched_acknowledged_and_pends_whom_it_names() {
    let router = Router::<_, 0, _>::install(FakeController::<0>::new(), InterruptTable);
    let (tokens, _) = oer_soc_espressif_family_interrupt_table::__tokens!();
    let keeper = router.bind(tokens.keeper, KeeperPart::default());
    let port = router.bind(tokens.port, PortPart);
    let (raise, mut seen) = mac_hand_over(
        Box::leak(Box::new(Latch::new())),
        Box::leak(Box::new(AffineSpscQueue::new())),
        Pend::new(&keeper, KeeperLine),
        Pend::new(&port, PortLine),
    );
    let _mac = router.bind(
        tokens.mac,
        WithPend {
            part: Bank,
            pend: raise,
        },
    );
    let none = MacInterruptSeenSet::default();

    // A receive: latched, its STATUS sample acknowledged, the keeper pended.
    let rx = MacInterruptSeen::RxSuccess.set();
    assert_eq!(enter(None, rx), (std::vec![Ack::Status(rx)], [1, 0]));
    assert_eq!(seen.take(), rx);
    assert_eq!(seen.fatal_word(), None);

    // An auxiliary event pends the keeper too.
    let auxiliary = MacInterruptSeen::Auxiliary.set();
    assert_eq!(
        enter(None, auxiliary),
        (std::vec![Ack::Status(auxiliary)], [1, 0])
    );
    assert_eq!(seen.take(), auxiliary);

    // A chain's end, completed or timed out: latched, and the port pended alone.
    for end in [MacInterruptSeen::TxComplete, MacInterruptSeen::TxTimeout] {
        let end = end.set();
        assert_eq!(enter(None, end), (std::vec![Ack::Status(end)], [0, 1]));
        assert_eq!(seen.take(), end);
    }

    // A chain's end with a receive pends both; an unhandled cause nobody, and neither does a
    // collision of queues, which is no end of a chain here.
    let both = rx.union(MacInterruptSeen::TxComplete.set());
    assert_eq!(enter(None, both).1, [1, 1]);
    let others = [
        MacInterruptSeen::Unhandled,
        MacInterruptSeen::TxQueueCollision,
    ];
    for other in others {
        assert_eq!(enter(None, other.set()).1, [0, 0]);
    }
    let [unhandled, collision] = others.map(MacInterruptSeen::set);
    assert_eq!(seen.take(), both.union(unhandled).union(collision));

    // A fatal word with a receive: kept, latched, its RAW sample
    // acknowledged, the receive still pends, and the port is pended for its stop.
    assert_eq!(enter(Some(7), rx), (std::vec![Ack::Raw(Some(7))], [1, 1]));
    assert_eq!(
        seen.take(),
        rx.union(MacInterruptSeen::FatalAssertion.set())
    );

    // A second fatal word while the first lies: not kept, and said so.
    assert_eq!(enter(Some(9), none), (std::vec![Ack::Raw(Some(9))], [0, 1]));
    assert_eq!(
        seen.take(),
        MacInterruptSeen::FatalAssertion
            .set()
            .union(MacInterruptSeen::FatalWordNotKept.set())
    );
    assert_eq!(seen.fatal_word(), Some(7), "the first is kept");

    // Its reader took it: the next is kept again.
    assert_eq!(
        enter(Some(11), none),
        (std::vec![Ack::Raw(Some(11))], [0, 1])
    );
    assert_eq!(seen.take(), MacInterruptSeen::FatalAssertion.set());
    assert_eq!(seen.fatal_word(), Some(11));
}
