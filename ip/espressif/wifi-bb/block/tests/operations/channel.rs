//! What the baseband holds of a channel, each operation against the generated accessors with literal
//! values.

use core::cell::Cell;

use oer_ip_espressif_wifi_bb_block::channel::{PhyChannelWidth, ReceiverMhz};
use oer_portable_machine_model::{JournalLog, OneBlock, Read};
use oer_portable_values_bounded::bits::U32;

use super::on_journal::{on_journal, same};

/// SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL: `phy_bb_bss_cbw40` gives 2 for code 2, 1 for code 3
/// and 0 otherwise; `phy_bb_cbw_chan_cfg` the code less two, saturating.
#[test]
fn the_primary_s_places_are_the_rom_s_of_each_width_s_code() {
    for (width, bss, channel) in [
        (PhyChannelWidth::Mhz20, 0, 0),
        (PhyChannelWidth::Mhz40SecondaryAbove, 2, 0),
        (PhyChannelWidth::Mhz40SecondaryBelow, 1, 1),
    ] {
        assert_eq!(width.bss_primary_offset().get(), bss, "{width:?}");
        assert_eq!(width.primary_offset().get(), channel, "{width:?}");
    }
}

/// SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_bb_cbw_chan_cfg`): code 3 gives 1, 1 and 1;
/// code 2 gives 0, 1 and 1; code 0 gives 0, 0 and 0.
#[test]
fn the_width_writes_its_three_fields() {
    for (width, position, mode, field) in [
        (
            PhyChannelWidth::Mhz40SecondaryBelow,
            U32::constant::<1>(),
            U32::constant::<1>(),
            U32::constant::<1>(),
        ),
        (
            PhyChannelWidth::Mhz40SecondaryAbove,
            U32::constant::<0>(),
            U32::constant::<1>(),
            U32::constant::<1>(),
        ),
        (
            PhyChannelWidth::Mhz20,
            U32::constant::<0>(),
            U32::constant::<0>(),
            U32::constant::<0>(),
        ),
    ] {
        same(
            |bb| bb.channel.configure_width(width),
            |bb| {
                bb.channel.modify_channel_cbw_control_0(|w| {
                    w.set_primary_position(position);
                });
                bb.channel.modify_channel_cbw_control_1(|w| {
                    w.set_width_mode(mode);
                });
                bb.channel.modify_channel_cbw_control_1(|w| {
                    w.set_channel_width(field);
                });
            },
        );
    }
}

/// SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_bb_reg_init`).
#[test]
fn the_receiver_s_frequency_begins_with_the_rom_s_image() {
    same(
        |bb| bb.channel.initialize_receiver_frequency(),
        |bb| {
            bb.channel.modify_nrx_frequency_control(|w| {
                w.set_frequency_reciprocal(U32::constant::<0x433af>());
            });
            bb.channel.modify_nrx_frequency_control(|w| {
                w.set_frequency_numerator_shift(U32::constant::<0x17>());
            });
        },
    );
}

/// The word that a run of 2 412 MHz stores, its two reads answered `first` and `second`.
fn stored(first: u32, second: u32) -> u32 {
    let reads = Cell::new(0);
    let answers = |read: &Read| {
        reads.set(reads.get() + 1);
        match reads.get() {
            1 => first,
            2 => second,
            _ => read.word,
        }
    };
    let mut log = JournalLog::new(answers);
    on_journal(&mut log, 0, |bb| {
        bb.channel
            .configure_receiver_frequency(ReceiverMhz::new(2_412));
    });
    let accesses = log.accesses();
    assert_eq!(accesses.len(), 3, "two reads, then one store");
    accesses[2].value
}

/// The shift is of the first sample, its high three bits without effect, as the shift takes five; the
/// high eight bits that are kept are of the second.
///
/// 80 shifted by 23 over 2 412 is 278 229, by 3 it is 0.
#[test]
fn the_shift_comes_from_the_first_sample_and_the_high_fields_from_the_second() {
    assert_eq!(stored(0x1700_0000, 0x1700_0000), 0x1700_0000 | 278_229);
    assert_eq!(stored(0xf7ff_ffff, 0xf7ff_ffff), 0xf700_0000 | 278_229);
    assert_eq!(stored(0x1700_0000, 0xe300_1234), 0xe300_0000 | 278_229);
    assert_eq!(stored(0x0300_0000, 0x1700_0000), 0x1700_0000);
}

/// A frequency of zero, which no channel has, is the RV32 division's -1 in the field's 24 bits.
#[test]
fn a_frequency_of_zero_fills_the_field() {
    let mut log = JournalLog::new(OneBlock(&oer_ip_espressif_testing_words::WIFI_BB));
    on_journal(&mut log, 0, |bb| {
        bb.channel.configure_receiver_frequency(ReceiverMhz::new(0));
    });
    assert_eq!(log.accesses()[2].value, 0x00ff_ffff);
}
