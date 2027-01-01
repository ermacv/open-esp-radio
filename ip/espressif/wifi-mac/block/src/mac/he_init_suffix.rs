//! The complete post-power `hal_he_init` suffix and the HE BSR, ER-SU and
//! MPDU-length-table leaves beside it.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::{Index, bits::U32};
use oer_portable_values_power::Dbm;

use super::{Mac, values::MacTxQueueIndex};
use crate::registers::{
    broadcast_ru_high, broadcast_ru_low,
    dictionaries::ErsuAckRate,
    ersu_and_vht_control::{AutoAckAllowErsu, BsrAciHighComparisonMethod},
    protection::SoftwareCts,
};

/// The MAC's minimum transmit power, which the HE init programs and
/// an HE station's Power Capability element advertises.
///
/// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac_tx.o]::hal_set_tx_min_pwr`,
/// called with -11 by `libpp.a[hal_mac_ctl.o]::hal_he_init`; complete
/// `libnet80211.a[ieee80211_he.o]::ieee80211_add_power_cap` writes the
/// result of `hal_get_tx_min_pwr` as the element's minimum.
pub const MINIMUM_TX_POWER: Dbm = Dbm::new(-11);
/// The minimum transmit power, -11 dBm, as the word of the channel's offset holds it: the
/// signed six-bit number's low four bits and its high two. The chip's owner of
/// that word writes them.
pub const MINIMUM_TX_POWER_LOW: U32<4> =
    U32::field::<0>(MINIMUM_TX_POWER.get().cast_unsigned() as u32);
/// The high two bits.
pub const MINIMUM_TX_POWER_HIGH: U32<2> =
    U32::field::<4>(MINIMUM_TX_POWER.get().cast_unsigned() as u32);

impl<P: Placement> Mac<P> {
    /// Clear software CTS requests during cold initialization, retaining RTS.
    ///
    /// SOURCE(esp32s31): `hal_he_init` offsets 0xb6..0xec, four ordered queue RMWs.
    fn clear_software_cts(&mut self) {
        for queue in MacTxQueueIndex::CATEGORIES {
            self.words.modify_protection(queue.bank(), |w| {
                w.set_software_cts(SoftwareCts::None);
            });
        }
    }

    /// Apply the complete HE Buffer Status Report initialization leaf.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac_ctl.o]`
    /// `hal_he_bsr_init`, size `0x50`. All eight fresh-read RMW edges and
    /// their order are preserved. This leaf is reached later by the vendor
    /// STA-node setup, not by `hal_he_init`; omitting that second lifecycle
    /// phase produced `0x2010_4c7c = 0x1082_3c00` instead of the vendor auth
    /// image whose BSR portion is `0x0000_81c1`.
    pub fn init_buffer_status_report(&mut self) {
        let words = &mut self.words;
        words.modify_ersu_and_vht_control(|w| {
            w.set_bsr_enable();
        });
        words.modify_he_default_control(|w| {
            w.set_bsr_update_enable();
        });
        words.modify_ersu_and_vht_control(|w| {
            w.set_ignore_valid_edca();
        });
        words.modify_ersu_and_vht_control(|w| {
            w.set_ignore_valid_tb();
        });
        words.modify_ersu_and_vht_control(|w| {
            w.set_qos_data_update_bsr();
        });
        words.modify_ersu_and_vht_control(|w| {
            w.clear_preac_no_resource_enable_bsr();
        });
        words.modify_ersu_and_vht_control(|w| {
            w.clear_ac_empty_single_bsr();
        });
        words.modify_ersu_and_vht_control(|w| {
            w.set_bsr_aci_high_comparison_method(BsrAciHighComparisonMethod::Method1.into());
        });
    }

    /// Whether an answer may go in the HE extended-range format: what the raw
    /// `ER-SU-Disable` bit of the BSS's HE Operation allows. Where it may, the
    /// four rates of such an answer are written again, the ordinary ones.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac_ctl.o]::hal_he_set_ersu` and its
    /// child `hal_he_set_ersu_ack_rate(0)`, whose four octets are four
    /// fresh-read RMWs and not one full-word write; `libnet80211.a
    /// [ieee80211_he.o]::ieee80211_parse_heopr`, whose format string names
    /// complete-IE byte five bit zero `ER-SU-Disable`. That is the vendor-named
    /// `AUTO_ACK_ALLOW_ERSU` bit's `DISALLOWED`.
    pub fn set_extended_range_single_user(&mut self, allowed: AutoAckAllowErsu) {
        self.words.modify_ersu_and_vht_control(|w| {
            w.set_auto_ack_allow_ersu(allowed);
        });
        match allowed {
            AutoAckAllowErsu::Disallowed => {}
            AutoAckAllowErsu::Allowed => {
                self.set_extended_range_answer_rate(ErsuAckRate::Ordinary);
            }
        }
    }

    /// The four rates of an answer in the extended-range format, one value.
    ///
    /// SOURCE(esp32s31): complete pinned
    /// `libpp.a[hal_mac_ctl.o]::hal_he_set_ersu_ack_rate`, size `0x4e`.
    pub(super) fn set_extended_range_answer_rate(&mut self, rate: ErsuAckRate) {
        let octet = rate.into();
        let words = &mut self.words;
        words.modify_ersu_ack_rate(|w| {
            w.set_rate_0(octet);
        });
        words.modify_ersu_ack_rate(|w| {
            w.set_rate_1(octet);
        });
        words.modify_ersu_ack_rate(|w| {
            w.set_rate_2(octet);
        });
        words.modify_ersu_ack_rate(|w| {
            w.set_rate_3(octet);
        });
    }

    /// The three identifiers whose resource units of a Trigger or of an HE MU
    /// PPDU this station takes beside its own; the third is always zero.
    ///
    /// SOURCE(esp32s31): complete pinned
    /// `libpp.a[hal_mac_ctl.o]::hal_he_set_bcast_ru`, size `0x62`, whose
    /// callers give it zero for the third: six fresh-read RMWs, each enable
    /// before its value.
    pub(super) fn set_broadcast_resource_units(
        &mut self,
        first: U32<{ broadcast_ru_low::VALUE_WIDTH }>,
        second: U32<{ broadcast_ru_high::LOW_VALUE_WIDTH }>,
    ) {
        let words = &mut self.words;
        words.modify_broadcast_ru_low(|w| {
            w.set_enable();
        });
        words.modify_broadcast_ru_low(|w| {
            w.set_value(first);
        });
        words.modify_broadcast_ru_high(|w| {
            w.set_low_enable();
        });
        words.modify_broadcast_ru_high(|w| {
            w.set_low_value(second);
        });
        words.modify_broadcast_ru_high(|w| {
            w.set_high_enable();
        });
        words.modify_broadcast_ru_high(|w| {
            w.set_high_value(U32::ZERO);
        });
    }

    /// The units of a station that has no identifier: beside its own, those of identifier 2045, which
    /// are for random access without an association (IEEE Std 802.11-2024, Table 9-52), as
    /// `hal_he_init` has them.
    pub(super) fn set_unassociated_resource_units(&mut self) {
        self.set_broadcast_resource_units(U32::constant::<2045>(), U32::ZERO);
    }

    /// The packet padding of every HE PPDU that the MAC sends, to whomever: 16 us in each of the five constellations, the most
    /// that a receiver may ask for. The one word is for all peers of both interfaces, so the MAC's start writes it, and
    /// nobody after it.
    ///
    /// DEPARTURE: IEEE Std 802.11-2024, 27.3.13: a PPDU's extension shall not be shorter than what its receiver asks for, and
    /// should be as long. Ours is as long as the longest: a receiver that asks for less has up to 16 us more behind a PPDU.
    /// A station and an access point of one radio have peers that ask for different lengths, and the word has no peer.
    /// The vendor departs the other way: its station writes what its access point asks for, at each association, and its leave
    /// leaves that. The owner's word, 2027-01-01.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac_ctl.o]::hal_he_set_packet_padding_us`
    /// (size `0x70`) replaces the five five-bit durations of `0x2010_4c90`
    /// in five fresh-read RMWs, BPSK first.
    pub fn set_he_packet_padding(&mut self) {
        let measured =
            oer_portable_values_bounded::MEASURE.load(core::sync::atomic::Ordering::SeqCst);
        let longest: U32<5> = if measured == 2 {
            U32::ZERO
        } else {
            U32::constant::<16>()
        };
        let words = &mut self.words;
        words.modify_he_packet_padding(|w| {
            w.set_bpsk_duration(longest);
        });
        words.modify_he_packet_padding(|w| {
            w.set_qpsk_duration(longest);
        });
        words.modify_he_packet_padding(|w| {
            w.set_qam16_duration(longest);
        });
        words.modify_he_packet_padding(|w| {
            w.set_qam64_duration(longest);
        });
        words.modify_he_packet_padding(|w| {
            w.set_qam256_duration(longest);
        });
        let seen = words.read_he_packet_padding();
        let seen = seen.bpsk_duration().get() * 100 + seen.qam256_duration().get();
        oer_portable_values_bounded::SEEN.store(seen, core::sync::atomic::Ordering::SeqCst);
    }

    /// Apply the complete hardware-visible `hal_he_init` suffix.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac_ctl.o]` parent and
    /// reached leaves recorded as `BLOB_LIBPP_HAL_HE_INIT_SUFFIX`. The order
    /// below is 163 writes/RMWs plus both conditional multi-BSSID guard reads.
    /// It starts after the separate `dbg_read_tx_power` traversal. The
    /// vendor's two updates of the PHY's channel TX-offset word inside the
    /// `WIFI_MAC` block (`hal_set_tx_min_pwr(-11)` and bit 17) are the chip's, at the
    /// block's reset: one context writes that word.
    pub(crate) fn init_he_suffix(&mut self) {
        self.set_extended_range_single_user(AutoAckAllowErsu::Allowed);
        // Here the vendor's hal_set_tx_min_pwr(-11): the chip's, at the block's
        // reset.
        self.words.modify_he_default_control(|w| {
            w.set_mpdu_length_offset(U32::constant::<0x17c>());
        });

        // SOURCE(esp32s31): BLOB_LIBPP_HAL_HE_INIT_PIN_20261108, `hal_he_init`
        // +0xa0..0xb2: a whole zero word to each MPDU-length link word, in
        // ascending order (`clear_he_mpdu_length_links`). The older
        // oracle (BLOB_LIBPP_HAL_HE_INIT_SUFFIX) kept bits 31:21.
        self.words.clear_he_mpdu_length_links();

        self.clear_software_cts();

        self.words.modify_mode_control(|w| {
            w.set_bit_2_opaque();
        });
        self.words.modify_he_init_suffix_shared_enable_control(|w| {
            w.set_bit_31_opaque();
        });
        self.words.modify_he_init_suffix_feature_edges(|w| {
            w.set_enable_1();
        });
        self.words.modify_he_init_suffix_feature_edges(|w| {
            w.set_enable_0();
        });
        self.words.modify_tx_mode_control(|w| {
            w.set_beacon_filter_frame_crc_state(U32::constant::<1>());
        });

        self.set_unassociated_resource_units();

        // Complete hal_he_set_uora_parameter with packed argument byte 0x2b.
        self.words.modify_uora_control(|w| {
            w.set_low_window(U32::constant::<7>());
        });
        self.words.modify_uora_control(|w| {
            w.set_high_window(U32::constant::<31>());
        });

        // Here the vendor sets bit 17 of the channel TX-offset word: the chip's,
        // at the block's reset.
        self.words.modify_dump_complete_hesigb(|w| {
            w.clear_enable();
        });
        // SOURCE: BLOB_MAC_VHT_BW_SIGNALING_20261103. The current pinned
        // leaf changes the named enable and preserves the opaque bit 22.
        self.words.modify_ersu_and_vht_control(|w| {
            w.clear_vht_bw_signaling_rts();
        });

        // Two parent RMWs precede the complete clear leaf.
        self.words.modify_multi_bssid_control(|w| {
            w.clear_multi_bssid_enable();
        });
        self.words.modify_multi_bssid_control(|w| {
            w.clear_co_hosted_enable();
        });

        // Complete hal_he_clr_multi_bssid. Preserve its explicit guard read
        // and its repeated ENABLE update even though the parent just cleared
        // the same bit.
        if !self.words.read_multi_bssid_control().co_hosted_enable() {
            self.words.modify_multi_bssid_control(|w| {
                w.clear_multi_bssid_enable();
            });
            self.words.modify_multi_bssid_control(|w| {
                w.set_multi_bssid_mask(0xff);
            });
            self.words.modify_multi_bssid_control(|w| {
                w.set_bssid_byte_5(0);
            });
            self.words.modify_multi_bssid_high(|w| {
                w.set_bssid_index(0);
            });
            for physical in Index::<8>::every().rev() {
                self.words.modify_queue_control(physical, |w| {
                    w.clear_qos_null_to_translated_bss();
                });
            }
        }

        // Complete hal_he_set_co_hosted_bss(0, 0), including its independent
        // guard read and the repeated hosted-mask OR.
        if !self.words.read_multi_bssid_control().multi_bssid_enable() {
            self.words.modify_multi_bssid_control(|w| {
                w.clear_co_hosted_enable();
            });
            self.words.modify_multi_bssid_control(|w| {
                w.set_multi_bssid_mask(0xff);
            });
        }
    }
}

#[cfg(test)]
mod tests;
