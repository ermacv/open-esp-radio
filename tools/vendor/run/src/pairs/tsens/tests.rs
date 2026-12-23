use super::*;
use oer_portable_machine_model::{Access, Direction, Width};
use oer_soc_espressif_esp32s31_hal::radio::phy::i2c::Host;
use oer_soc_espressif_esp32s31_testing_models::regions;

fn command(direction: ReadWrite, dac: u8) -> Step {
    Step::Command(Command {
        host: Host::Host0,
        direction,
        address: DAC.address(),
        byte: DAC.insert_truncated(0, dac),
    })
}

fn master(value: u32) -> Step {
    Step::Access(Access {
        region: regions::i2c_ana_mst::REGION,
        offset: oer_portable_values_address_space::Offset::new(0x20),
        width: Width::Word,
        direction: Direction::Write,
        value,
    })
}

fn code(value: u32) -> Step {
    Step::Access(Access {
        region: regions::lp_tsens::REGION,
        offset: oer_portable_values_address_space::Offset::new(0),
        width: Width::Word,
        direction: Direction::Read,
        value,
    })
}

/// The vendor's read: the master's word, the DAC's read finding `found`,
/// the code, then where it writes, its field write of `written`.
fn vendor(found: u8, written: Option<u8>) -> Vec<Step> {
    let mut steps = vec![master(1), command(ReadWrite::Read, found), code(0)];
    if let Some(written) = written {
        steps.extend([
            master(1),
            command(ReadWrite::Read, found),
            master(1),
            command(ReadWrite::Write, written),
        ]);
    }
    steps
}

#[test]
fn at_a_dac_of_the_table_ours_is_the_vendor_s_exactly() {
    for dac in [5, 7, 15, 11, 10] {
        let steps = vendor(dac, Some(11));
        assert_eq!(expected(case(dac, 0), &steps), steps, "DAC {dac}");
    }
}

#[test]
fn at_reset_ours_primes_then_writes_its_own_selection() {
    // Code 0 is DAC 5's range's -20 °C: it leaves the range, and ours
    // selects DAC 15; the vendor wrote what its table's fifth entry gave.
    let ours = expected(case(0, 0), &vendor(0, Some(11)));
    assert_eq!(
        ours,
        [
            master(1),
            command(ReadWrite::Read, 0),
            // The prime: the vendor's field write, reading 0, writing 5.
            master(1),
            command(ReadWrite::Read, 0),
            master(1),
            command(ReadWrite::Write, 5),
            code(0),
            // Ours's selection from DAC 5's range, reading 5.
            master(1),
            command(ReadWrite::Read, 5),
            master(1),
            command(ReadWrite::Write, 15),
        ]
    );
    // Code 200 lies in DAC 5's range: ours writes nothing after the prime.
    let ours = expected(case(0, 200), &vendor(0, Some(15)));
    assert_eq!(
        ours,
        [
            master(1),
            command(ReadWrite::Read, 0),
            master(1),
            command(ReadWrite::Read, 0),
            master(1),
            command(ReadWrite::Write, 5),
            code(0),
        ]
    );
}

#[test]
fn steps_not_of_the_three_parts_are_expected_as_the_vendor_s() {
    // No DAC command, or no code after it: ours is expected to be the
    // vendor's, and the pair parts where ours primes.
    let none = vec![master(1), code(0)];
    assert_eq!(expected(case(0, 0), &none), none);
    let no_code = vec![master(1), command(ReadWrite::Read, 0)];
    assert_eq!(expected(case(0, 0), &no_code), no_code);
}
