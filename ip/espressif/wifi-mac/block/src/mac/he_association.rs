//! The interface-zero HE20 association: its BSS before authentication, its
//! installation after a successful Association Response and its removal.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::{
    Index,
    bits::{U8, U32},
};

use super::{Mac, beamforming_report::MacBeamformingReportRate, values::MacHeBssColor};
use crate::registers::{
    broadcast_ru_high, bssid_high,
    ersu_and_vht_control::AutoAckAllowErsu,
    he_default_control, he_packet_padding,
    multi_bssid_control::{BssColorEnable, BssidSelect, PartialBssColorEnable},
};

/// The nonzero eleven-bit association identifier.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacAssociationId(U32<{ bssid_high::ASSOCIATION_ID_WIDTH }>);

impl MacAssociationId {
    /// The identifier at `place` of `MOST` that begin at one: its number is the place's and one.
    pub const fn at<const MOST: usize>(place: Index<MOST>) -> Self {
        const {
            if MOST > bssid_high::ASSOCIATION_ID_MAX as usize {
                panic!("the field holds every identifier");
            }
        }
        Self(U32::field::<0>(place.to_u32().saturating_add(1)))
    }
}

/// The least time between the starts of two MPDUs that the peer asks for: the
/// code of the HT Capabilities' Minimum MPDU Start Spacing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacMinimumMpduStartSpacing(U32<{ bssid_high::MINIMUM_MPDU_START_SPACING_WIDTH }>);

impl MacMinimumMpduStartSpacing {
    /// The code as the element holds it.
    pub const fn code(code: U32<{ bssid_high::MINIMUM_MPDU_START_SPACING_WIDTH }>) -> Self {
        Self(code)
    }
}

/// The BSS's default packet extension, which the register counts in steps of
/// four microseconds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacHeDefaultPacketExtension {
    None,
    Us4,
    Us8,
    Us12,
    Us16,
}

impl MacHeDefaultPacketExtension {
    const fn field(self) -> U32<{ he_default_control::DEFAULT_PE_DURATION_WIDTH }> {
        match self {
            Self::None => U32::ZERO,
            Self::Us4 => U32::constant::<1>(),
            Self::Us8 => U32::constant::<2>(),
            Self::Us12 => U32::constant::<3>(),
            Self::Us16 => U32::constant::<4>(),
        }
    }
}

/// The peer's nominal packet padding, which the register counts in
/// microseconds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacHePacketPadding {
    None,
    Us8,
    Us16,
}

impl MacHePacketPadding {
    const fn field(self) -> U32<{ he_packet_padding::BPSK_DURATION_WIDTH }> {
        match self {
            Self::None => U32::ZERO,
            Self::Us8 => U32::constant::<8>(),
            Self::Us16 => U32::constant::<16>(),
        }
    }
}

/// The nominal packet padding of each constellation that the register has a duration for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacHePacketPaddings {
    pub bpsk: MacHePacketPadding,
    pub qpsk: MacHePacketPadding,
    pub qam16: MacHePacketPadding,
    pub qam64: MacHePacketPadding,
    pub qam256: MacHePacketPadding,
}

impl MacHePacketPaddings {
    /// `padding` of every constellation.
    pub const fn all(padding: MacHePacketPadding) -> Self {
        Self {
            bpsk: padding,
            qpsk: padding,
            qam16: padding,
            qam64: padding,
            qam256: padding,
        }
    }
}

/// The exponent of a co-hosted set of BSSIDs: at most eight of the address's
/// bits differ in it.
pub type MacMaxCoHostedBssidIndicator = Index<9>;

/// Hardware-visible subset of one parsed HE20 peer.
///
/// SOURCE(esp32s31): complete pinned `libnet80211.a[ieee80211_he.o]`
/// `ieee80211_parse_hecap` and `ieee80211_parse_heopr`, and complete
/// `libpp.a[hal_mac_ctl.o]` leaves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacHePeerConfig {
    pub packet_padding: MacHePacketPaddings,
    pub default_packet_extension: MacHeDefaultPacketExtension,
    /// The Association Response's BSS color, whether it is enabled and
    /// whether it is partial.
    pub bss_color: MacHeBssColor,
    pub bss_color_enabled: BssColorEnable,
    pub partial_bss_color: PartialBssColorEnable,
    pub extended_range_single_user: AutoAckAllowErsu,
}

/// A set of BSSIDs with one beacon for all, and the place in it of the network that the station joins
/// (IEEE Std 802.11-2024, 11.1.3.8).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacBssidSet {
    /// The bits in which the members' last octets differ.
    differ: u8,
    /// The network's index in the set: zero is the one that sends the beacon.
    index: u8,
    /// The last octet of the BSSID that sends the beacon.
    transmitted: u8,
}

impl MacBssidSet {
    /// The set of `2^n` BSSIDs, `n` the Max BSSID Indicator, 1 to 8, which is `indicator` and one, whose
    /// beacon comes from a BSSID that ends in `transmitted`; the station's network is number `index`.
    /// `None` where the set has no such number.
    ///
    /// ```
    /// use oer_ip_espressif_wifi_mac_block::MacBssidSet;
    /// use oer_portable_values_bounded::Index;
    /// let four = Index::constant::<1>();
    /// assert!(MacBssidSet::new(four, 3, 0x50).is_some());
    /// assert!(MacBssidSet::new(four, 4, 0x50).is_none());
    /// ```
    pub const fn new(indicator: Index<8>, index: u8, transmitted: u8) -> Option<Self> {
        // The indicator and one is eight at the most.
        let members = 2_u32.wrapping_shl(indicator.to_u32());
        let [differ, ..] = members.wrapping_sub(1).to_le_bytes();
        if index > differ {
            return None;
        }
        Some(Self {
            differ,
            index,
            transmitted,
        })
    }
}

/// How the network of an association stands to others of its access point. An access point is of a set
/// with one beacon or of a co-hosted set, never of both (IEEE Std 802.11-2024, 11.1.3.8.1).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacHeNetwork {
    /// Its beacon is its own: the HE Operation's Max Co-Hosted BSSID Indicator, `None` when it announces
    /// no co-hosted set.
    Outside(Option<MacMaxCoHostedBssidIndicator>),
    /// It is in the set that [`Mac::join_bssid_set`] told the MAC of.
    Within(MacBssidSet),
}

/// One interface-zero HE20 association: the peer's parsed state, its network's place among its access
/// point's, the station's association identifier and the access point's minimum MPDU
/// start spacing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacHeAssociation {
    pub peer: MacHePeerConfig,
    pub network: MacHeNetwork,
    pub association_id: MacAssociationId,
    pub minimum_mpdu_start_spacing: MacMinimumMpduStartSpacing,
}

impl<P: Placement> Mac<P> {
    /// Enable interface-zero HE BSSID matching.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac_ctl.o]::hal_he_bssid_init`
    /// (interface zero: two fresh-read RMWs of `0x2010_4020`), tail-calling
    /// the complete `hal_he_set_power_save(0)` (two RMWs of `0x2010_40a0`).
    ///
    /// REDUNDANT: the two bits of the power save. Without `RX_PS_ENABLE`, which neither the vendor nor this sets, the receiver
    /// stops within no PPDU (`HW_WIFIMAC_DOZE_WITHIN_A_PPDU_20261231`). Whether they do anything else is not known, and so
    /// they stay.
    fn initialize_interface_zero_he_bssid(&mut self) {
        let words = &mut self.words;
        words.modify_multi_bssid_control(|w| {
            w.set_he_bssid_enable();
        });
        words.modify_multi_bssid_control(|w| {
            w.set_bssid_select(BssidSelect::Interface0.into());
        });

        words.modify_rx_power_save_control(|w| {
            w.set_intra_ppdu_ps_enable();
        });
        words.modify_rx_power_save_control(|w| {
            w.set_intra_ps_check_bss_color_enable();
        });
    }

    /// Clear the received-color bitmap.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac_ctl.o]::hal_mac_color_clr_bitmap`
    /// (size `0xe`): one RMW setting bit 0 of `0x2010_4048`.
    fn clear_he_color_bitmap(&mut self) {
        self.words.modify_rx_field_control(|w| {
            w.set_color_bitmap_clear();
        });
    }

    /// Publish interface zero's BSS color: enabled with `color` and
    /// `partial`, or disabled with a zero color. In a standing association it is all that
    /// a change of the network's color writes, and the MAC's own answers to a Trigger carry it from
    /// there on; a disabled one they carry as zero, whatever stands in the field
    /// (`HW_WIFIMAC_COLOR_OF_AN_ANSWER_TO_A_TRIGGER_20261231`).
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac_ctl.o]::hal_he_set_bss_color`
    /// (size `0xc2`), interface zero: three fresh-read RMWs of `0x2010_4020`,
    /// the enable bit 27, then the color bits 26:21 (zero when disabled),
    /// then the partial bit 28. Complete pinned
    /// `libnet80211.a[ieee80211_he.o]::cnx_sta_color_change_fn_process`, by which the vendor's station takes an
    /// announced color, calls it and nothing else.
    pub fn set_he_bss_color(
        &mut self,
        enabled: BssColorEnable,
        color: MacHeBssColor,
        partial: PartialBssColorEnable,
    ) {
        let words = &mut self.words;
        words.modify_multi_bssid_control(|w| {
            w.set_bss_color_enable(enabled);
        });
        let color = match enabled {
            BssColorEnable::Enabled => color.field(),
            BssColorEnable::Disabled => U32::ZERO,
        };
        words.modify_multi_bssid_control(|w| {
            w.set_bss_color(color);
        });
        words.modify_multi_bssid_control(|w| {
            w.set_partial_bss_color_enable(partial);
        });
    }

    /// The co-hosted BSS of an HE Operation that announces one with its Max
    /// Co-Hosted BSSID Indicator, or none.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac_ctl.o]::hal_he_set_co_hosted_bss`
    /// (size `0x7c`): nothing while MULTI_BSSID_ENABLE (bit 8 of
    /// `0x2010_4020`) is set; else, co-hosted, set CO_HOSTED_ENABLE (bit 18)
    /// and replace MULTI_BSSID_MASK (bits 16:9) by `(-1 << indicator) & 0xff`
    /// (`sll` takes the shift modulo 32); not co-hosted, clear bit 18 and
    /// set every mask bit. Two fresh-read RMWs either way. Ours does not ask the word whether there is a
    /// set, for its caller knows ([`MacHeNetwork`]), and does not read it once more for a log (the pair
    /// `he-co-hosted`).
    pub fn set_co_hosted_bss(
        &mut self,
        max_co_hosted_bssid_indicator: Option<MacMaxCoHostedBssidIndicator>,
    ) {
        let words = &mut self.words;
        match max_co_hosted_bssid_indicator {
            Some(indicator) => {
                // The indicator is below nine.
                let mask = U8::<8>::field_u32::<0>(u32::MAX.wrapping_shl(indicator.to_u32())).get();
                words.modify_multi_bssid_control(|w| {
                    w.set_co_hosted_enable();
                });
                words.modify_multi_bssid_control(|w| {
                    w.set_multi_bssid_mask(mask);
                });
            }
            None => {
                words.modify_multi_bssid_control(|w| {
                    w.clear_co_hosted_enable();
                });
                words.modify_multi_bssid_control(|w| {
                    w.set_multi_bssid_mask(0xff);
                });
            }
        }
    }

    /// Tell the MAC of the set that the station's network is in, so that it takes the beacon of the
    /// BSSID that sends it. Before the association, where the vendor has it, and
    /// [`Self::clear_he_association`] ends it. A network outside a set has no such call.
    ///
    /// Bit 17 of `0x2010_4080` (`ABORT_FRAMES_FROM_TRANS_BSSID`) is not written: the word is the receive
    /// walker's, with its doorbell, and has one writer, the ring's server. The vendor sets the bit for an
    /// index that is not zero, clears it for zero and leaves it as it is at the set's end. Nothing of
    /// ours sets it, so it stands as the start left it, and the beacons come so.
    ///
    /// **The set works beside HE alone** ([`Self::connect_he_bss`]): without it nothing of another member comes. With
    /// both the whole set is the station's: the MAC passes the group's frames of each member, and acknowledges what any of
    /// them sends to the station, so which of them is its network's is software's to say.
    ///
    /// SOURCE(esp32s31): HW_WIFIMAC_A_SET_OF_BSSIDS_BESIDE_HE_20270101.
    ///
    /// **A station that joined by HT may be told both**: its answers and its own frames are as without them, none in HE.
    ///
    /// SOURCE(esp32s31): HW_WIFIMAC_ANSWERS_OF_HT_BESIDE_THE_WORDS_OF_HE_20270101.
    ///
    /// SOURCE(esp32s31): complete `libpp[hal_mac_ctl.o]::hal_he_set_multi_bssid`, as
    /// `libnet80211[ieee80211_mbssid.o]::sta_update_mbssid` calls it; the pair `bssid-set`.
    pub fn join_bssid_set(&mut self, set: MacBssidSet) {
        let words = &mut self.words;
        for physical in Index::<8>::every().rev() {
            words.modify_queue_control(physical, |w| {
                w.clear_qos_null_to_translated_bss();
            });
        }
        for queue in Index::<3>::every().rev() {
            words.modify_qos_null_translation_control(queue, |w| {
                w.clear_qos_null_ra_to_translated_bss();
            });
        }
        words.modify_multi_bssid_control(|w| {
            w.clear_co_hosted_enable();
        });
        words.modify_multi_bssid_control(|w| {
            w.set_multi_bssid_enable();
        });
        words.modify_multi_bssid_control(|w| {
            w.set_bssid_byte_5(set.transmitted);
        });
        words.modify_multi_bssid_control(|w| {
            w.set_multi_bssid_mask(!set.differ);
        });
        words.modify_multi_bssid_high(|w| {
            w.set_bssid_index(set.index);
        });
    }

    /// The packet padding of each constellation. The vendor has one number for all five, and ours
    /// says each as the peer asks for it (IEEE Std 802.11-2024, 26.12 and Table 26-13).
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac_ctl.o]::hal_he_set_packet_padding_us`
    /// (size `0x70`) replaces the five five-bit durations of `0x2010_4c90`
    /// in five fresh-read RMWs, BPSK first.
    pub fn set_he_packet_padding(&mut self, padding: MacHePacketPaddings) {
        let words = &mut self.words;
        words.modify_he_packet_padding(|w| {
            w.set_bpsk_duration(padding.bpsk.field());
        });
        words.modify_he_packet_padding(|w| {
            w.set_qpsk_duration(padding.qpsk.field());
        });
        words.modify_he_packet_padding(|w| {
            w.set_qam16_duration(padding.qam16.field());
        });
        words.modify_he_packet_padding(|w| {
            w.set_qam64_duration(padding.qam64.field());
        });
        words.modify_he_packet_padding(|w| {
            w.set_qam256_duration(padding.qam256.field());
        });
    }

    /// Begin an HE BSS's connection before authentication: HE BSSID
    /// matching for interface zero, the color bitmap cleared and the BSS
    /// color the scan heard.
    ///
    /// SOURCE(esp32s31): complete pinned `libnet80211.a[wl_cnx.o]::cnx_connect_to_bss`
    /// HE path +0x12a..0x150: `hal_he_bssid_init(0)`,
    /// `hal_mac_color_clr_bitmap()`, then `hal_he_set_bss_color(0, enabled,
    /// color, partial)` from the scanned HE Operation's BSS Color
    /// Information. The three calls run against this: `BLOB_LIBPP_HE_ASSOCIATION_RUN_20261228`.
    pub fn connect_he_bss(
        &mut self,
        color: MacHeBssColor,
        enabled: BssColorEnable,
        partial: PartialBssColorEnable,
    ) {
        self.initialize_interface_zero_he_bssid();
        self.clear_he_color_bitmap();
        self.set_he_bss_color(enabled, color, partial);
    }

    /// Install the interface-zero HE20 association after its Association
    /// Response, in the vendor's order: the capabilities' packet padding
    /// (`ieee80211_parse_hecap`), the operation's BSS color, default PE,
    /// co-hosted BSS, HE RTS threshold and ER-SU (`ieee80211_parse_heopr`
    /// +0x70..0x2ae), then the node's setup
    /// (`libnet80211.a[wl_cnx.o]::ic_set_sta` +0x13c..0x170: MMSS and AID,
    /// packet padding, BSR initialization). HE BSSID matching is
    /// [`Self::connect_he_bss`]'s, before authentication.
    ///
    /// The color is the response's, always: `ieee80211_parse_heopr`
    /// +0x70..0x96 writes it (`hal_he_set_bss_color(0, !b7, b5:0, b6)`)
    /// only for a connected station whose color byte is not zero but for
    /// bit 6, so the vendor keeps the scan's color written at the connect
    /// when the response names another; this station's association takes
    /// the response's (its peer state's) before any of its data. The vendor's
    /// condition is read and was not run: his function lies above the library that
    /// the comparison runs.
    ///
    /// The HE RTS threshold is always disabled: software reckons how long each
    /// PPDU lasts, and asks for the RTS where the access point's threshold does.
    /// The vendor's table of thresholds (`ic_set_he_rts_threshold_bytes_tab`)
    /// is not ported.
    ///
    /// The first identifier of the broadcast units is the network's index in its set, zero outside one, as
    /// `ic_set_sta` passes the node's place in the set.
    ///
    /// SOURCE(esp32s31): `BLOB_LIBPP_HE_ASSOCIATION_RUN_20261228`, the nine calls run against this.
    ///
    /// With it alone the MAC answers a Trigger for the station by itself, no
    /// queue prepared (`HW_WIFIMAC_TRIGGER_ANSWERS_20261224`); a MU-BAR only for
    /// an identifier that [`Self::set_he_trigger_based_tid`] counts.
    pub fn install_he_association(&mut self, association: MacHeAssociation) {
        let MacHeAssociation {
            peer,
            network,
            association_id,
            minimum_mpdu_start_spacing,
        } = association;
        self.set_he_packet_padding(peer.packet_padding);
        self.set_he_bss_color(
            peer.bss_color_enabled,
            peer.bss_color,
            peer.partial_bss_color,
        );
        // SOURCE(esp32s31): complete pinned `libpp.a[hal_mac_ctl.o]::hal_he_set_default_pe` (size `0x14`):
        // one RMW of bits 2:0 of `0x2010_4c80`.
        self.words.modify_he_default_control(|w| {
            w.set_default_pe_duration(peer.default_packet_extension.field());
        });
        if let MacHeNetwork::Outside(indicator) = network {
            self.set_co_hosted_bss(indicator);
        }
        // SOURCE(esp32s31): complete pinned `libpp.a[hal_mac_ctl.o]::hal_he_disable_rts_threshold`
        // (size `0x32`): bit 17 of each ordinary queue's HE RTS word, queue
        // 0 first; `ieee80211_parse_heopr` calls it (+0x2ae) for a threshold
        // of 0 or 1023, which it decides at +0x24e to +0x256, and `ic_set_sta`
        // +0x2ca for a node without HE.
        self.disable_he_rts_threshold();
        self.set_extended_range_single_user(peer.extended_range_single_user);

        self.set_spacing_and_identifier(minimum_mpdu_start_spacing, association_id, network);
        self.set_he_packet_padding(peer.packet_padding);
        self.init_buffer_status_report();
    }

    /// The access point's spacing and the station's identifier, which is also
    /// the one whose resource units the station takes, then the units of every station of its network,
    /// whose identifier is the network's index in its set, and those of every station of the set, 2047;
    /// outside a set both are zero (IEEE Std 802.11-2024, 26.5.1.2).
    ///
    /// SOURCE(esp32s31): complete pinned
    /// `libpp.a[hal_mac_ctl.o]::hal_he_set_mmss_and_aid`, size `0x82`,
    /// interface zero: two fresh-read RMWs of `0x2010_4004`, one of
    /// `0x2010_4038`, a read of `0x2010_4020` and the tail call
    /// `hal_he_set_bcast_ru(index, second, 0)`, where `index` is the node's
    /// place in a set of several BSSIDs, zero outside one, and `second` is
    /// every bit while the MAC has several and zero while it has one. Ours has both by the value of
    /// `network` and does not read the word.
    fn set_spacing_and_identifier(
        &mut self,
        spacing: MacMinimumMpduStartSpacing,
        identifier: MacAssociationId,
        network: MacHeNetwork,
    ) {
        let words = &mut self.words;
        words.modify_bssid_high(Index::constant::<0>(), |w| {
            w.set_minimum_mpdu_start_spacing(spacing.0);
        });
        words.modify_bssid_high(Index::constant::<0>(), |w| {
            w.set_association_id(identifier.0);
        });
        words.modify_broadcast_ru_low(|w| {
            w.set_association_id(identifier.0);
        });
        let (first, second) = match network {
            MacHeNetwork::Outside(_) => (U32::ZERO, U32::ZERO),
            MacHeNetwork::Within(MacBssidSet { index, .. }) => (
                U32::field::<0>(index.into()),
                U32::constant::<{ broadcast_ru_high::LOW_VALUE_MAX }>(),
            ),
        };
        self.set_broadcast_resource_units(first, second);
    }

    /// Remove the interface-zero HE association, or the BSS joined for one: each word that
    /// [`Self::connect_he_bss`] and [`Self::install_he_association`] change is as the MAC's start leaves
    /// it, but for the BSSID.
    ///
    /// SOURCE(esp32s31): complete pinned `libnet80211.a[wl_cnx.o]::cnx_connect_to_bss`
    /// non-HE path +0x1b4..0x1c4: `hal_he_bssid_deinit(0)` (size `0x1e`, one
    /// RMW clearing bit 31 of `0x2010_4020`), `hal_mac_color_clr_bitmap`,
    /// then `hal_he_set_bss_color(0, 0, 0, 0)`.
    ///
    /// The vendor stops there, with both color enables clear, and leaves the identifier, the
    /// broadcast units, the padding and the BSR as the association had them: his MAC goes on
    /// answering Triggers for that identifier (`HW_WIFIMAC_TRIGGER_ANSWERS_20261224`). Ours writes
    /// the start's values, with which it answers none and the next association is answered as the
    /// first (`HW_WIFIMAC_TRIGGER_ANSWERS_BROADCAST_20261224`).
    ///
    /// Three words that an association writes are the start's already and are not written here: the
    /// power save within a PPDU (`0x2010_40a0`), the four queues' HE RTS words and the BSR's
    /// `BSR_UPDATE_ENABLE` (`HW_WIFIMAC_HE_WORDS_OF_THE_START_20261227`).
    pub fn clear_he_association(&mut self) {
        self.words.modify_multi_bssid_control(|w| {
            w.clear_he_bssid_enable();
        });
        self.clear_he_color_bitmap();
        // The start's: both enabled over the color zero.
        self.set_he_bss_color(
            BssColorEnable::Enabled,
            MacHeBssColor::from_bits(U32::ZERO),
            PartialBssColorEnable::Enabled,
        );

        // The identifier, by which the MAC answers.
        self.words.modify_bssid_high(Index::constant::<0>(), |w| {
            w.set_minimum_mpdu_start_spacing(U32::ZERO);
            w.set_association_id(U32::ZERO);
        });
        self.words.modify_broadcast_ru_low(|w| {
            w.set_association_id(U32::ZERO);
        });
        self.set_unassociated_resource_units();

        self.set_he_packet_padding(MacHePacketPaddings::all(MacHePacketPadding::None));
        self.words.modify_he_default_control(|w| {
            w.set_default_pe_duration(MacHeDefaultPacketExtension::None.field());
        });
        // The set of BSSIDs, and the mask that it shares with the co-hosted one.
        self.words.modify_multi_bssid_control(|w| {
            w.clear_multi_bssid_enable();
        });
        self.words.modify_multi_bssid_control(|w| {
            w.set_bssid_byte_5(0);
        });
        self.words.modify_multi_bssid_high(|w| {
            w.set_bssid_index(0);
        });
        self.set_co_hosted_bss(None);
        self.set_extended_range_single_user(AutoAckAllowErsu::Allowed);
        // The reports of a sounding, whose rate followed the link. The answers' rates that go with it
        // are written right above.
        self.set_report_rate(MacBeamformingReportRate::LowestIndex);
        self.words.modify_ersu_and_vht_control(|w| {
            w.clear_bsr_enable();
            w.clear_ignore_valid_edca();
            w.clear_ignore_valid_tb();
            w.clear_qos_data_update_bsr();
            w.set_bsr_aci_high_comparison_method(U32::ZERO);
        });
        self.clear_he_trigger_based_tids();
    }
}

#[cfg(test)]
mod tests;
