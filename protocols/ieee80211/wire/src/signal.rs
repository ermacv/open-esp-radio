//! PHY signal fields carried by HT and HE PPDUs, and the rates that they say.

use crate::phy::{
    Dcm, FecCoding, HeGiLtf, HeMcs, HeRate, HtGuardInterval, HtMcs, HtRate, PpduBandwidth,
    SpatialStreams,
};

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 27.3.11 (HE-SIG-A field).
    pub struct HeSuSigA1[4] (little) {
        pub format, with_format: bool = 0..1;
        pub beam_change, with_beam_change: bool = 1..2;
        pub uplink, with_uplink: bool = 2..3;
        pub mcs, with_mcs: u8 = 3..7;
        pub dcm, with_dcm: bool = 7..8;
        pub bss_color, with_bss_color: u8 = 8..14;
        /// Sent as one.
        pub reserved, with_reserved: bool = 14..15;
        pub spatial_reuse, with_spatial_reuse: u8 = 15..19;
        pub bandwidth, with_bandwidth: u8 = 19..21;
        pub guard_interval_and_ltf, with_guard_interval_and_ltf: u8 = 21..23;
        pub nsts_and_midamble_periodicity, with_nsts_and_midamble_periodicity: u8 = 23..26;
    }
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 27.3.11 (HE-SIG-A field).
    pub struct HeSuSigA2[2] (little) {
        pub txop, with_txop: u8 = 0..7;
        pub ldpc, with_ldpc: bool = 7..8;
        pub ldpc_extra_symbol, with_ldpc_extra_symbol: bool = 8..9;
        pub stbc, with_stbc: bool = 9..10;
        pub beamformed, with_beamformed: bool = 10..11;
        pub pre_fec_padding_factor, with_pre_fec_padding_factor: u8 = 11..13;
        pub packet_extension_disambiguity, with_packet_extension_disambiguity: bool = 13..14;
        pub doppler, with_doppler: bool = 15..16;
    }
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 27.3.11 (HE-SIG-A field).
    pub struct HeMuSigA1[4] (little) {
        pub uplink, with_uplink: bool = 0..1;
        pub sig_b_mcs, with_sig_b_mcs: u8 = 1..4;
        pub sig_b_dcm, with_sig_b_dcm: bool = 4..5;
        pub bss_color, with_bss_color: u8 = 5..11;
        pub spatial_reuse, with_spatial_reuse: u8 = 11..15;
        pub bandwidth, with_bandwidth: u8 = 15..18;
        pub sig_b_symbols_or_mu_mimo_users_minus_one, with_sig_b_symbols_or_mu_mimo_users_minus_one: u8 = 18..22;
        pub sig_b_compression, with_sig_b_compression: bool = 22..23;
        pub guard_interval_and_ltf, with_guard_interval_and_ltf: u8 = 23..25;
        pub doppler, with_doppler: bool = 25..26;
    }
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 27.3.11 (HE-SIG-A field).
    pub struct HeMuSigA2[2] (little) {
        pub txop, with_txop: u8 = 0..7;
        pub nltf_and_midamble_periodicity, with_nltf_and_midamble_periodicity: u8 = 8..11;
        pub ldpc_extra_symbol_segment, with_ldpc_extra_symbol_segment: bool = 11..12;
        pub stbc, with_stbc: bool = 12..13;
        pub pre_fec_padding_factor, with_pre_fec_padding_factor: u8 = 13..15;
        pub packet_extension_disambiguity, with_packet_extension_disambiguity: bool = 15..16;
    }
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 27.3.11 (HE-SIG-A field).
    pub struct HeTriggerBasedSigA1[4] (little) {
        pub format, with_format: bool = 0..1;
        pub bss_color, with_bss_color: u8 = 1..7;
        pub bandwidth, with_bandwidth: u8 = 24..26;
        pub spatial_reuse0, with_spatial_reuse0: u8 = 7..11;
        pub spatial_reuse1, with_spatial_reuse1: u8 = 11..15;
        pub spatial_reuse2, with_spatial_reuse2: u8 = 15..19;
        pub spatial_reuse3, with_spatial_reuse3: u8 = 19..23;
    }
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 27.3.11 (HE-SIG-A field).
    pub struct HeTriggerBasedSigA2[2] (little) {
        pub txop, with_txop: u8 = 0..7;
    }
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 19.3.9.4.3 (HT-SIG definition).
    pub struct HtSig[4] (little) {
        pub mcs, with_mcs: u8 = 0..7;
        pub width40, with_width40: bool = 7..8;
        pub aggregation, with_aggregation: bool = 27..28;
        pub short_gi, with_short_gi: bool = 31..32;
    }
}

impl HtSig {
    /// The rate of the PPDU; `None` of an MCS past 31, which is no ordinary rate ([`HtMcs`]).
    pub const fn rate(self) -> Option<HtRate> {
        let bandwidth = if self.width40() {
            PpduBandwidth::Mhz40
        } else {
            PpduBandwidth::Mhz20
        };
        let guard = if self.short_gi() {
            HtGuardInterval::Short
        } else {
            HtGuardInterval::Normal
        };
        match HtMcs::new(self.mcs()) {
            Some(mcs) => HtRate::new(mcs, bandwidth, guard),
            None => None,
        }
    }
}

impl HeSuSigA1 {
    /// The rate of the HE SU PPDU whose HE-SIG-A this begins and `second` ends
    /// (IEEE Std 802.11-2024, Tables 27-19 and 27-20).
    ///
    /// `None` of what an [`HeRate`] does not name: a reserved MCS, a 4x HE-LTF with a guard interval
    /// of 0.8 us, which DCM and STBC say together, and space-time streams that STBC does not make of
    /// one spatial stream.
    pub const fn rate(self, second: HeSuSigA2) -> Option<HeRate> {
        let bandwidth = match self.bandwidth() {
            0 => PpduBandwidth::Mhz20,
            1 => PpduBandwidth::Mhz40,
            2 => PpduBandwidth::Mhz80,
            _ => PpduBandwidth::Mhz160,
        };
        let guard = match self.guard_interval_and_ltf() {
            0 => HeGiLtf::Ltf1xGi800Ns,
            1 => HeGiLtf::Ltf2xGi800Ns,
            2 => HeGiLtf::Ltf2xGi1600Ns,
            _ => HeGiLtf::Ltf4xGi3200Ns,
        };
        // With midambles the third bit is their period.
        let less_one = if second.doppler() {
            self.nsts_and_midamble_periodicity() & 0b11
        } else {
            self.nsts_and_midamble_periodicity()
        };
        let streams = match (second.stbc(), self.dcm(), less_one) {
            (false, _, less_one) => SpatialStreams::new(less_one.saturating_add(1)),
            (true, false, 1) => Some(SpatialStreams::ONE),
            (true, _, _) => None,
        };
        let fec = if second.ldpc() {
            FecCoding::Ldpc
        } else {
            FecCoding::Bcc
        };
        let dcm = if self.dcm() { Dcm::Used } else { Dcm::NotUsed };
        match (HeMcs::new(self.mcs()), streams) {
            (Some(mcs), Some(streams)) => HeRate::new(mcs, streams, bandwidth, guard, fec, dcm),
            _ => None,
        }
    }
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 27.3.11 (HE MU bandwidth code).
    pub struct HeMuBandwidthCode[1] (little) {
        pub code, with_code: u8 = 0..3;
    }
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 27.3.11 (BSS Color code).
    pub struct BssColorCode[1] (little) {
        pub color, with_color: u8 = 0..6;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ht_signal_round_trip_preserves_the_carried_length_and_other_flags() {
        let carried = HtSig::from_bytes([0x87, 0x34, 0x12, 0x88]);
        assert_eq!(carried.mcs(), 7);
        assert!(carried.width40());
        assert!(carried.aggregation());
        assert!(carried.short_gi());
        let changed = carried
            .with_mcs(3)
            .unwrap()
            .with_width40(false)
            .with_short_gi(false);
        let decoded = HtSig::from_bytes(changed.to_bytes());
        assert_eq!(decoded.mcs(), 3);
        assert!(!decoded.width40());
        assert!(!decoded.short_gi());
        assert!(decoded.aggregation());
        assert_eq!(decoded.to_bytes(), [0x03, 0x34, 0x12, 0x08]);
        assert!(carried.with_mcs(128).is_err());
        assert_eq!(carried.to_bytes(), [0x87, 0x34, 0x12, 0x88]);
    }

    #[test]
    fn he_su_and_mu_round_trip_their_distinct_air_field_domains() {
        for color in 0..64 {
            let su = HeSuSigA1::from_bytes([0; 4])
                .with_format(true)
                .with_uplink(true)
                .with_mcs(9)
                .unwrap()
                .with_bss_color(color)
                .unwrap()
                .with_spatial_reuse(10)
                .unwrap()
                .with_bandwidth(2)
                .unwrap()
                .with_guard_interval_and_ltf(3)
                .unwrap();
            let su = HeSuSigA1::from_bytes(su.to_bytes());
            assert!(su.format());
            assert!(su.uplink());
            assert_eq!(
                (
                    su.mcs(),
                    su.bss_color(),
                    su.spatial_reuse(),
                    su.bandwidth(),
                    su.guard_interval_and_ltf()
                ),
                (9, color, 10, 2, 3)
            );
            let mu = HeMuSigA1::from_bytes([0; 4])
                .with_bss_color(color)
                .unwrap()
                .with_bandwidth(7)
                .unwrap()
                .with_sig_b_mcs(5)
                .unwrap()
                .with_sig_b_compression(true)
                .with_guard_interval_and_ltf(2)
                .unwrap();
            let mu = HeMuSigA1::from_bytes(mu.to_bytes());
            assert_eq!(
                (
                    mu.bss_color(),
                    mu.bandwidth(),
                    mu.sig_b_mcs(),
                    mu.guard_interval_and_ltf()
                ),
                (color, 7, 5, 2)
            );
            assert!(mu.sig_b_compression());
        }
        assert!(HeSuSigA1::from_bytes([0; 4]).with_bss_color(64).is_err());
        assert!(HeMuSigA1::from_bytes([0; 4]).with_bandwidth(8).is_err());
    }

    #[test]
    fn trigger_based_spatial_reuse_fields_survive_round_trip_independently() {
        let sig = HeTriggerBasedSigA1::from_bytes([0; 4])
            .with_format(true)
            .with_bss_color(37)
            .unwrap()
            .with_bandwidth(1)
            .unwrap()
            .with_spatial_reuse0(3)
            .unwrap()
            .with_spatial_reuse1(6)
            .unwrap()
            .with_spatial_reuse2(9)
            .unwrap()
            .with_spatial_reuse3(12)
            .unwrap();
        let decoded = HeTriggerBasedSigA1::from_bytes(sig.to_bytes());
        assert!(decoded.format());
        assert_eq!((decoded.bss_color(), decoded.bandwidth()), (37, 1));
        assert_eq!(
            (
                decoded.spatial_reuse0(),
                decoded.spatial_reuse1(),
                decoded.spatial_reuse2(),
                decoded.spatial_reuse3()
            ),
            (3, 6, 9, 12)
        );
        assert!(sig.with_spatial_reuse2(16).is_err());
        let tail = HeTriggerBasedSigA2::from_bytes([0; 2])
            .with_txop(77)
            .unwrap();
        assert_eq!(HeTriggerBasedSigA2::from_bytes(tail.to_bytes()).txop(), 77);
    }

    fn ht(mcs: u8, bandwidth: PpduBandwidth, guard: HtGuardInterval) -> Option<HtRate> {
        HtRate::new(HtMcs::new(mcs).unwrap(), bandwidth, guard)
    }

    /// Words that the ESP32-S31 received, with the rates that its peer sent.
    #[test]
    fn an_ht_signal_says_its_rate() {
        use HtGuardInterval::{Normal, Short};
        use PpduBandwidth::{Mhz20, Mhz40};
        for (word, sent) in [
            (0x0f01_4400, ht(0, Mhz20, Normal)),
            (0x0f07_9b87, ht(7, Mhz40, Normal)),
            (0x8f01_5f87, ht(7, Mhz40, Short)),
        ] {
            assert_eq!(HtSig::from_bytes(u32::to_le_bytes(word)).rate(), sent);
            assert!(sent.is_some());
        }
        let last = HtSig::from_bytes([0; 4]).with_mcs(31).unwrap();
        assert_eq!(last.rate(), ht(31, Mhz20, Normal));
        assert_eq!(last.with_mcs(32).unwrap().rate(), None);
    }

    fn he(mcs: u8, streams: u8, guard: HeGiLtf, fec: FecCoding, dcm: Dcm) -> Option<HeRate> {
        let (mcs, streams) = (HeMcs::new(mcs)?, SpatialStreams::new(streams)?);
        HeRate::new(mcs, streams, PpduBandwidth::Mhz20, guard, fec, dcm)
    }

    /// As above, of HE SU.
    #[test]
    fn an_he_su_signal_says_its_rate() {
        for (first, second, mcs, guard) in [
            (0x0020_4007, 0x597f, 0, HeGiLtf::Ltf2xGi800Ns),
            (0x0020_401f, 0x417f, 3, HeGiLtf::Ltf2xGi800Ns),
            (0x0040_4027, 0x417f, 4, HeGiLtf::Ltf2xGi1600Ns),
            (0x0060_4027, 0x417f, 4, HeGiLtf::Ltf4xGi3200Ns),
            (0x0020_404f, 0x517f, 9, HeGiLtf::Ltf2xGi800Ns),
        ] {
            let sent = he(mcs, 1, guard, FecCoding::Bcc, Dcm::NotUsed);
            let first = HeSuSigA1::from_bytes(u32::to_le_bytes(first));
            assert_eq!(
                first.rate(HeSuSigA2::from_bytes(u16::to_le_bytes(second))),
                sent
            );
            assert!(sent.is_some());
        }
    }

    /// The subfields that change how another is read (IEEE Std 802.11-2024, Tables 27-19 and 27-20).
    #[test]
    fn an_he_su_signal_is_read_by_its_doppler_stbc_and_dcm() {
        let first = |mcs, nsts| {
            let first = HeSuSigA1::from_bytes([0; 4]).with_guard_interval_and_ltf(3);
            let first = first.unwrap().with_mcs(mcs).unwrap();
            first.with_nsts_and_midamble_periodicity(nsts).unwrap()
        };
        let plain = HeSuSigA2::from_bytes([0; 2]);
        let of = |mcs, streams, fec, dcm| he(mcs, streams, HeGiLtf::Ltf4xGi3200Ns, fec, dcm);
        use {Dcm::*, FecCoding::*};
        assert_eq!(first(11, 7).rate(plain), of(11, 8, Bcc, NotUsed));
        assert_eq!(first(12, 0).rate(plain), None, "a reserved MCS");
        let moving = plain.with_doppler(true).with_ldpc(true);
        assert_eq!(first(5, 0b101).rate(moving), of(5, 2, Ldpc, NotUsed));
        let stbc = plain.with_stbc(true);
        assert_eq!(first(5, 1).rate(stbc), of(5, 1, Bcc, NotUsed));
        assert_eq!(first(5, 0).rate(stbc), None);
        let dcm = first(4, 1).with_dcm(true);
        assert_eq!(dcm.rate(plain), of(4, 2, Bcc, Used));
        assert_eq!(dcm.rate(stbc), None, "4x HE-LTF and 0.8 us");
        assert_eq!(first(5, 0).with_dcm(true).rate(plain), None);
    }
}
