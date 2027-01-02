use super::*;
use oer_portable_machine_model::{Direction, RawAccess, Width};
use oer_soc_espressif_esp32s31_root::analog_i2c::Host;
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
    Step::Access(RawAccess {
        region: regions::i2c_ana_mst::REGION,
        offset: oer_soc_espressif_esp32s31_testing_models::words::ANALOG_SELECTION.offset,
        width: Width::Word,
        direction: Direction::Write,
        value,
    })
}

fn code(value: u32) -> Step {
    Step::Access(RawAccess {
        region: regions::lp_tsens::REGION,
        offset: oer_portable_machine_model::offset!(
            oer_ip_espressif_tsens_block::registers::ctrl::OFFSET
        ),
        width: Width::Word,
        direction: Direction::Read,
        value,
    })
}

/// The vendor's read: the master's word, the DAC's read finding `found`,
/// the code `measured`, then where it writes, its field write of `written`.
fn vendor(found: u8, measured: u32, written: Option<u8>) -> Vec<Step> {
    let mut steps = vec![master(1), command(ReadWrite::Read, found), code(measured)];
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
        let steps = vendor(dac, 0, Some(11));
        assert_eq!(expected(&steps), steps, "DAC {dac}");
    }
}

#[test]
fn a_dac_outside_the_table_ends_ours_at_its_read() {
    for dac in [0, 1, 14] {
        assert_eq!(
            expected(&vendor(dac, 0, Some(11))),
            [master(1), command(ReadWrite::Read, dac)],
            "DAC {dac}"
        );
    }
}

#[test]
fn steps_without_a_dac_are_expected_as_the_vendor_s() {
    let none = vec![master(1), code(0)];
    assert_eq!(expected(&none), none);
}
