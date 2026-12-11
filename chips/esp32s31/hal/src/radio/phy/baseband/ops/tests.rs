use super::{TonePath0, TxIqToneControlFields, configure_tone_path_0, reset_frontend_txrx};
use crate::radio::phy::registers::BasebandRegisters;
use oer_chips_esp32s31_pac::Bits;
use oer_chips_esp32s31_pac::fe::PhyFedataRecovered;
use std::{vec, vec::Vec};

fn changed(before: &[u32], after: &[u32]) -> Vec<u32> {
    before
        .iter()
        .zip(after)
        .map(|(before, after)| before ^ after)
        .filter(|bits| *bits != 0)
        .collect()
}

#[test]
fn a_restored_tone_control_capture_reproduces_the_word() {
    for fill in [0, u32::MAX, 0x9a5c_3e71] {
        let before = vec![fill; 31956 / 4];
        let mut after = before.clone();
        let mut block = BasebandRegisters::host(&mut after).expect("memory holds it");
        let captured = TxIqToneControlFields::capture(&block);
        captured.restore(&mut block);
        assert_eq!(TxIqToneControlFields::capture(&block), captured);
        assert!(changed(&before, &after).is_empty(), "{fill:#x}");
    }
}

#[test]
fn a_tone_path_edge_zeroes_both_reserved_lanes_and_keeps_the_high_nibble() {
    let before = vec![u32::MAX; 31956 / 4];
    let mut after = before.clone();
    let mut block = BasebandRegisters::host(&mut after).expect("memory holds it");
    configure_tone_path_0(
        &mut block,
        TonePath0 {
            selector_high: 0x12,
            negated_step: 0x34,
            tone: crate::types::PhyTone::Armed,
            mismatch_mode: Bits::constant::<5>(),
            polarity: Bits::constant::<4>(),
        },
    );
    let control = block.fe.read_tone_path_0_control();
    assert_eq!(control.selector_high(), 0x12);
    assert_eq!(control.negated_step_or_attenuation(), 0x34);
    assert_eq!(
        control.tone_enable_or_arm(),
        oer_chips_esp32s31_pac::fe::tone_path_0_control::ToneEnableOrArm::Armed
    );
    assert_eq!(control.bits_19_21_opaque().get(), 5);
    assert_eq!(control.txiq_polarity_image().get(), 4);
    assert_eq!(control.bits_8_9_opaque().get(), 0);
    assert_eq!(control.bits_22_23_opaque().get(), 0);
    assert_eq!(control.bits_28_31_opaque().get(), 0xf, "the RMW keeps it");
    assert_eq!(changed(&before, &after).len(), 1);
}

#[test]
fn the_frontend_reset_ends_with_both_reset_bits_raised_and_keeps_every_other_bit() {
    for initial in [0xffff_ffff_u32, 0x01ff_f000, 0x0600_0000, 0x9155_aa55, 0] {
        let mut memory: Vec<u32> = vec![initial; oer_chips_esp32s31_pac::instances::fe::SIZE / 4];
        let mut block = PhyFedataRecovered::host(&mut memory).expect("memory holds the block");
        reset_frontend_txrx(&mut block);
        let raised = block.read_word_0440_opaque();
        assert!(raised.tx_rx_reset_bit_25() && raised.tx_rx_reset_bit_26());
        drop(block);
        let differing: Vec<u32> = changed(
            &[initial; oer_chips_esp32s31_pac::instances::fe::SIZE / 4],
            &memory,
        );
        assert!(differing.len() <= 1, "one word at most");
        for bits in differing {
            assert_eq!(bits & initial, 0, "the edges only raise the reset bits");
            assert!(bits.count_ones() <= 2);
        }
    }
}

#[test]
fn rx_gain_dc_calibration_writes_its_named_state_and_keeps_the_word() {
    use crate::types::PhyRxGainDcCalibration as Calibration;
    for (fill, state, expected) in [
        (0, Calibration::Enabled, 0b11),
        (u32::MAX, Calibration::Disabled, 0b00),
        (0x9a5c_3e71, Calibration::Enabled, 0b11),
        (0x9a5c_3e71, Calibration::Disabled, 0b00),
    ] {
        let before = vec![fill; 31956 / 4];
        let mut after = before.clone();
        let mut block = BasebandRegisters::host(&mut after).expect("memory holds it");
        super::set_rx_gain_dc_calibration(&mut block, state);
        let control = block.fe.read_rx_gain_dc_control();
        // SOURCE: ROM `phy_set_rx_gain_cal_dc`: bits 6:5 are 0b11 before the
        // calibration graph and 0b00 in its cleanup.
        assert_eq!(control.bits_5_6_opaque().get(), expected, "{fill:#x}");
        assert_eq!(control.bits_5_6_opaque_variant(), Some(state));
        // Only those two bits of the one word may change.
        for bits in changed(&before, &after) {
            assert_eq!(bits & !(0b11 << 5), 0, "{fill:#x}: {bits:#x}");
        }
    }
}

/// The ADC rate's two registers on the journal of register accesses,
/// against the PAC's accessors with literal values on a second journal.
mod adc_rate {
    use oer_chips_esp32s31_pac::fe::adc_rate_and_front_end_control::{Bit0Opaque, Bit1Opaque};
    use oer_tools_test_journal::{AsWritten, JournalLog, Unmarked, compare_runs};

    use crate::{
        phy_blocks_mut,
        radio::{
            domain::PhyHardware,
            phy::{
                devices::{PbusScript, PhyDevices, WifiBaseband},
                i2c::PhyAdcRate,
                registers::journal::{HostIdle, JournalPlacement, RadioMemories, with_hardware},
            },
        },
        system::owner::SharedPhyAccess,
    };

    type Devices = PhyDevices<AsWritten>;
    type Hardware<'h, 'a> = PhyHardware<'h, JournalPlacement<'a, Devices, Unmarked>>;

    fn on_journal(log: &mut JournalLog<Devices>, run: impl FnOnce(&mut Hardware<'_, '_>)) {
        let memories = RadioMemories::new(log, 0);
        with_hardware(log, memories, run).expect("each memory holds its block's window");
    }

    #[test]
    fn the_owner_s_adc_rate_writes_bit_1_then_bit_0_of_its_word() {
        // SOURCE: ROM_REV0 `phy_adc_rate_set` (0x2f82_a6d2): two fresh-read
        // writes, bit 1 first, each one for the high rate, zero for the low.
        for (rate, high) in [(PhyAdcRate::High, true), (PhyAdcRate::Low, false)] {
            let difference = compare_runs(
                || {
                    PhyDevices::new(
                        PbusScript::Idle(HostIdle::AtFirstRead),
                        WifiBaseband::Enabled,
                        AsWritten,
                    )
                },
                |log| {
                    on_journal(log, |hardware| hardware.configure_adc_rate(rate));
                },
                |log| {
                    on_journal(log, |hardware| {
                        let fe = &mut phy_blocks_mut(hardware).phy_baseband_config_oracle.fe;
                        fe.modify_adc_rate_and_front_end_control(|w| {
                            w.set_bit_1_opaque(if high {
                                Bit1Opaque::High
                            } else {
                                Bit1Opaque::Low
                            });
                        });
                        fe.modify_adc_rate_and_front_end_control(|w| {
                            w.set_bit_0_opaque(if high {
                                Bit0Opaque::High
                            } else {
                                Bit0Opaque::Low
                            });
                        });
                    });
                },
            );
            assert_eq!(difference, None, "{rate:?}");
        }
    }
}
