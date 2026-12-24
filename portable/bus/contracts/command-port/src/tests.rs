use super::*;
use oer_portable_values_counter::Ticks;

#[test]
fn a_command_holds_its_length_less_one_and_its_value() {
    let opcode = Opcode::constant::<16, 0x4040>();
    assert_eq!(opcode.last_bit().get(), 15);
    assert_eq!(opcode.value(), 0x4040);
    assert_eq!(Opcode::constant::<8, 0xff>().last_bit().get(), 7);
}

#[test]
fn no_dummy_cycles_is_no_dummy_phase() {
    assert_eq!(Dummy::constant::<0>(), Dummy::None);
    assert_eq!(
        Dummy::constant::<16>(),
        Dummy::Cycles(Index::constant::<15>())
    );
    assert_eq!(
        Dummy::constant::<64>(),
        Dummy::Cycles(Index::constant::<63>())
    );
}

#[test]
fn a_word_address_is_thirty_two_bits() {
    assert_eq!(
        AddressPhase::word(2),
        AddressPhase::Bits {
            last_bit: Index::constant::<31>(),
            value: 2
        }
    );
}

#[test]
fn the_longest_octal_ddr_transaction_counts_each_phase_at_sixteen_bits_a_cycle() {
    // One cycle of command, two of address, 64 dummy, 32 of sixteen words.
    assert_eq!(OctalDdr.longest_cycles(), Ticks::new(1 + 2 + 64 + 32));
}

#[test]
fn the_longest_single_edge_transaction_counts_each_phase_on_its_lines() {
    // Sixteen command bits, a 32-bit address, 64 dummy, 512 data bits.
    assert_eq!(
        SpiMode::Single.longest_cycles(),
        Ticks::new(16 + 32 + 64 + 512)
    );
    assert_eq!(
        SpiMode::DualOutput.longest_cycles(),
        Ticks::new(16 + 32 + 64 + 256)
    );
    assert_eq!(
        SpiMode::DualIo.longest_cycles(),
        Ticks::new(16 + 16 + 64 + 256)
    );
    assert_eq!(
        SpiMode::QuadOutput.longest_cycles(),
        Ticks::new(16 + 32 + 64 + 128)
    );
    assert_eq!(
        SpiMode::QuadIo.longest_cycles(),
        Ticks::new(16 + 8 + 64 + 128)
    );
}

#[test]
fn a_chip_select_s_times_are_held_less_one() {
    let timing = ChipSelectTiming::constant::<4, 1, 32>();
    assert_eq!(
        (
            timing.setup().get(),
            timing.hold().get(),
            timing.hold_delay().get()
        ),
        (3, 0, 31)
    );
}
