use super::*;

#[test]
fn pure_channel_frequency_helpers_match_24ghz_reference_edges() {
    assert_eq!(rom_code_mhz(1), 2_412);
    assert_eq!(rom_code_mhz(11), 2_462);
    assert_eq!(rom_code_mhz(14), 2_484);
    assert_eq!(rom_code_mhz(2_462), 2_462);
    let number = |mhz| ChannelNumber::of(TableFrequency::clamped(mhz)).number();
    assert_eq!(number(2_412), 1);
    assert_eq!(number(2_462), 11);
    assert_eq!(number(2_484), 14);
    // Below the first centre, the ROM's byte of a negative quotient.
    assert_eq!(number(2_400), 49);
    assert_eq!(
        ChannelNumber::of(TableFrequency::clamped(2_413)).centre_mhz(),
        2_412
    );
}

#[test]
fn a_frequency_s_channel_number_is_phy_mhz2ieee_s() {
    assert_eq!(
        ChannelNumber::of(TableFrequency::clamped(2_462)).number(),
        11
    );
    // An off-grid frequency has the number it truncates to.
    assert_eq!(
        ChannelNumber::of(TableFrequency::clamped(2_413)).number(),
        1
    );
    assert_eq!(
        ChannelNumber::of(TableFrequency::clamped(2_484)).number(),
        14
    );
}

#[test]
fn the_registration_s_channel_is_the_vendor_s_channel_11() {
    assert_eq!(REGISTRATION_CHANNEL.frequency.mhz(), 2_462);
    assert_eq!(
        ChannelNumber::of(REGISTRATION_CHANNEL.frequency).number(),
        11
    );
    assert_eq!(REGISTRATION_CHANNEL.width, crate::PhyChannelWidth::Mhz20);
}

#[test]
fn a_clamped_frequency_is_its_own_inside_the_table_and_the_nearer_end_outside() {
    for mhz in [2_400, 2_412, 2_462, 2_484] {
        assert_eq!(TableFrequency::clamped(mhz).mhz(), mhz);
    }
    assert_eq!(TableFrequency::clamped(0).mhz(), 2_400);
    assert_eq!(TableFrequency::clamped(2_399).mhz(), 2_400);
    assert_eq!(TableFrequency::clamped(2_485).mhz(), 2_484);
    assert_eq!(TableFrequency::clamped(5_180).mhz(), 2_484);
}

#[test]
fn the_gain_request_reads_the_tx_power_s_curve_corrections_and_adjustment() {
    let tx = crate::tx::chain::TxResults::UNMEASURED;
    let power = tx.power();
    let request = wifi_tx_gain_request(&tx, crate::analog::rfpll::table_frequency!(6), -2);
    assert_eq!(ChannelNumber::of(request.frequency).number(), 6);
    assert_eq!(request.base_and_delta, -2);
    assert_eq!(request.correction, power.power_adjustment);
    assert_eq!(
        request.calibration_curve,
        [
            power.power_curve[0],
            power.power_curve[1],
            power.power_curve[2],
            power.point_corrections[0],
            power.point_corrections[1],
            power.point_corrections[2],
        ]
    );
}

#[test]
fn the_seed_packs_two_halfwords_a_word_row_by_row() {
    let rows = [[1, 2, 3, 4], [5, 6, 7, 8], [9, 10, 11, 12]];
    assert_eq!(
        packed_seed(&rows),
        [
            0x0002_0001,
            0x0004_0003,
            0x0006_0005,
            0x0008_0007,
            0x000a_0009,
            0x000c_000b,
        ]
    );
}

#[test]
fn retained_wake_tx_cap_selects_both_channel_group_nibbles() {
    let capacitance = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06];
    assert_eq!(
        retained_tx_cap_value(crate::analog::rfpll::table_frequency!(1), capacitance),
        0x21
    );
    assert_eq!(
        retained_tx_cap_value(crate::analog::rfpll::table_frequency!(3), capacitance),
        0x21
    );
    assert_eq!(
        retained_tx_cap_value(crate::analog::rfpll::table_frequency!(4), capacitance),
        0x43
    );
    assert_eq!(
        retained_tx_cap_value(crate::analog::rfpll::table_frequency!(8), capacitance),
        0x43
    );
    assert_eq!(
        retained_tx_cap_value(crate::analog::rfpll::table_frequency!(9), capacitance),
        0x65
    );
    assert_eq!(
        retained_tx_cap_value(crate::analog::rfpll::table_frequency!(13), capacitance),
        0x65
    );
}

#[test]
fn the_tx_cap_command_selects_one_channel_group_s_byte() {
    let capacitance = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06];
    assert_eq!(
        tx_cap_value(crate::analog::rfpll::table_frequency!(1), capacitance),
        0xc1
    );
    assert_eq!(
        tx_cap_value(crate::analog::rfpll::table_frequency!(4), capacitance),
        0xc3
    );
    assert_eq!(
        tx_cap_value(crate::analog::rfpll::table_frequency!(13), capacitance),
        0xc5
    );
}

/// `phy_set_chan_cal_interp`: channels 1 to 6 interpolate between the
/// curve's first two points in fifths, 6 to 11 between its second and
/// third, and past 11 the third point plus two; the ROM's division
/// truncates toward zero.
#[test]
fn the_curve_interpolates_in_fifths_and_adds_two_past_channel_eleven() {
    let curve = [0, 20, -10, 0, 0, 0];
    let at = |channel| {
        interpolate_tx_gain_curve(
            crate::analog::rfpll::TableFrequency::new(channel).expect("a channel of the table"),
            curve,
        )
    };
    assert_eq!(at(1), 0);
    assert_eq!(at(2), 4);
    assert_eq!(at(4), 12);
    assert_eq!(at(6), 20);
    assert_eq!(at(8), 8);
    assert_eq!(at(9), 2);
    assert_eq!(at(11), -10);
    assert_eq!(at(12), -8);
    assert_eq!(at(13), -8);
}

/// `phy_get_tx_gain_value`'s target: the base and delta, plus 0x54, less
/// the correction.
#[test]
fn the_gain_target_is_the_base_plus_0x54_less_the_correction() {
    let generator = begin_wifi_tx_gain(PhyWifiTxGainRequest {
        frequency: crate::analog::rfpll::table_frequency!(1),
        calibration_curve: [0; 6],
        correction: 3,
        base_and_delta: 10,
    });
    assert_eq!(generator.target, 91);
    let generator = begin_wifi_tx_gain(PhyWifiTxGainRequest {
        frequency: crate::analog::rfpll::table_frequency!(1),
        calibration_curve: [0; 6],
        correction: -5,
        base_and_delta: -20,
    });
    assert_eq!(generator.target, 69);
}

/// The walk over the gain table needs it to fall entry by entry.
#[test]
fn the_gain_table_falls_entry_by_entry() {
    assert!(
        WIFI_TX_GAIN_TABLE_HIGH
            .windows(2)
            .all(|pair| pair[0] > pair[1])
    );
}
