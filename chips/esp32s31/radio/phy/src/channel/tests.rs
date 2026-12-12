use super::*;

const fn request(channel_or_frequency: u16) -> ChannelRequest {
    ChannelRequest {
        channel_or_frequency,
        cbw: 0,
    }
}

#[test]
fn pure_channel_frequency_helpers_match_24ghz_reference_edges() {
    assert_eq!(channel_to_frequency(1), 2_412);
    assert_eq!(channel_to_frequency(11), 2_462);
    assert_eq!(channel_to_frequency(14), 2_484);
    assert_eq!(channel_to_frequency(2_462), 2_462);
    assert_eq!(frequency_to_channel(2_412), 1);
    assert_eq!(frequency_to_channel(2_462), 11);
    assert_eq!(frequency_to_channel(2_484), 14);
}

#[test]
fn a_request_the_profile_admits_names_its_channel_and_its_table_frequency() {
    let validated = request(11)
        .validate(crate::Channel14Mic::Off)
        .expect("channel 11 is admitted");
    assert_eq!(
        validated.tuned,
        Tuned {
            channel: 11,
            cbw: 0
        }
    );
    assert_eq!(validated.frequency.mhz(), 2_462);
    // An off-grid MHz input tunes the channel it truncates to, at the MHz
    // it names.
    let off_grid = request(2_413)
        .validate(crate::Channel14Mic::Off)
        .expect("2 413 MHz is admitted");
    assert_eq!(off_grid.tuned.channel, 1);
    assert_eq!(off_grid.frequency.mhz(), 2_413);
}

#[test]
fn channel_14_tunes_to_the_table_s_last_frequency() {
    for input in [14, 2_484] {
        let validated = request(input)
            .validate(crate::Channel14Mic::Off)
            .expect("channel 14 is admitted");
        assert_eq!(
            validated.tuned,
            Tuned {
                channel: 14,
                cbw: 0
            }
        );
        assert_eq!(validated.frequency.mhz(), 2_484);
    }
}

#[test]
fn channels_outside_1_to_14_are_refused() {
    for channel in [0, 15] {
        assert_eq!(
            request(channel).validate(crate::Channel14Mic::Off),
            Err(PhyChipChannelFailure::UnsupportedChannel(channel))
        );
    }
}

#[test]
fn channel_14_s_option_on_is_refused_on_every_channel() {
    for channel in [1, 11, 14] {
        assert_eq!(
            request(channel).validate(crate::Channel14Mic::On),
            Err(PhyChipChannelFailure::Channel14MicEnabled)
        );
    }
}

#[test]
fn the_gain_request_reads_the_tx_power_s_curve_corrections_and_adjustment() {
    let tx = crate::tx::chain::TxResults::UNMEASURED;
    let power = tx.power();
    let request = wifi_tx_gain_request(&tx, 6, -2);
    assert_eq!(request.channel, 6);
    assert_eq!(request.base_and_delta, -2);
    assert_eq!(request.correction, power.power_adjustment);
    assert_eq!(
        request.calibration_curve,
        [
            power.power_curve[0] as u8,
            power.power_curve[1] as u8,
            power.power_curve[2] as u8,
            power.point_corrections[0] as u8,
            power.point_corrections[1] as u8,
            power.point_corrections[2] as u8,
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
    assert_eq!(retained_tx_cap_value(1, capacitance), 0x21);
    assert_eq!(retained_tx_cap_value(3, capacitance), 0x21);
    assert_eq!(retained_tx_cap_value(4, capacitance), 0x43);
    assert_eq!(retained_tx_cap_value(8, capacitance), 0x43);
    assert_eq!(retained_tx_cap_value(9, capacitance), 0x65);
    assert_eq!(retained_tx_cap_value(13, capacitance), 0x65);
}

#[test]
fn the_tx_cap_command_selects_one_channel_group_s_byte() {
    let capacitance = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06];
    assert_eq!(tx_cap_value(1, capacitance), 0xc1);
    assert_eq!(tx_cap_value(4, capacitance), 0xc3);
    assert_eq!(tx_cap_value(13, capacitance), 0xc5);
}

/// `phy_set_chan_cal_interp`: channels 1 to 6 interpolate between the
/// curve's first two points in fifths, 6 to 11 between its second and
/// third, and past 11 the third point plus two; the ROM's division
/// truncates toward zero.
#[test]
fn the_curve_interpolates_in_fifths_and_adds_two_past_channel_eleven() {
    let curve = [0, 20, (-10_i8) as u8, 0, 0, 0];
    let at = |channel| interpolate_tx_gain_curve(channel, curve);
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
        channel: 1,
        calibration_curve: [0; 6],
        correction: 3,
        base_and_delta: 10,
    });
    assert_eq!(generator.target, 91);
    let generator = begin_wifi_tx_gain(PhyWifiTxGainRequest {
        channel: 1,
        calibration_curve: [0; 6],
        correction: -5,
        base_and_delta: -20,
    });
    assert_eq!(generator.target, 69);
}
