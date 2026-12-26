//! The walker's operations, as a ring calls them, against the register
//! operations they are.

use oer_portable_machine_mmio::{Block, Fence, hook::Hooked};
use oer_portable_machine_model::{Entry, Read, compare_runs, offset};
use oer_portable_memory_dma::{DmaRef, DmaWindowAddress};

use super::{Limits, ReceiveWalker, held::Operations};
use crate::receive::tests::{Log, Memory, region};
use crate::registers::layouts::WifiRxDmaDescriptor;
use crate::registers::{RxDma, rx_last_descriptor, rx_next_descriptor};

type Answer = fn(&Read) -> u32;
type Registers<'l> = ReceiveWalker<Hooked<'l, Log>>;

/// `run` over the walker's registers, every word `fill`.
fn over<R>(log: &mut Log, fill: u32, run: impl FnOnce(&mut Registers<'_>) -> R) -> R {
    let memory = log.block(region(), fill);
    let block = Block::hooked(&*log, memory).expect("the memory holds the block");
    run(&mut ReceiveWalker::new(RxDma::new(block)))
}

/// The operations of `walker`, as a ring over the tests' memory has them.
fn of<'w>(walker: &'w mut Registers<'_>) -> &'w mut impl Operations<Memory> {
    walker
}

/// The limits of some ring.
fn limits() -> Limits {
    let ends = |first, last| [first, last].map(DmaWindowAddress::<Memory>::model);
    Limits::round(
        ends(0x2f00_0100, 0x2f00_0124),
        ends(0x2f00_0200, 0x2f00_05ff),
    )
}

/// Each operation makes its register operation's accesses, and makes some.
#[test]
fn each_operation_is_its_register_operation() {
    type Run = fn(&mut Registers<'_>);
    let pairs: [(&str, Run, Run); 6] = [
        (
            "prefix",
            |walker| of(walker).initialize_prefix(limits()),
            |walker| walker.initialize_mac_rx_buffer_prefix::<Memory>(limits()),
        ),
        (
            "base",
            |walker| {
                of(walker).write_base(DmaRef::<WifiRxDmaDescriptor<Memory>>::model(0x2f00_1240))
            },
            |walker| {
                walker.write_mac_rx_descriptor_base(DmaRef::<WifiRxDmaDescriptor<Memory>>::model(
                    0x2f00_1240,
                ))
            },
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
        if read.offset == offset!(rx_last_descriptor::OFFSET) {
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

/// The cursor's two reads, LAST and NEXT, a fence behind each.
#[test]
fn the_cursor_reads_its_two_words_in_order() {
    let mut log = Log::new(Read::written);
    let (alone, whole) = {
        let memory = log.block(region(), 0);
        let log = &log;
        let block = Block::hooked(log, memory).expect("the memory holds the block");
        let mut walker = ReceiveWalker::new(RxDma::new(block));
        let _ = walker.mac_rx_last_descriptor_low();
        let _ = walker.mac_rx_next_descriptor();
        let alone = log.entries();
        let _ = of(&mut walker).cursor();
        (alone, log.entries())
    };
    let fence = Entry::Fence(Fence::All);
    let [last, next] = alone.as_slice() else {
        panic!("two reads: {alone:?}");
    };
    assert_eq!(
        whole.get(2..),
        Some([*last, fence, *next, fence].as_slice())
    );
}
