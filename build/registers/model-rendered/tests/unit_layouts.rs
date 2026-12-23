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
use registers::{
    Driver,
    layouts::{PairLow, PulseRecordControl},
};

#[test]
fn a_unit_s_field_holds_a_word_of_the_unit_s_own_layout() {
    let mut memory = [0_u32, 0xffff_00aa];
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
