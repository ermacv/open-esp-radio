use super::{
    PhyFrequencyCapCorrection, PhyFrequencyTableParameters, PhyFrequencyTableRequest, RecordWord,
    TableEntry, payload_bits, phy_frequency_cap_adjusted_word, phy_frequency_memory_record,
    phy_frequency_xtal_duty, read_word, record_address,
};
use crate::analog::crystal_duty::CrystalDuty;
use crate::analog::rfpll::SynthesizerFrequency;
use oer_portable_machine_mmio::LayoutWord;

/// The arithmetic of rev0 ROM `phy_get_freq_mem_addr`, whole: `base + index * stride + offset`, retained to the
/// sixteen-bit frequency-memory address domain.
const fn phy_get_freq_mem_addr(base: u32, stride: u32, index: u32, offset: u32) -> u16 {
    oer_portable_values_bounded::bits::U16::<16>::field_u32::<0>(
        base.wrapping_add(index.wrapping_mul(stride))
            .wrapping_add(offset),
    )
    .get()
}

const REQUEST: PhyFrequencyTableRequest = PhyFrequencyTableRequest {
    parameters: PhyFrequencyTableParameters {
        middle_xtal_duty: CrystalDuty::of(0x2a),
        outer_xtal_duty: CrystalDuty::of(0x35),
        sdm_register_six_upper: 0xa8,
    },
    low_frequency_cap: crate::analog::rfpll::CapacitorReading::of(0x0c8),
    high_frequency_cap: crate::analog::rfpll::CapacitorReading::of(0x118),
};

#[test]
fn frequency_memory_address_matches_wrapping_rom_arithmetic() {
    assert_eq!(phy_get_freq_mem_addr(0x20, 7, 84, 6), 0x272);
    assert_eq!(phy_get_freq_mem_addr(0xffff_ffff, 0xffff_ffff, 2, 3), 0);
}

#[test]
fn record_addresses_match_the_rom_arithmetic() {
    let mut words = 0;
    let mut entry = Some(TableEntry::FIRST);
    while let Some(current) = entry {
        let mut word = Some(RecordWord::CapAndSdm);
        let mut word_index = 0;
        while let Some(written) = word {
            assert_eq!(
                record_address(current, written).get(),
                phy_get_freq_mem_addr(0x20, 7, current.to_u32(), word_index * 3)
            );
            words += 1;
            word_index += 1;
            word = written.next();
        }
        entry = current.next();
    }
    assert_eq!(words, 85 * 3);
}

#[test]
fn cap_adjustment_preserves_the_rom_mask_and_reencodes_bit_eight() {
    assert_eq!(
        phy_frequency_cap_adjusted_word(
            read_word(0x00aa_bffe),
            PhyFrequencyCapCorrection::from_delta(2),
        ),
        Some(read_word(0x0000_ff00))
    );
    assert_eq!(
        phy_frequency_cap_adjusted_word(
            read_word(0x00aa_ff01),
            PhyFrequencyCapCorrection::from_delta(-2),
        ),
        Some(read_word(0x0000_bfff))
    );
    assert_eq!(crate::analog::rfpll::table_frequency!(11).index().get(), 62);
    assert_eq!(
        crate::analog::rfpll::table_frequency!(2_462).index().get(),
        62
    );
}

#[test]
fn crystal_duty_preserves_both_unsigned_vendor_boundaries() {
    assert_eq!(
        phy_frequency_xtal_duty(
            SynthesizerFrequency::from_mhz(0x967),
            CrystalDuty::of(0x2a),
            CrystalDuty::of(0x35)
        ),
        CrystalDuty::of(0x35)
    );
    assert_eq!(
        phy_frequency_xtal_duty(
            SynthesizerFrequency::from_mhz(0x968),
            CrystalDuty::of(0x2a),
            CrystalDuty::of(0x35)
        ),
        CrystalDuty::of(0x35)
    );
    assert_eq!(
        phy_frequency_xtal_duty(
            SynthesizerFrequency::from_mhz(0x974),
            CrystalDuty::of(0x2a),
            CrystalDuty::of(0x35)
        ),
        CrystalDuty::of(0x35)
    );
    assert_eq!(
        phy_frequency_xtal_duty(
            SynthesizerFrequency::from_mhz(0x975),
            CrystalDuty::of(0x2a),
            CrystalDuty::of(0x35)
        ),
        CrystalDuty::of(0x2a)
    );
    assert_eq!(
        phy_frequency_xtal_duty(
            SynthesizerFrequency::from_mhz(0x99b),
            CrystalDuty::of(0x2a),
            CrystalDuty::of(0x35)
        ),
        CrystalDuty::of(0x2a)
    );
    assert_eq!(
        phy_frequency_xtal_duty(
            SynthesizerFrequency::from_mhz(0x99c),
            CrystalDuty::of(0x2a),
            CrystalDuty::of(0x35)
        ),
        CrystalDuty::of(0x35)
    );
}

#[test]
fn record_packs_cap_sdm_and_duty_without_a_backing_table() {
    assert_eq!(
        phy_frequency_memory_record(REQUEST, TableEntry::constant::<0>())
            .payloads()
            .map(payload_bits),
        [0x00a8_bfc8, 0x0030_0000, 0x35]
    );
    assert_eq!(
        phy_frequency_memory_record(REQUEST, TableEntry::constant::<64>())
            .payloads()
            .map(payload_bits),
        [0x00a9_ff18, 0x0032_2222, 0x35]
    );
    assert_eq!(
        phy_frequency_memory_record(REQUEST, TableEntry::constant::<84>())
            .payloads()
            .map(payload_bits),
        [0x00ae_ff31, 0x0032_cccc, 0x35]
    );
}

#[test]
fn modeled_frequency_records_match_the_old_packing() {
    for (low, high) in [(0, 0), (0, 511), (511, 0), (200, 280)] {
        for upper in [0, 7, 8, 0x55, 0xf8, 0xff] {
            let request = PhyFrequencyTableRequest {
                low_frequency_cap: crate::analog::rfpll::CapacitorReading::of(low),
                high_frequency_cap: crate::analog::rfpll::CapacitorReading::of(high),
                parameters: PhyFrequencyTableParameters {
                    sdm_register_six_upper: upper,
                    ..REQUEST.parameters
                },
            };
            for index in [0, 1, 42, 64, 84] {
                let frequency = 0x960 + u16::from(index);
                let cap = super::interpolated_cap(
                    crate::analog::rfpll::CapacitorReading::of(low),
                    crate::analog::rfpll::CapacitorReading::of(high),
                    TableEntry::try_from_byte(index).expect("an entry of the table"),
                );
                let cap = u16::from_le_bytes([cap.low_byte(), cap.high_bit()]);
                let sdm = crate::analog::rfpll::calculate_rfpll_sdm(
                    SynthesizerFrequency::from_mhz(frequency),
                )
                .bytes();
                let cap_high = 0xbf | (((cap >> 8) as u8 & 1) << 6);
                let sdm_low = sdm[0] | (upper & 0xf8);
                let old = [
                    (u32::from(cap) & 0xff)
                        | (u32::from(cap_high) << 8)
                        | (u32::from(sdm_low) << 16),
                    u32::from(sdm[1]) | (u32::from(sdm[2]) << 8) | (u32::from(sdm[3]) << 16),
                    u32::from(
                        phy_frequency_xtal_duty(
                            SynthesizerFrequency::from_mhz(frequency),
                            request.parameters.middle_xtal_duty,
                            request.parameters.outer_xtal_duty,
                        )
                        .get(),
                    ),
                ];
                assert_eq!(
                    phy_frequency_memory_record(
                        request,
                        TableEntry::try_from_byte(index).expect("an entry of the table"),
                    )
                    .payloads()
                    .map(payload_bits),
                    old
                );
            }
        }
    }
}

#[test]
fn modeled_cap_correction_writes_only_nine_bit_codes_as_the_rom_does() {
    for raw in [0, 1, 0x00aa_bf00, 0x00aa_bfff, 0x00aa_ffff, 0x00ff_ffff] {
        for delta in [i16::MIN, -512, -5, -1, 0, 1, 2, 512, i16::MAX] {
            let correction = PhyFrequencyCapCorrection::from_delta(delta);
            let cap = i32::try_from((raw & 0xff) | ((raw >> 6) & 0x100)).unwrap();
            let adjusted = cap + i32::from(delta);
            let word = phy_frequency_cap_adjusted_word(read_word(raw), correction);
            if (0..=0x1ff).contains(&adjusted) {
                // The ROM's word for a code in range: bits 15 and 13:8 kept,
                // the low byte and bit 8 at bit 14 placed, nothing spilled.
                let adjusted = u32::try_from(adjusted).unwrap();
                let rom = (raw & 0xbf00) | (adjusted & 0xff) | ((adjusted >> 8) << 14);
                assert_eq!(word.map(|word| word.word()), Some(rom), "{raw:#x} {delta}");
            } else {
                assert_eq!(word, None, "{raw:#x} {delta}");
            }
        }
    }
}

#[test]
fn modeled_frequency_i2c_commands_match_old_bytes_and_field_updates() {
    for byte in 0..=u8::MAX {
        {
            for (index, descriptor) in super::frequency_i2c_descriptors(byte, byte, byte)
                .into_iter()
                .enumerate()
            {
                // The shared RX gain calibration's enable is set:
                // `phy_param[0x1af]` = 1.
                let old_data = match index {
                    2 => [byte & 0xf7, 0, 0],
                    7 => [byte | 8, 0, 0],
                    8 => [byte, 0, 0],
                    10 => [byte | 4, byte & !4, byte | 4],
                    _ => [0; 3],
                };
                let words = match index {
                    10 => 3,
                    _ => 1,
                };
                let register_block = u32::from(descriptor.address.block())
                    | (u32::from(descriptor.address.index()) << 8);
                let mut written = std::vec::Vec::new();
                descriptor.each(|_, word, _| written.push(payload_bits(word)));
                let old = old_data[..words]
                    .iter()
                    .map(|data| register_block | (u32::from(*data) << 16))
                    .collect::<std::vec::Vec<_>>();
                assert_eq!(written, old, "{index}");
            }
        }
    }
}

/// rev0 ROM `phy_pll_cap_mem_update` restores the low byte of MHz less
/// 0x60: on every frequency of the table that byte is the table's index.
#[test]
fn the_rom_s_restored_byte_is_the_table_s_index_on_every_frequency() {
    for mhz in 2_400_u16..=2_484 {
        let restored = mhz.wrapping_sub(0x60).to_le_bytes()[0];
        assert_eq!(
            crate::analog::rfpll::TableFrequency::clamped(mhz)
                .index()
                .to_u8(),
            restored,
            "{mhz}"
        );
    }
}
