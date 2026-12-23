//! The direct `mac_txrx_init` transactions.

use oer_portable_values_bounded::Index;
use oer_portable_values_bounded::bits::U32;

use super::{MacPlacement, WifiRadioRegisters, WifiRxDmaRegisters, element};

/// Vendor MAC-delay jitter in the hardware's complete representable range.
/// This value survives the driver/HAL boundary without erasing its proof.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacDelaySlot(Index<11>);

impl MacDelaySlot {
    /// The vendor's `_random() % 11`.
    pub const fn from_random(random: u32) -> Self {
        // Every residue is one of the eleven slots.
        Self(match random % 11 {
            0 => Index::constant::<0>(),
            1 => Index::constant::<1>(),
            2 => Index::constant::<2>(),
            3 => Index::constant::<3>(),
            4 => Index::constant::<4>(),
            5 => Index::constant::<5>(),
            6 => Index::constant::<6>(),
            7 => Index::constant::<7>(),
            8 => Index::constant::<8>(),
            9 => Index::constant::<9>(),
            _ => Index::constant::<10>(),
        })
    }

    /// The slot as its number.
    pub const fn value(self) -> u8 {
        self.0.to_u8()
    }
}

impl<M: MacPlacement> WifiRadioRegisters<M> {
    /// Apply all eighteen direct RMW edges before the first HE callback.
    ///
    /// SOURCE: complete pinned `libpp.a[hal_mac.o]::mac_txrx_init`,
    /// offsets `0x08..0xd0`. Callback effects and the direct suffix remain
    /// outside this deliberately bounded operation.
    pub fn initialize_mac_txrx_prefix(&mut self) {
        let init = &mut self.mac.wifi_mac_txrx_prefix;

        init.modify_txrx_prefix_feature_edges(|w| {
            w.set_bit_31_opaque()
                .set_bit_23_opaque()
                .set_bit_15_opaque()
                .set_bit_13_opaque();
        });
        init.modify_txrx_prefix_feature_edges(|w| {
            w.set_bit_12_opaque();
        });
        init.modify_txrx_prefix_feature_edges(|w| {
            w.set_bit_28_opaque();
        });
        init.modify_mode_control(|w| {
            w.clear_bit_3_opaque();
        });

        for queue in 0..4 {
            init.modify_rx_control_frame_dump(element(queue), |w| {
                w.set_bits_16_22_opaque(U32::constant::<0>())
                    .clear_control_wrapper_enable()
                    .clear_block_ack_request_enable()
                    .clear_block_ack_enable()
                    .clear_ps_poll_enable()
                    .clear_rts_enable()
                    .clear_cts_enable()
                    .clear_ack_enable()
                    .clear_cf_end_enable()
                    .clear_cf_end_ack_enable();
            });
        }
        init.modify_rx_control_frame_dump(element(0), |w| {
            w.set_block_ack_request_enable();
        });
        init.modify_rx_control_frame_dump(element(1), |w| {
            w.set_block_ack_request_enable();
        });
        init.modify_rx_control_frame_dump(element(0), |w| {
            w.set_ps_poll_enable();
        });
        init.modify_rx_control_frame_dump(element(1), |w| {
            w.set_ps_poll_enable();
        });

        init.modify_txrx_prefix_feature_edges(|w| {
            w.set_bit_9_opaque();
        });
        init.modify_control_edges(|w| {
            w.set_bit_0_opaque();
        });
        init.modify_control_edges(|w| {
            w.set_bit_4_opaque();
        });
        init.modify_timing_control(|w| {
            w.set_bit_31_opaque();
        });
        init.modify_timing_control(|w| {
            w.set_bits_20_27_opaque(0x1b);
        });
        init.modify_txrx_prefix_shared_enable_control(|w| {
            w.set_bits_0_1_opaque(U32::constant::<3>());
        });
    }

    /// Apply the on-chip paths of all three HE callbacks in `mac_txrx_init`.
    ///
    /// SOURCE: complete pinned `libpp.a[hal_mac_ctl.o]`
    /// `hal_he_set_mac_delay`, `hal_he_set_ack_rate(0)` and
    /// `hal_he_set_bbrxhung_time(0)`. `delay_slot` is `_random() % 11`.
    ///
    /// The typed slot proves the complete vendor range `0..=10`.
    pub fn initialize_mac_txrx_callbacks(&mut self, delay_slot: MacDelaySlot) {
        let delay_slot = delay_slot.0;

        let callbacks = &mut self.mac.wifi_mac_txrx_callbacks;
        callbacks.modify_delay_primary(|w| {
            w.set_rx_cck_delay(U32::constant::<0x3b9>());
        });
        callbacks.modify_delay_primary(|w| {
            w.set_rx_ofdm_delay(U32::affine::<1, 0xf5, 11>(delay_slot));
        });
        callbacks.modify_delay_primary(|w| {
            w.set_tx_ofdm_delay(U32::constant::<0x5e>());
        });
        callbacks.modify_delay_secondary(|w| {
            w.set_rx_11g_ofdm_delay(U32::affine::<1, 0xfa, 11>(delay_slot));
        });
        callbacks.modify_delay_secondary(|w| {
            w.set_tx_cck_delay(U32::constant::<0x276>());
        });

        callbacks.modify_ack_rate_table(|w| {
            w.set_bpsk_rate(
                oer_ip_espressif_wifi_mac_block::registers::ack_rate_table::BpskRate::Ofdm6m.into(),
            )
            .set_qpsk_rate(
                oer_ip_espressif_wifi_mac_block::registers::ack_rate_table::QpskRate::Ofdm12m
                    .into(),
            )
            .set_qam16_rate(
                oer_ip_espressif_wifi_mac_block::registers::ack_rate_table::Qam16Rate::Ofdm24m
                    .into(),
            )
            .set_bits_24_31_opaque(0);
        });
        callbacks.modify_cts_rate_table(|w| {
            w.set_bpsk_rate(
                oer_ip_espressif_wifi_mac_block::registers::cts_rate_table::BpskRate::Ofdm6m.into(),
            )
            .set_qpsk_rate(
                oer_ip_espressif_wifi_mac_block::registers::cts_rate_table::QpskRate::Ofdm12m
                    .into(),
            )
            .set_qam16_rate(
                oer_ip_espressif_wifi_mac_block::registers::cts_rate_table::Qam16Rate::Ofdm24m
                    .into(),
            )
            .set_bits_24_31_opaque(0);
        });
        callbacks.modify_ack_cck_rate_table(|w| {
            w.set_rate_1m(
                oer_ip_espressif_wifi_mac_block::registers::ack_cck_rate_table::Rate1m::Dsss1m.into(),
            )
            .set_rate_2m(
                oer_ip_espressif_wifi_mac_block::registers::ack_cck_rate_table::Rate2m::Dsss2m.into(),
            )
            .set_rate_2m_short_preamble(
                oer_ip_espressif_wifi_mac_block::registers::ack_cck_rate_table::Rate2mShortPreamble::Dsss2mShort.into(),
            )
            .set_bits_24_27_opaque(U32::constant::<0>())
            .clear_bit_30_opaque();
        });
        callbacks.modify_cts_cck_rate_table(|w| {
            w.set_rate_1m(
                oer_ip_espressif_wifi_mac_block::registers::cts_cck_rate_table::Rate1m::Dsss1m.into(),
            )
            .set_rate_2m(
                oer_ip_espressif_wifi_mac_block::registers::cts_cck_rate_table::Rate2m::Dsss2m.into(),
            )
            .set_rate_2m_short_preamble(
                oer_ip_espressif_wifi_mac_block::registers::cts_cck_rate_table::Rate2mShortPreamble::Dsss2mShort.into(),
            );
        });
        self.set_mac_bb_rx_hang_time();
    }

    /// `hal_he_set_bbrxhung_time(0)`: the baseband's receive hang time.
    ///
    /// SOURCE: complete pinned `libpp.a[hal_mac_ctl.o]::hal_he_set_bbrxhung_time`.
    pub(crate) fn set_mac_bb_rx_hang_time(&mut self) {
        self.mac
            .wifi_mac_txrx_callbacks
            .modify_bb_rx_hang_control(|w| {
                w.set_hang_time(U32::constant::<0x00f>());
            });
    }

    /// Apply all nine direct RMW edges after the three HE callbacks.
    ///
    /// SOURCE: complete pinned `libpp.a[hal_mac.o]::mac_txrx_init`,
    /// offsets `0xee..0x16e`. The vendor's write of the shared radio
    /// initialization word's low twelve bits is the radio system's MAC
    /// reset's (`RadioDomain::reset_wifi_mac_block`): the Bluetooth baseband
    /// writes that word too, and one context writes it.
    pub fn initialize_mac_txrx_suffix(&mut self, rx_dma: &mut WifiRxDmaRegisters<M>) {
        let callbacks = &mut self.mac.wifi_mac_txrx_callbacks;
        callbacks.modify_bb_rx_hang_control(|w| {
            w.set_bit_31_opaque();
        });
        callbacks.modify_bb_rx_hang_control(|w| {
            w.set_bit_30_opaque();
        });
        let init = &mut self.mac.wifi_mac_txrx_suffix;
        init.modify_default_image_a(|w| {
            w.set_bits_0_11_opaque(U32::constant::<0x0f0>());
        });
        init.modify_field_control(|w| {
            w.set_bits_4_7_opaque(U32::constant::<4>());
        });
        init.modify_gate_control(|w| {
            w.set_bits_16_30_opaque(U32::constant::<0x7fff>());
        });
        init.modify_gate_control(|w| {
            w.set_bit_31_opaque();
        });
        init.modify_aux_enable(|w| {
            w.set_bit_1_opaque();
        });
        rx_dma.clear_mac_rx_walker_enable();
    }
}

#[cfg(test)]
mod tests;
