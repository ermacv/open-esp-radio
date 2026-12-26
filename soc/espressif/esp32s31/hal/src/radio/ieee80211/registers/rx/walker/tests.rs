//! The walker's operations, as a ring calls them, against the register
//! operations they are.

use oer_ip_espressif_wifi_mac_block::registers::{rx_last_descriptor, rx_next_descriptor};
use oer_portable_machine_model::{JournalLog, Read, Unmarked, compare_runs, offset};
use oer_portable_memory_dma::DmaRef;

use super::{held::Operations, of};
use crate::radio::ieee80211::registers::WifiRxDmaRegisters;
use crate::radio::ieee80211::registers::journal::{with_mac_parts, words};
use crate::radio::phy::registers::journal::{JournalPlacement, RadioMemories};

type Answer = fn(&Read) -> u32;
type Log = JournalLog<Answer, Unmarked>;
type Registers<'l> = WifiRxDmaRegisters<JournalPlacement<'l, Answer, Unmarked>>;

/// `run` over the walker's registers, every word `fill`.
fn over<R>(log: &mut Log, fill: u32, run: impl FnOnce(&mut Registers<'_>) -> R) -> R {
    let memories = RadioMemories::new(log, fill);
    with_mac_parts(log, memories, |mut parts| run(&mut parts.walker))
        .expect("each memory holds its block's window")
}

/// Each operation makes its register operation's accesses, and makes some.
#[test]
fn each_operation_is_its_register_operation() {
    type Run = fn(&mut Registers<'_>);
    let pairs: [(&str, Run, Run); 6] = [
        (
            "prefix",
            |walker| of(walker).initialize_prefix(),
            |walker| walker.initialize_mac_rx_buffer_prefix(),
        ),
        (
            "base",
            |walker| of(walker).write_base(DmaRef::model(0x2f00_1240)),
            |walker| walker.write_mac_rx_descriptor_base(DmaRef::model(0x2f00_1240)),
        ),
        (
            "enable",
            |walker| of(walker).enable(),
            |walker| walker.publish_mac_rx_walker_enable(),
        ),
        (
            "disable",
            |walker| of(walker).disable(),
            |walker| walker.clear_mac_rx_walker_enable(),
        ),
        (
            "ring",
            |walker| of(walker).ring(),
            |walker| walker.request_mac_rx_descriptor_reload(),
        ),
        (
            "fence",
            |walker| of(walker).fence(),
            |walker| walker.order_device_accesses(),
        ),
    ];
    let answers: fn() -> Answer = || |read| read.written();
    for (name, held, register) in pairs {
        for fill in [0, u32::MAX] {
            let parted = compare_runs(
                answers,
                |log| over(log, fill, held),
                |log| over(log, fill, register),
            );
            assert_eq!(parted, None, "{name} from {fill:#x}");
        }
        let mut log = Log::new(answers());
        over(&mut log, 0, held);
        assert!(!log.entries().is_empty(), "{name}");
    }
}

/// The cursor is LAST, then NEXT, each its low address bits.
#[test]
fn the_cursor_is_last_then_next() {
    let mut log = Log::new(|read| {
        if read.region != words::REGION {
            read.written()
        } else if read.offset == offset!(rx_last_descriptor::OFFSET) {
            0xabc0_1240
        } else if read.offset == offset!(rx_next_descriptor::OFFSET) {
            0xdef0_1250
        } else {
            read.written()
        }
    });
    assert_eq!(
        over(&mut log, 0, |walker| of(walker).cursor()),
        (0x1240, 0x1250)
    );
}
