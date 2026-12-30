//! The device's operations over a port that records each transaction and
//! answers a chosen input, or runs out.

use std::vec::Vec;

use oer_portable_bus_contracts_command_port::{
    AddressPhase, Data, Dummy, INPUT_WORDS, MappedWrite, OctalDdr, Opcode, Transaction,
};
use oer_portable_values_bounded::Index;

use super::*;

/// A port that records what it was asked to run.
struct Recorder {
    transactions: Vec<Transaction<OctalDdr>>,
    /// The first input word, or `None` to run out.
    input: Option<u32>,
}

struct Ended(u32);

impl Input for Ended {
    fn word(&self, index: Index<INPUT_WORDS>) -> u32 {
        if index.get() == 0 { self.0 } else { 0 }
    }
}

#[derive(Debug, Eq, PartialEq)]
struct RanOut;

impl CommandPort for Recorder {
    type Mode = OctalDdr;
    type Wait = ();
    type Exhausted = RanOut;
    type Ended<'a> = Ended;

    fn transact(&mut self, transaction: &Transaction<OctalDdr>, (): ()) -> Result<Ended, RanOut> {
        self.transactions.push(*transaction);
        self.input.map(Ended).ok_or(RanOut)
    }
}

fn recorder(input: Option<u32>) -> Recorder {
    Recorder {
        transactions: Vec::new(),
        input,
    }
}

#[test]
fn a_pair_is_read_by_one_mode_register_read_at_its_address_with_the_caller_s_dummy() {
    let mut port = recorder(Some(0xdead_8d42));
    let pair = read_pair(
        &mut port,
        registers::mr0::ADDRESS,
        Dummy::constant::<16>(),
        (),
    );
    assert_eq!(pair, Ok([0x42, 0x8d]));
    assert_eq!(
        port.transactions,
        [Transaction {
            mode: OctalDdr,
            opcode: Opcode::constant::<16, 0x4040>(),
            address: AddressPhase::word(0),
            dummy: Dummy::constant::<16>(),
            data: Data::In {
                last_bit: Index::constant::<15>()
            },
        }]
    );
}

#[test]
fn a_pair_is_written_by_one_mode_register_write_its_first_register_in_the_low_byte() {
    let mut port = recorder(Some(0));
    assert_eq!(
        write_pair(&mut port, registers::mr8::ADDRESS, [0x0b, 0x01], ()),
        Ok(())
    );
    assert_eq!(
        port.transactions,
        [Transaction {
            mode: OctalDdr,
            opcode: Opcode::constant::<16, 0xc0c0>(),
            address: AddressPhase::word(8),
            dummy: Dummy::None,
            data: Data::Out {
                last_bit: Index::constant::<15>(),
                word: 0x010b,
            },
        }]
    );
}

#[test]
fn a_wait_that_runs_out_is_the_operation_s_error() {
    let mut port = recorder(None);
    assert_eq!(
        read_pair(
            &mut port,
            registers::mr2::ADDRESS,
            Dummy::constant::<16>(),
            ()
        ),
        Err(RanOut)
    );
    assert_eq!(
        write_pair(&mut port, registers::mr4::ADDRESS, [0, 0], ()),
        Err(RanOut)
    );
    assert_eq!(port.transactions.len(), 2);
}

#[test]
fn every_named_density_is_its_size_and_another_code_names_none() {
    use registers::mr2::Density;
    for (code, bytes) in [(1, 4), (3, 8), (5, 16), (7, 32), (6, 64)] {
        let density = density(code).expect("a named code");
        assert_eq!(density_bytes(density).get(), bytes * 1024 * 1024);
    }
    assert_eq!(density(0), None);
    assert_eq!(density(2), None);
    assert_eq!(density(5), Some(Density::Mib16));
}

#[test]
fn the_250_mhz_row_agrees_with_the_mapped_access_and_the_mode_registers() {
    let speed = speeds::MHZ_250;
    assert_eq!(speed.mode_register_read, Dummy::constant::<16>());
    let access = mapped::access(speed.sync_read, speed.sync_write);
    let MappedWrite::Command(write) = access.write else {
        panic!("the die takes mapped writes");
    };
    assert_eq!(
        (access.read.opcode.value(), write.opcode.value()),
        (0x0000, 0x8080)
    );
    assert_eq!(
        (access.read.dummy, write.dummy),
        (Dummy::constant::<34>(), Dummy::constant::<16>())
    );
    assert_eq!(access.address_last_bit.get(), 31);
    assert_eq!(
        registers::mr0::READ_LATENCY.extract(speed.mr0_read_latency.apply(0)),
        6
    );
    assert_eq!(
        registers::mr4::WRITE_LATENCY.extract(speed.mr4_write_latency.apply(0)),
        3
    );
    assert_eq!(
        (
            CHIP_SELECT.setup().get(),
            CHIP_SELECT.hold().get(),
            CHIP_SELECT.hold_delay().get()
        ),
        (3, 3, 2)
    );
}
