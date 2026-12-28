use super::{
    ChannelCbwFields, bss_tx_offset, channel_cbw_fields, configure_nrx_frequency,
    configure_nrx_frequency_between_samples, nrx_frequency_quotient, rv32_signed_div,
};
use crate::radio::phy::frequency::PhyChannelWidth;
use crate::radio::phy::registers::FrequencyRegisters;
use oer_portable_values_bounded::bits::U32;
use std::vec;

#[test]
fn bss_offsets_are_the_rom_branches_of_each_width_s_code() {
    assert_eq!(bss_tx_offset(PhyChannelWidth::Mhz20).get(), 0);
    assert_eq!(bss_tx_offset(PhyChannelWidth::Mhz40SecondaryAbove).get(), 2);
    assert_eq!(bss_tx_offset(PhyChannelWidth::Mhz40SecondaryBelow).get(), 1);
}

#[test]
fn channel_cbw_fields_are_the_rom_path_of_each_width_s_code() {
    // Codes 0, 2 and 3 through the path below 16: the code less two,
    // saturating, then the two flags.
    assert_eq!(
        channel_cbw_fields(PhyChannelWidth::Mhz20),
        cbw_fields(0, 0, 0, 0)
    );
    assert_eq!(
        channel_cbw_fields(PhyChannelWidth::Mhz40SecondaryAbove),
        cbw_fields(0, 0, 1, 1)
    );
    assert_eq!(
        channel_cbw_fields(PhyChannelWidth::Mhz40SecondaryBelow),
        cbw_fields(1, 1, 1, 1)
    );
}

#[test]
fn nrx_division_matches_the_complete_rv32_input_domain() {
    assert_eq!(rv32_signed_div(80, 0), -1);
    assert_eq!(rv32_signed_div(i32::MIN, -1), i32::MIN);
    assert_eq!(rv32_signed_div(-1_610_612_736, 7), -230_087_533);

    assert_eq!(nrx_frequency_quotient(0, 0), 0xffff_ffff);
    // The whole quotient; the field keeps its low 24 bits, 0x49_2493.
    assert_eq!(nrx_frequency_quotient(0x19, 7), 0xf249_2493);
    // The shift is the RV32 `sll`'s: its low five bits, so 0x20 shifts by
    // nothing and 0x21 by one.
    assert_eq!(nrx_frequency_quotient(0x20, 7), 11);
    assert_eq!(nrx_frequency_quotient(0x21, 7), 22);
}

#[test]
fn the_nrx_frequency_keeps_the_high_fields_it_read_and_stores_the_quotient() {
    for fill in [0, u32::MAX, 0x2300_0000] {
        let mut memory = vec![fill; 31976 / 4];
        let mut registers = FrequencyRegisters::host(&mut memory).expect("memory holds the block");
        let read = registers.wifi_bb.read_nrx_frequency_control();
        let shift = read.frequency_numerator_shift().get() + read.bits_29_31_opaque().get() * 0x20;
        configure_nrx_frequency(&mut registers, 2412);
        let written = registers.wifi_bb.read_nrx_frequency_control();
        assert_eq!(
            written.frequency_numerator_shift(),
            read.frequency_numerator_shift()
        );
        assert_eq!(written.bits_29_31_opaque(), read.bits_29_31_opaque());
        assert_eq!(
            written.frequency_reciprocal().get(),
            nrx_frequency_quotient(shift, 2412) & 0x00ff_ffff
        );
    }
}

#[test]
fn the_nrx_shift_comes_from_the_first_sample_and_the_high_fields_from_the_second() {
    // The first sample: shift selector 0x03 + 1 * 0x20.
    let mut memory = vec![0x2300_0000; 31976 / 4];
    let mut registers = FrequencyRegisters::host(&mut memory).expect("memory holds the block");
    let first_shift = 0x03 + 0x20;
    // The word the second sample reads: high fields 0x05 and 0.
    let second_low = oer_portable_values_bounded::bits::U32::<5>::new(0x05).expect("five bits");
    let second_high = oer_portable_values_bounded::bits::U32::<3>::new(0).expect("three bits");
    let second_shift = 0x05;
    assert_ne!(
        nrx_frequency_quotient(first_shift, 2412),
        nrx_frequency_quotient(second_shift, 2412)
    );
    let mut between_samples = 0;
    configure_nrx_frequency_between_samples(&mut registers, 2412, |registers| {
        between_samples += 1;
        registers.wifi_bb.modify_nrx_frequency_control(|w| {
            w.set_frequency_reciprocal(oer_portable_values_bounded::bits::U32::constant::<0>())
                .set_frequency_numerator_shift(second_low)
                .set_bits_29_31_opaque(second_high);
        });
    });
    assert_eq!(between_samples, 1);
    let written = registers.wifi_bb.read_nrx_frequency_control();
    assert_eq!(written.frequency_numerator_shift(), second_low);
    assert_eq!(written.bits_29_31_opaque(), second_high);
    assert_eq!(
        written.frequency_reciprocal().get(),
        nrx_frequency_quotient(first_shift, 2412) & 0x00ff_ffff
    );
}

/// The four fields' values, each checked to fit its field.
fn cbw_fields(
    tx_offset: u32,
    control_0: u32,
    control_1_high: u32,
    control_1_low: u32,
) -> ChannelCbwFields {
    ChannelCbwFields {
        tx_offset: U32::new(tx_offset).unwrap(),
        control_0: U32::new(control_0).unwrap(),
        control_1_high: U32::new(control_1_high).unwrap(),
        control_1_low: U32::new(control_1_low).unwrap(),
    }
}

/// The synthesizer's mode and bandwidth operations on the journal of
/// register accesses, each against the PAC's accessors with literal values
/// on a second journal, over memory of no bits and of every bit set.
mod operations {
    use oer_portable_values_bounded::bits::U32;

    use super::super::configure_channel_cbw;
    use crate::{
        phy_blocks_mut,
        radio::phy::{
            on_journal::{Placement, quiet, same_accesses},
            registers::FrequencyRegisters,
        },
    };

    fn same_on_frequency(
        operation: impl for<'a> Fn(&mut FrequencyRegisters<Placement<'a>>),
        expected: impl for<'a> Fn(&mut FrequencyRegisters<Placement<'a>>),
    ) {
        for fill in [0, u32::MAX] {
            same_accesses(
                quiet,
                fill,
                |hardware| operation(&mut phy_blocks_mut(hardware).phy_frequency_channel_oracle),
                |hardware| expected(&mut phy_blocks_mut(hardware).phy_frequency_channel_oracle),
            );
        }
    }

    #[test]
    fn the_channel_bandwidth_writes_the_offset_then_the_three_fields() {
        // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_bb_cbw_chan_cfg`):
        // code 3 gives the offset 1, control 0 1, control 1 1 and 1; code 2
        // gives 0, 0, 1 and 1; code 0 gives 0, 0, 0 and 0.
        use crate::radio::phy::frequency::PhyChannelWidth;
        for (cbw, offset, control_0, high, low) in [
            (
                PhyChannelWidth::Mhz40SecondaryBelow,
                U32::constant::<1>(),
                U32::constant::<1>(),
                U32::constant::<1>(),
                U32::constant::<1>(),
            ),
            (
                PhyChannelWidth::Mhz40SecondaryAbove,
                U32::constant::<0>(),
                U32::constant::<0>(),
                U32::constant::<1>(),
                U32::constant::<1>(),
            ),
            (
                PhyChannelWidth::Mhz20,
                U32::constant::<0>(),
                U32::constant::<0>(),
                U32::constant::<0>(),
                U32::constant::<0>(),
            ),
        ] {
            same_on_frequency(
                |frequency| configure_channel_cbw(frequency, cbw),
                |frequency| {
                    frequency.wifi_mac.modify_channel_tx_offset_control(|w| {
                        w.set_primary_20_channel_offset(offset);
                    });
                    frequency.wifi_bb.modify_channel_cbw_control_0(|w| {
                        w.set_primary_position(control_0);
                    });
                    frequency.wifi_bb.modify_channel_cbw_control_1(|w| {
                        w.set_width_mode(high);
                    });
                    frequency.wifi_bb.modify_channel_cbw_control_1(|w| {
                        w.set_channel_width(low);
                    });
                },
            );
        }
    }
}
