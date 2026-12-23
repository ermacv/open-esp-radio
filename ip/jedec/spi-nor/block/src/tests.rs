use oer_portable_bus_contracts_command_port::{AddressPhase, Data, Dummy, MappedWrite, SpiMode};
use oer_portable_values_bounded::Index;

use super::*;

/// Sixteen words: the length less one of a chunk the command port reads.
const CHUNK: Index<{ oer_portable_bus_contracts_command_port::INPUT_WORDS * 32 }> =
    Index::constant::<{ 16 * 32 - 1 }>();

#[test]
fn each_read_is_its_mode_opcode_address_and_dummy_as_the_rom_sends_it() {
    for (transaction, mode, opcode, address_bits, dummy) in [
        (
            commands::read(0x10, CHUNK),
            SpiMode::Single,
            0x03,
            24,
            Dummy::None,
        ),
        (
            commands::fast_read(0x10, CHUNK),
            SpiMode::Single,
            0x0b,
            24,
            Dummy::constant::<8>(),
        ),
        (
            commands::dual_output_read(0x10, CHUNK),
            SpiMode::DualOutput,
            0x3b,
            24,
            Dummy::constant::<8>(),
        ),
        (
            commands::dual_io_read(0x10, CHUNK),
            SpiMode::DualIo,
            0xbb,
            28,
            Dummy::constant::<2>(),
        ),
        (
            commands::quad_output_read(0x10, CHUNK),
            SpiMode::QuadOutput,
            0x6b,
            24,
            Dummy::constant::<8>(),
        ),
        (
            commands::quad_io_read(0x10, CHUNK),
            SpiMode::QuadIo,
            0xeb,
            32,
            Dummy::constant::<4>(),
        ),
    ] {
        assert_eq!(transaction.mode, mode);
        assert_eq!(
            (
                transaction.opcode.value(),
                transaction.opcode.last_bit().get()
            ),
            (opcode, 7)
        );
        let AddressPhase::Bits { last_bit, value } = transaction.address else {
            panic!("a read has an address");
        };
        assert_eq!((last_bit.get() + 1, value), (address_bits, 0x10));
        assert_eq!(transaction.dummy, dummy);
        assert_eq!(transaction.data, Data::In { last_bit: CHUNK });
    }
}

#[test]
fn the_cache_reads_by_the_same_command_and_writes_nothing() {
    let access = mapped::dual_io_read();
    let read = commands::dual_io_read(0, CHUNK);
    assert_eq!(access.mode, read.mode);
    assert_eq!(access.read.opcode, read.opcode);
    assert_eq!(access.read.dummy, read.dummy);
    assert_eq!(access.address_last_bit.get(), 27);
    assert_eq!(access.write, MappedWrite::None);
    assert_eq!(mapped::quad_io_read().address_last_bit.get(), 31);
}
