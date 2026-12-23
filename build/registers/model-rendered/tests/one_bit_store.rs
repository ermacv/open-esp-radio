//! The counter's `LATCH`, a shared word of one field, one bit at 3: its whole-word stores.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/one_bit_store.rs"));
}
use pac::*;

#[test]
fn a_one_bit_store_writes_the_field_s_bit_alone_or_zero() {
    let mut memory = [0xffff_ffff_u32; 4];
    {
        let counter = counter::Counter::host(&mut memory).expect("memory holds the block");
        counter.store_clear_latch();
    }
    assert_eq!(memory[3], 0, "a clear stores zero in every bit");
    {
        let counter = counter::Counter::host(&mut memory).expect("memory holds the block");
        counter.store_set_latch();
    }
    assert_eq!(memory[3], 1 << 3, "a set stores the field's bit alone");
    for (value, word) in [(false, 0), (true, 1 << 3), (false, 0)] {
        memory[3] = 0xffff_ffff;
        {
            let counter = counter::Counter::host(&mut memory).expect("memory holds the block");
            counter.store_assign_latch(value);
        }
        assert_eq!(memory[3], word, "{value}");
    }
}
