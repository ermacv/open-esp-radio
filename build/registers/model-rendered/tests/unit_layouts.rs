//! A unit's registers with the unit's own memory layouts beside them: a field
//! that carries a layout's word takes and gives the layout's type.

#[expect(
    dead_code,
    reason = "a synthetic unit's rendering, of which a test uses a part"
)]
mod registers {
    include!(concat!(env!("OUT_DIR"), "/unit_layouts.rs"));
}
use oer_portable_machine_mmio::Block;
use oer_portable_memory_dma::{DmaRef, DmaWindow, DmaWindowAddress};
use registers::{
    Driver,
    layouts::{Node, NodeBuffer, NodeNext, PairLow, PulseRecordControl, Ring},
};

/// The memory of the test's instance.
struct Memory;
impl DmaWindow for Memory {
    const RANGE: core::ops::Range<u32> = 0x2f00_0000..0x2f08_0000;
}

#[test]
fn a_unit_s_field_holds_a_word_of_the_unit_s_own_layout() {
    let mut memory = [0_u32, 0xffff_00aa, 0, 0, 0];
    {
        let mut driver = Driver::new(Block::host(&mut memory).expect("memory holds the block"));
        driver.modify_record(|record| {
            record.set_value_control(PulseRecordControl::ZERO.with_count(0x5a));
        });
        driver.modify_tag(|tag| {
            tag.set_low_low(PairLow::ZERO.with_low_value(0x3c));
        });
        assert_eq!(driver.read_record().value_control().count(), 0x5a);
        assert_eq!(driver.read_tag().low_low().low_value(), 0x3c);
    }
    assert_eq!(memory[0], 0x0005_a000);
    assert_eq!(memory[1] & 0xffff, 0x3caa);
}

/// An address goes into a register whole, or as its low bits beside the high
/// ones, which are the instance's memory's; the other fields keep their value.
#[test]
fn a_unit_s_register_takes_the_address_of_its_node_in_the_instance_s_memory() {
    let mut memory = [0, 0, 0xffff_ffff, 0x8000_0000, 0];
    let node = DmaRef::<Node<Memory>>::model(0x2f01_2340);
    {
        let mut driver = Driver::new(Block::host(&mut memory).expect("memory holds the block"));
        driver.modify_head(|head| {
            head.set_node(node);
        });
        driver.modify_next(|next| {
            next.set_node_low(node);
        });
        driver.modify_window::<Memory>(|window| {
            window.set_node_high_prefix();
        });
    }
    assert_eq!(memory, [0, 0, 0x2f01_2340, 0x8001_2340, 0x2f00_0000]);
}

/// A node holds addresses of the memory it is placed for.
#[test]
fn a_unit_s_node_holds_addresses_of_the_instance_s_memory() {
    let ring = Ring::<Memory>::zeroed();
    let (first, second) = (ring.entry(0).expect("one"), ring.entry(1).expect("two"));
    first
        .buffer()
        .write(NodeBuffer::ZERO.with_address(DmaWindowAddress::model(0x2f00_0100)));
    first
        .next()
        .write(NodeNext::ZERO.with_address(Some(DmaRef::model(0x2f00_000c))));
    second.next().write(NodeNext::default().with_address(None));
    assert_eq!(first.buffer().read().address(), 0x2f00_0100);
    assert_eq!(first.next().read().address(), 0x2f00_000c);
    assert_eq!(second.next().read(), NodeNext::ZERO);
    assert_eq!(Node::<Memory>::PLACEMENT, [Memory::RANGE]);
    assert_eq!(size_of::<Ring<Memory>>(), 24);
}
