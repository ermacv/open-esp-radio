//! What the MAC, the modem and the analog bus hold of a channel, on the journal of register
//! accesses: each entry against the blocks' accessors with literal values, over memory of no bits
//! and of every bit set.

use oer_portable_values_bounded::bits::U32;

use crate::{
    phy_blocks_mut,
    radio::phy::on_journal::{Hardware, quiet, same_accesses},
};

fn same(operation: impl Fn(&mut Hardware<'_, '_>), expected: impl Fn(&mut Hardware<'_, '_>)) {
    for fill in [0, u32::MAX] {
        same_accesses(quiet, fill, &operation, &expected);
    }
}

#[test]
fn the_bss_bandwidth_writes_its_offset_then_the_modem_s_40_mhz_state() {
    // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL: the primary channel's offset
    // is 2 for bandwidth code 2, 1 for 3 and 0 otherwise; the modem's 40 MHz
    // state clears its adjacent bit 3 either way.
    use super::PhyChannelWidth;
    use oer_soc_espressif_esp32s31_pac::modem_syscon::wifi_bb_cfg::BssCbw40Digital;
    for (cbw, offset, state) in [
        (
            PhyChannelWidth::Mhz20,
            U32::constant::<0>(),
            BssCbw40Digital::Disabled,
        ),
        (
            PhyChannelWidth::Mhz40SecondaryAbove,
            U32::constant::<2>(),
            BssCbw40Digital::Enabled,
        ),
        (
            PhyChannelWidth::Mhz40SecondaryBelow,
            U32::constant::<1>(),
            BssCbw40Digital::Enabled,
        ),
    ] {
        let offset: U32<4> = offset;
        same(
            |hardware| super::configure_bss_cbw(hardware, cbw),
            |hardware| {
                let blocks = phy_blocks_mut(hardware);
                let frequency = &mut blocks.phy_frequency_channel_oracle;
                frequency.wifi_mac.modify_channel_tx_offset_control(|w| {
                    w.set_primary_20_channel_offset(offset);
                });
                blocks.modem_syscon_radio.set_40mhz(state);
            },
        );
    }
}

#[test]
fn the_transmit_capacitor_is_command_slot_one_to_txrf_register_2() {
    same(
        |hardware| super::publish_tx_cap(hardware, 0x9c),
        |hardware| {
            crate::system::owner::analog_bus_mut(hardware).write_command_slot(
                oer_portable_values_bounded::Index::constant::<1>(),
                oer_soc_espressif_esp32s31_pac::analog_i2c::Address::new(0x6b, 2),
                0x9c,
            );
        },
    );
}

#[test]
fn the_common_control_s_preparation_clears_bit_0_and_the_wifi_enable() {
    // SOURCE: BLOB_LIBPHY_PHY_INIT (`register_chipv7_phy`).
    same(
        |hardware| {
            super::prepare_common_phy_control(hardware);
        },
        |hardware| {
            phy_blocks_mut(hardware)
                .modem_syscon_radio
                .clear_cold_start();
        },
    );
}
