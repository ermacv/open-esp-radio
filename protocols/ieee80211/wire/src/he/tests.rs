use super::*;
use oer_portable_values_bounded::bits::U8;

/// The code of 16 us, both of a Nominal Packet Padding and of a Trigger frame's MAC padding.
const PADDING_16_US: U8<2> = U8::constant::<2>();

#[test]
fn parses_single_stream_mcs9_capability_without_optional_tails() {
    let mut element = [0_u8; 24];
    element[..3].copy_from_slice(&[255, 22, 35]);
    element[20..22].copy_from_slice(&0xfffd_u16.to_le_bytes());
    element[22..24].copy_from_slice(&0xfffd_u16.to_le_bytes());
    let capability = parse_he_capabilities(&element).unwrap();
    assert_eq!(capability.receive_nss1(), HeMcsNssSupport::Mcs0To9);
    assert_eq!(capability.transmit_nss1(), HeMcsNssSupport::Mcs0To9);
    assert!(capability.has_one_stream());
    assert!(!capability.supports_one_ltf_800ns_gi());
    assert_eq!(capability.dcm_receive(), HeDcmConstellation::NotSupported);
}

#[test]
fn decodes_complete_non_mimo_sig_b_user_and_terminal_sentinel() {
    let word: u32 = 0x10_0000 | 0x08_0000 | (9 << 15) | (1 << 14) | (5 << 11) | 0x234;
    let HeMuSigBNonMimoUser::Scheduled(user) =
        HeMuSigBNonMimoUser::decode(SigBNonMimoUserFields::from_bytes(word.to_le_bytes()))
    else {
        panic!("a scheduled user");
    };
    assert_eq!(user.station_id(), 0x234);
    assert_eq!(user.nsts(), 5);
    assert!(user.beamformed());
    assert_eq!(user.mcs(), 9);
    assert!(user.dcm());
    assert_eq!(user.coding(), SigBCoding::Ldpc);
    let bcc = SigBNonMimoUserFields::from_bytes((word & !0x10_0000).to_le_bytes());
    assert_eq!(bcc.coding(), SigBCoding::Bcc);
    assert_eq!(
        HeMuSigBNonMimoUser::decode(SigBNonMimoUserFields::from_bytes(
            0x001f_f7fe_u32.to_le_bytes()
        )),
        HeMuSigBNonMimoUser::NonMuMimo
    );
}

#[test]
fn decodes_complete_mimo_sig_b_user_without_exposing_reserved_bit() {
    let word: u32 = 0x10_0000 | 0x08_0000 | (7 << 15) | (12 << 11) | 0x345;
    assert_eq!(
        HeMuSigBMimoUser::decode(SigBMimoUserFields::from_bytes(word.to_le_bytes())),
        HeMuSigBMimoUser {
            station_id: 0x345,
            spatial_configuration: 12,
            mcs: 7,
            coding: SigBCoding::Ldpc,
        }
    );
}

#[test]
fn decodes_exact_rom_backed_he_sig_b_ru_allocations() {
    for (encoding, expected_users) in [9, 8, 8, 7, 8, 7, 7, 6, 8, 7, 7, 6, 7, 6, 6, 5]
        .into_iter()
        .enumerate()
    {
        assert_eq!(
            He20MuSigBRuAllocation::try_new(encoding as u8)
                .unwrap()
                .user_count(),
            expected_users
        );
    }

    let all_ru26 = He20MuSigBRuAllocation::try_new(0).unwrap();
    assert_eq!(all_ru26.user_count(), 9);
    for position in 0..all_ru26.user_count() {
        assert_eq!(
            all_ru26.user(position),
            Some(He20MuSigBRuUser {
                zero_based_position: position,
                resource_unit: HeResourceUnit::Ru26,
                multiplexed: 0,
            })
        );
    }

    let mixed = He20MuSigBRuAllocation::try_new(15).unwrap();
    let expected = [
        HeResourceUnit::Ru52,
        HeResourceUnit::Ru52,
        HeResourceUnit::Ru26,
        HeResourceUnit::Ru52,
        HeResourceUnit::Ru52,
    ];
    for (position, resource_unit) in expected.into_iter().enumerate() {
        assert_eq!(
            mixed.user(position as u8).unwrap().resource_unit,
            resource_unit
        );
    }
    assert_eq!(mixed.user(mixed.user_count()), None);
}

#[test]
fn decodes_every_computed_he20_sig_b_ru_class_boundary() {
    let cases = [
        (23, 0, 10, HeResourceUnit::Ru52, 7),
        (23, 2, 10, HeResourceUnit::Ru106, 7),
        (24, 0, 3, HeResourceUnit::Ru106, 0),
        (24, 1, 3, HeResourceUnit::Ru52, 0),
        (47, 5, 13, HeResourceUnit::Ru106, 7),
        (48, 2, 5, HeResourceUnit::Ru52, 0),
        (48, 4, 5, HeResourceUnit::Ru106, 0),
        (56, 0, 5, HeResourceUnit::Ru52, 0),
        (79, 0, 13, HeResourceUnit::Ru106, 7),
        (80, 4, 5, HeResourceUnit::Ru106, 0),
        (88, 2, 5, HeResourceUnit::Ru106, 0),
        (96, 1, 4, HeResourceUnit::Ru52, 0),
        (96, 3, 4, HeResourceUnit::Ru106, 0),
        (104, 0, 4, HeResourceUnit::Ru106, 0),
        (104, 1, 4, HeResourceUnit::Ru26, 0),
        (104, 2, 4, HeResourceUnit::Ru52, 0),
        (112, 3, 4, HeResourceUnit::Ru52, 0),
        (128, 0, 2, HeResourceUnit::Ru106, 0),
        (129, 0, 3, HeResourceUnit::Ru106, 0),
        (129, 1, 3, HeResourceUnit::Ru106, 1),
        (191, 7, 8, HeResourceUnit::Ru106, 1),
        (199, 7, 8, HeResourceUnit::Ru242, 7),
    ];
    for (encoding, position, user_count, resource_unit, multiplexed) in cases {
        let allocation = He20MuSigBRuAllocation::try_new(encoding).unwrap();
        assert_eq!(allocation.encoding(), encoding);
        assert_eq!(allocation.user_count(), user_count);
        assert_eq!(
            allocation.user(position),
            Some(He20MuSigBRuUser {
                zero_based_position: position,
                resource_unit,
                multiplexed,
            })
        );
    }
}

#[test]
fn rejects_reserved_and_non_he20_sig_b_ru_types() {
    for encoding in [113, 127, 217, 255] {
        assert_eq!(
            He20MuSigBRuAllocation::try_new(encoding),
            Err(He20MuSigBRuAllocationError::ReservedEncoding)
        );
    }
    for encoding in [200, 207, 208, 216] {
        assert_eq!(
            He20MuSigBRuAllocation::try_new(encoding),
            Err(He20MuSigBRuAllocationError::UnsupportedRuType)
        );
    }
}

#[test]
fn parses_optional_one_ltf_800ns_gi_capability() {
    let mut element = [0_u8; 24];
    element[..3].copy_from_slice(&[255, 22, 35]);
    element[10] = 0x40;
    let capability = parse_he_capabilities(&element).unwrap();
    assert!(capability.supports_one_ltf_800ns_gi());
    assert!(!capability.supports_ldpc_coding_in_payload());
}

#[test]
fn parses_payload_ldpc_independently_from_gi_and_dcm() {
    let mut element = [0_u8; 24];
    element[..3].copy_from_slice(&[255, 22, 35]);
    element[10] = 0x20;
    let capability = parse_he_capabilities(&element).unwrap();
    assert!(!capability.supports_one_ltf_800ns_gi());
    assert!(capability.supports_ldpc_coding_in_payload());
    assert_eq!(capability.dcm_receive(), HeDcmConstellation::NotSupported);
}

#[test]
fn parses_independent_dcm_transmit_and_receive_constellations() {
    let mut element = [0_u8; 24];
    element[..3].copy_from_slice(&[255, 22, 35]);
    // Peer TX: QPSK (bits 1:0 = 2); peer RX: 16-QAM
    // (bits 4:3 = 3). NSS stays one when bits 2 and 5 are clear.
    element[12] = 0x1a;
    let capability = parse_he_capabilities(&element).unwrap();
    assert_eq!(capability.dcm_transmit(), HeDcmConstellation::Qpsk);
    assert_eq!(capability.dcm_receive(), HeDcmConstellation::Qam16);
    assert!(capability.dcm_receive().supports_bpsk());
    assert!(capability.dcm_receive().supports_qpsk());
    assert!(capability.dcm_receive().supports_16qam());
}

#[test]
fn parses_stbc_and_independent_cqi_feedback_capabilities() {
    let mut element = [0_u8; 24];
    element[..3].copy_from_slice(&[255, 22, 35]);
    element[11] = 0x0c;
    element[15] = 0x1c;
    element[18] = 0x02;
    let capability = parse_he_capabilities(&element).unwrap();
    assert!(capability.phy.stbc_transmit_under_80_mhz());
    assert!(capability.phy.stbc_receive_under_80_mhz());
    assert!(capability.phy.triggered_su_beamforming_feedback());
    assert!(
        capability
            .phy
            .triggered_mu_beamforming_partial_bandwidth_feedback()
    );
    assert!(capability.phy.triggered_cqi_feedback());
    assert!(capability.phy.non_triggered_cqi_feedback());
}

#[test]
fn decodes_the_vendor_s31_sta_stbc_and_cqi_advertisement() {
    let capability = [
        0xff, 0x16, 0x23, 0x03, 0x18, 0x9c, 0xca, 0x10, 0x80, 0x00, 0x10, 0x8a, 0x1b, 0x0d, 0xc0,
        0x1f, 0x00, 0x02, 0x82, 0x01, 0xfd, 0xff, 0xfd, 0xff,
    ];
    let capability = parse_he_capabilities(&capability).unwrap();
    assert!(!capability.phy.stbc_transmit_under_80_mhz());
    assert!(capability.phy.stbc_receive_under_80_mhz());
    assert_eq!(capability.dcm_transmit(), HeDcmConstellation::Qam16);
    assert_eq!(capability.dcm_receive(), HeDcmConstellation::Qam16);
    assert!(capability.phy.triggered_su_beamforming_feedback());
    assert!(
        capability
            .phy
            .triggered_mu_beamforming_partial_bandwidth_feedback()
    );
    assert!(capability.phy.triggered_cqi_feedback());
    assert!(capability.phy.non_triggered_cqi_feedback());
}

#[test]
fn parses_disabled_partial_bss_color() {
    let element = [255, 7, 36, 0, 0, 0, 0xc5, 0xfd, 0xff];
    let operation = parse_he_operation(&element).unwrap();
    assert_eq!(operation.bss_color().get(), 5);
    assert!(!operation.bss_color_enabled());
    assert!(operation.partial_bss_color());
    assert_eq!(operation.fields.basic_mcs_nss(), 0xfffd);
}

#[test]
fn recovers_vendor_ap_he20_peer_state() {
    let capability = [
        0xff, 0x1a, 0x23, 0x05, 0x00, 0x18, 0x12, 0x00, 0x10, 0x22, 0x20, 0x02, 0xc0, 0x0f, 0x41,
        0x95, 0x08, 0x00, 0xcc, 0x00, 0xfa, 0xff, 0xfa, 0xff, 0x19, 0x1c, 0xc7, 0x71,
    ];
    let operation = [0xff, 0x07, 0x24, 0x04, 0x00, 0x01, 0x1b, 0xfc, 0xff];
    let state = parse_he_peer_state(&capability, &operation).unwrap();
    assert_eq!(
        state.packet_padding,
        HePacketPaddings::all(HePacketPadding::Us16)
    );
    assert_eq!(
        state.default_packet_extension_duration(),
        DefaultPeDuration::Us16
    );
    assert_eq!(state.bss_color().get(), 27);
    assert!(state.bss_color_enabled());
    assert!(!state.partial_bss_color());
    assert_eq!(state.operation.basic_mcs_nss(), 0xfffc);
    assert_eq!(state.rts_threshold(), TxopRtsSaid::Unchanged);
    assert!(state.extended_range_single_user_disabled());
    assert!(!state.extended_range_single_user_permitted());
    assert!(
        !parse_he_capabilities(&capability)
            .unwrap()
            .supports_one_ltf_800ns_gi()
    );
    assert_eq!(
        parse_he_capabilities(&capability).unwrap().dcm_receive(),
        HeDcmConstellation::NotSupported
    );
}

/// The HE Capabilities and HE Operation elements of the vendor AP the peer
/// state test recovers, plus a capability that carries no PPE thresholds.
pub(crate) const SEED_CAPABILITY: [u8; 28] = [
    0xff, 0x1a, 0x23, 0x05, 0x00, 0x18, 0x12, 0x00, 0x10, 0x22, 0x20, 0x02, 0xc0, 0x0f, 0x41, 0x95,
    0x08, 0x00, 0xcc, 0x00, 0xfa, 0xff, 0xfa, 0xff, 0x19, 0x1c, 0xc7, 0x71,
];
const SEED_OPERATION: [u8; 9] = [0xff, 0x07, 0x24, 0x04, 0x00, 0x01, 0x1b, 0xfc, 0xff];

fn minimal_capability() -> [u8; 24] {
    let mut element = [0_u8; 24];
    element[..3].copy_from_slice(&[255, 22, 35]);
    element[20..24].copy_from_slice(&[0xfd, 0xff, 0xfd, 0xff]);
    element
}

#[test]
fn a_capability_announcing_ppe_thresholds_without_them_is_too_short() {
    let mut capability = minimal_capability();
    capability[15] |= 0x80;
    assert_eq!(
        parse_he_peer_state(&capability, &SEED_OPERATION),
        Err(HeElementError::TooShort)
    );
    let mut one_byte = [0_u8; 25];
    one_byte[..24].copy_from_slice(&capability);
    one_byte[1] = 23;
    assert_eq!(
        parse_he_peer_state(&one_byte, &SEED_OPERATION),
        Err(HeElementError::TooShort)
    );
    assert!(parse_he_peer_state(&SEED_CAPABILITY, &SEED_OPERATION).is_ok());
}

#[test]
fn element_checks_keep_their_order() {
    assert_eq!(parse_he_operation(&[]), Err(HeElementError::WrongElement));
    assert_eq!(parse_he_operation(&[255]), Err(HeElementError::TooShort));
    assert_eq!(
        parse_he_operation(&[255, 7, 36]),
        Err(HeElementError::LengthMismatch)
    );
    assert_eq!(
        parse_he_operation(&[255, 1, 36]),
        Err(HeElementError::TooShort)
    );
    let mut wrong = SEED_OPERATION;
    wrong[2] = 35;
    assert_eq!(
        parse_he_operation(&wrong),
        Err(HeElementError::WrongExtension)
    );
}

fn parse_every_element(bytes: &[u8]) {
    if let Ok(capability) = parse_he_capabilities(bytes) {
        let _ = (
            capability.has_one_stream(),
            capability.supports_one_ltf_800ns_gi(),
            capability.dcm_receive(),
        );
    }
    if let Ok(operation) = parse_he_operation(bytes) {
        let _ = operation.bss_color();
    }
    // The input as either element of the pair, with the other one valid,
    // and split at its middle into a capability and an operation.
    let _ = parse_he_peer_state(bytes, &SEED_OPERATION);
    let _ = parse_he_peer_state(&SEED_CAPABILITY, bytes);
    let (capability, operation) = bytes.split_at(bytes.len() / 2);
    if let Ok(state) = parse_he_peer_state(capability, operation) {
        let _ = state.extended_range_single_user_permitted();
    }
}

fn run_element_parsers(count: usize) {
    assert!(parse_he_capabilities(&SEED_CAPABILITY).is_ok());
    let minimal = minimal_capability();
    assert!(parse_he_capabilities(&minimal).is_ok());
    assert!(parse_he_operation(&SEED_OPERATION).is_ok());
    // The pair back to back, which the middle split of a mutated input meets.
    let pair = [SEED_CAPABILITY.as_slice(), SEED_OPERATION.as_slice()].concat();
    let seeds = [
        SEED_CAPABILITY.as_slice(),
        SEED_OPERATION.as_slice(),
        minimal.as_slice(),
        pair.as_slice(),
    ];
    crate::fuzz::inputs(&seeds, count, 64, parse_every_element);
}

#[test]
fn he_element_parsers_never_panic_on_received_bytes() {
    run_element_parsers(crate::fuzz::QUICK);
}

#[test]
#[ignore = "the full run"]
fn he_element_parsers_never_panic_on_received_bytes_full() {
    run_element_parsers(crate::fuzz::FULL);
}

#[test]
fn a_sig_b_user_field_is_read_lsb_first_and_refused_past_the_stream() {
    // User field bits 0..21 set to 0x15_5555 starting at bit 18.
    let mut stream = [0_u8; 6];
    let field = 0x15_5555_u32;
    for bit in 0..21_u16 {
        if field & (1 << bit) != 0 {
            let at = 18 + bit;
            stream[usize::from(at / 8)] |= 1 << (at % 8);
        }
    }
    assert_eq!(
        read_sig_b_user_field(&stream, HE20_MU_SIG_B_COMMON_BITS),
        Some(field)
    );
    assert_eq!(
        read_sig_b_user_field(&stream[..4], HE20_MU_SIG_B_COMMON_BITS),
        None
    );
}

/// One-stream MCS 0..9 both ways with the given MAC and PHY fields.
fn mcs9_local(mac: HeMacCapabilities, phy: HePhyCapabilities) -> HeLocalCapabilities {
    HeLocalCapabilities {
        mac,
        phy,
        receive: HeMcsNssSupport::Mcs0To9,
        transmit: HeMcsNssSupport::Mcs0To9,
    }
}

#[test]
fn an_advertised_capability_reads_back_through_the_parser() {
    let phy = HePhyCapabilities::from_bytes([0; 11])
        .with_ldpc_coding_in_payload(true)
        .with_stbc_receive_under_80_mhz(true)
        .with_nominal_padding(PADDING_16_US);
    let element = he_capability_ie(
        HeLocalCapabilities {
            mac: HeMacCapabilities::from_bytes([0; 6]),
            phy,
            receive: HeMcsNssSupport::Mcs0To9,
            transmit: HeMcsNssSupport::Mcs0To7,
        },
        HeChannelWidthSet::MHZ20,
    );

    let capability = parse_he_capabilities(&element).unwrap();
    assert_eq!(capability.receive_nss1(), HeMcsNssSupport::Mcs0To9);
    assert_eq!(capability.transmit_nss1(), HeMcsNssSupport::Mcs0To7);
    assert!(capability.has_one_stream());
    assert!(capability.supports_ldpc_coding_in_payload());
    assert!(capability.phy.stbc_receive_under_80_mhz());
    assert!(!capability.phy.stbc_transmit_under_80_mhz());
    assert!(!capability.supports_one_ltf_800ns_gi());
    assert_eq!(capability.dcm_receive(), HeDcmConstellation::NotSupported);
    assert!(!capability.phy.triggered_cqi_feedback());
    assert!(!capability.phy.non_triggered_cqi_feedback());
}

#[test]
fn every_stream_after_the_first_is_not_supported() {
    for (support, map) in [
        (HeMcsNssSupport::Mcs0To7, 0xfffc_u16),
        (HeMcsNssSupport::Mcs0To9, 0xfffd),
        (HeMcsNssSupport::Mcs0To11, 0xfffe),
        (HeMcsNssSupport::NotSupported, 0xffff),
    ] {
        let element = he_capability_ie(
            HeLocalCapabilities {
                mac: HeMacCapabilities::from_bytes([0; 6]),
                phy: HePhyCapabilities::from_bytes([0; 11]),
                receive: support,
                transmit: support,
            },
            HeChannelWidthSet::MHZ20,
        );
        let capability = parse_he_capabilities(&element).unwrap();
        assert_eq!(
            capability.receive_mcs_map,
            HeMcsMap::from_bytes(map.to_le_bytes()),
            "{support:?}"
        );
        assert_eq!(
            capability.transmit_mcs_map,
            HeMcsMap::from_bytes(map.to_le_bytes()),
            "{support:?}"
        );
        assert_eq!(capability.receive_nss1(), support);
    }
}

#[test]
fn the_element_has_no_ppe_thresholds_and_a_20_mhz_only_width_set() {
    // A caller's PPE Thresholds Present or channel width would describe
    // fields this 24-octet element does not carry.
    let phy = HePhyCapabilities::from_bytes([0xff; 11])
        .with_ppe_present(true)
        .with_channel_width_set(oer_portable_values_bounded::bits::U8::constant::<0x7f>());
    let element = he_capability_ie(
        mcs9_local(HeMacCapabilities::from_bytes([0; 6]), phy),
        HeChannelWidthSet::MHZ20,
    );

    assert_eq!(element.len(), HE_CAPABILITIES_IE_MIN_LEN);
    let advertised = HePhyCapabilities::from_bytes(element[9..20].try_into().unwrap());
    assert!(!advertised.ppe_present());
    assert_eq!(advertised.channel_width_set().get(), 0);
    // Everything else the caller set stays.
    assert!(advertised.su_beamformee());
    assert_eq!(advertised.nominal_padding().get(), 3);
    // Without PPE Thresholds the peer state needs no bytes after the prefix
    // and takes the nominal padding, whose code 3 is reserved and gets the longest.
    assert_eq!(
        parse_he_peer_state(&element, &SEED_OPERATION).map(|state| state.packet_padding),
        Ok(HePacketPaddings::all(HePacketPadding::Us16))
    );
}

#[test]
fn the_mac_capabilities_land_in_their_octets() {
    let mac = HeMacCapabilities::from_bytes([0; 6])
        .with_htc_he(true)
        .with_trigger_frame_mac_padding(PADDING_16_US)
        .with_ht_and_vht_trigger_frame_rx(true);
    let element = he_capability_ie(
        mcs9_local(mac, HePhyCapabilities::from_bytes([0; 11])),
        HeChannelWidthSet::MHZ20,
    );
    let advertised = HeMacCapabilities::from_bytes(element[3..9].try_into().unwrap());
    assert_eq!(advertised, mac);
    assert!(advertised.htc_he());
    assert!(!advertised.twt_requester());
    assert_eq!(advertised.trigger_frame_mac_padding().get(), 2);
    assert!(advertised.ht_and_vht_trigger_frame_rx());
    assert!(!advertised.bsr());
}

#[test]
fn the_named_fields_reproduce_the_vendor_s31_station_element() {
    // The vendor S31 station's element of
    // `decodes_the_vendor_s31_sta_stbc_and_cqi_advertisement`, rebuilt from
    // the named fields: the positions agree with a device an access point
    // associated.
    let mac = HeMacCapabilities::from_bytes([0; 6])
        .with_htc_he(true)
        .with_twt_requester(true)
        .with_trigger_frame_mac_padding(PADDING_16_US)
        .with_multi_tid_aggregation_rx(oer_portable_values_bounded::bits::U8::constant::<1>())
        .with_trs(true)
        .with_bsr(true)
        .with_broadcast_twt(true)
        .with_ack_enabled_aggregation(true)
        .with_om_control(true)
        .with_maximum_ampdu_length_exponent_extension(
            oer_portable_values_bounded::bits::U8::constant::<1>(),
        )
        .with_flexible_twt_schedule(true)
        .with_rx_control_frame_to_multi_bss(true)
        .with_ndp_feedback_report(true)
        .with_ht_and_vht_trigger_frame_rx(true);
    let phy = HePhyCapabilities::from_bytes([0; 11])
        .with_device_class_a(true)
        .with_ndp_4x_ltf_3200ns_gi(true)
        .with_stbc_receive_under_80_mhz(true)
        .with_ul_mu_partial_bandwidth_mu_mimo(true)
        .with_dcm_transmit(3)
        .unwrap()
        .with_dcm_receive(3)
        .unwrap()
        .with_su_beamformee(true)
        .with_beamformee_sts_under_80_mhz(oer_portable_values_bounded::bits::U8::constant::<3>())
        .with_ng16_su_feedback(true)
        .with_ng16_mu_feedback(true)
        .with_codebook_size_42_su(true)
        .with_codebook_size_75_mu(true)
        .with_triggered_su_beamforming_feedback(true)
        .with_triggered_mu_beamforming_partial_bandwidth_feedback(true)
        .with_triggered_cqi_feedback(true)
        .with_he_ppdu_20_mhz_in_40_mhz_2g(true)
        .with_non_triggered_cqi_feedback(true)
        .with_nominal_padding(PADDING_16_US)
        .with_mu_ppdu_more_than_one_ru_maximum_ltf(true);
    assert_eq!(
        he_capability_ie(mcs9_local(mac, phy), HeChannelWidthSet::MHZ20),
        [
            0xff, 0x16, 0x23, 0x03, 0x18, 0x9c, 0xca, 0x10, 0x80, 0x00, 0x10, 0x8a, 0x1b, 0x0d,
            0xc0, 0x1f, 0x00, 0x02, 0x82, 0x01, 0xfd, 0xff, 0xfd, 0xff,
        ]
    );
}

#[test]
fn the_named_fields_reproduce_the_archive_station_element() {
    // The narrowed element the predecessor station associated with (its
    // `profile.rs` at open-esp-radio-rs da26f64c3): the vendor element
    // without TWT Requester, beamformee feedback and CQI.
    let mac = HeMacCapabilities::from_bytes([0; 6])
        .with_htc_he(true)
        .with_trigger_frame_mac_padding(PADDING_16_US)
        .with_multi_tid_aggregation_rx(oer_portable_values_bounded::bits::U8::constant::<1>())
        .with_trs(true)
        .with_bsr(true)
        .with_broadcast_twt(true)
        .with_ack_enabled_aggregation(true)
        .with_om_control(true)
        .with_maximum_ampdu_length_exponent_extension(
            oer_portable_values_bounded::bits::U8::constant::<1>(),
        )
        .with_flexible_twt_schedule(true)
        .with_rx_control_frame_to_multi_bss(true)
        .with_ndp_feedback_report(true)
        .with_ht_and_vht_trigger_frame_rx(true);
    let phy = HePhyCapabilities::from_bytes([0; 11])
        .with_device_class_a(true)
        .with_ndp_4x_ltf_3200ns_gi(true)
        .with_stbc_receive_under_80_mhz(true)
        .with_ul_mu_partial_bandwidth_mu_mimo(true)
        .with_dcm_transmit(3)
        .unwrap()
        .with_dcm_receive(3)
        .unwrap()
        .with_he_ppdu_20_mhz_in_40_mhz_2g(true)
        .with_nominal_padding(PADDING_16_US)
        .with_mu_ppdu_more_than_one_ru_maximum_ltf(true);
    let element = he_capability_ie(mcs9_local(mac, phy), HeChannelWidthSet::MHZ20);
    assert_eq!(
        element,
        [
            0xff, 0x16, 0x23, 0x01, 0x18, 0x9c, 0xca, 0x10, 0x80, 0x00, 0x10, 0x8a, 0x1b, 0x00,
            0x00, 0x00, 0x00, 0x02, 0x80, 0x01, 0xfd, 0xff, 0xfd, 0xff,
        ]
    );
    let capability = parse_he_capabilities(&element).unwrap();
    assert!(!capability.phy.triggered_su_beamforming_feedback());
    assert!(!capability.phy.triggered_cqi_feedback());
    assert!(!capability.phy.non_triggered_cqi_feedback());
    assert!(capability.has_one_stream());
}

#[test]
fn a_co_hosted_bss_names_its_max_co_hosted_bssid_indicator() {
    let capability = [
        0xff, 0x16, 0x23, 0x00, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x80, 0x00, 0xfd, 0xff, 0xfd, 0xff,
    ];
    // Not co-hosted: no indicator.
    let plain = [255, 7, 36, 0x04, 0x00, 0x00, 0x1b, 0xfc, 0xff];
    let state = parse_he_peer_state(&capability, &plain).unwrap();
    assert_eq!(state.max_co_hosted_bssid_indicator, None);
    // Co-Hosted BSS (parameters bit 15): the octet after the fixed fields.
    let co_hosted = [255, 8, 36, 0x04, 0x80, 0x00, 0x1b, 0xfc, 0xff, 3];
    let state = parse_he_peer_state(&capability, &co_hosted).unwrap();
    assert_eq!(
        state.max_co_hosted_bssid_indicator,
        Some(MaxCoHostedBssidIndicator::new(3))
    );
    assert_eq!(
        state
            .max_co_hosted_bssid_indicator
            .map(MaxCoHostedBssidIndicator::get),
        Some(3)
    );
    // With VHT Operation Information (bit 14): after its three octets.
    let with_vht = [255, 11, 36, 0x04, 0xc0, 0x00, 0x1b, 0xfc, 0xff, 0, 42, 0, 5];
    let state = parse_he_peer_state(&capability, &with_vht).unwrap();
    assert_eq!(
        state.max_co_hosted_bssid_indicator,
        Some(MaxCoHostedBssidIndicator::new(5))
    );
    // Announced but absent: the element is too short.
    let missing = [255, 7, 36, 0x04, 0x80, 0x00, 0x1b, 0xfc, 0xff];
    assert_eq!(
        parse_he_peer_state(&capability, &missing),
        Err(HeElementError::TooShort)
    );
}

#[test]
fn an_operation_s_color_is_enabled_by_its_clear_disabled_bit_and_rts_disabled_at_0_and_1023() {
    let fields = HeOperationFields::from_bytes([0; 6])
        .with_bss_color(oer_portable_values_bounded::bits::U8::constant::<5>());
    let operation = HeOperation { fields };
    assert!(operation.bss_color_enabled() && operation.bss_color().get() == 5);
    let operation = HeOperation {
        fields: fields.with_bss_color_disabled(true),
    };
    assert!(!operation.bss_color_enabled() && operation.bss_color().get() == 5);
    let state = |threshold| HePeerState {
        capability_prefix: [0; HE_CAPABILITIES_IE_MIN_LEN],
        packet_padding: HePacketPaddings::default(),
        operation: fields
            .with_rts_threshold(oer_portable_values_bounded::bits::U16::new(threshold).unwrap()),
        max_co_hosted_bssid_indicator: None,
    };
    assert_eq!(state(0).rts_threshold(), TxopRtsSaid::Unchanged);
    assert_eq!(state(0x03ff).rts_threshold(), TxopRtsSaid::Off);
    assert_eq!(
        state(100).rts_threshold(),
        TxopRtsSaid::At(HeTxopDurationRtsThreshold::new(100).unwrap())
    );
    assert!(state(0).extended_range_single_user_permitted());
    let disabled = HePeerState {
        operation: fields.with_er_su_disabled(true),
        ..state(0)
    };
    assert!(disabled.extended_range_single_user_disabled());
}

#[test]
fn the_element_carries_the_width_set_it_is_given() {
    let local = mcs9_local(
        HeMacCapabilities::from_bytes([0; 6]),
        HePhyCapabilities::from_bytes([0; 11]),
    );
    for (widths, field) in [
        (HeChannelWidthSet::MHZ20, 0),
        (HeChannelWidthSet::GHZ2_4_MHZ40, 0b01),
        (HeChannelWidthSet::GHZ5_MHZ40_80, 0b10),
    ] {
        let element = he_capability_ie(local, widths);
        let advertised = HePhyCapabilities::from_bytes(element[9..20].try_into().unwrap());
        assert_eq!(advertised.channel_width_set().get(), field);
    }
}

/// The width set is its named bits in the seven-bit subfield.
#[test]
fn the_channel_width_set_is_its_bits() {
    assert_eq!(HeChannelWidthSet::MHZ20.field().get(), 0);
    assert_eq!(HeChannelWidthSet::GHZ2_4_MHZ40.field().get(), 1);
    assert_eq!(HeChannelWidthSet::GHZ5_MHZ40_80.field().get(), 2);
    let both = HeChannelWidthSet::GHZ2_4_MHZ40.union(HeChannelWidthSet::GHZ5_MHZ40_80);
    assert_eq!(both.field().get(), 3);
    assert_eq!(both.union(HeChannelWidthSet::MHZ20), both);
    assert_eq!(
        HeChannelWidthSet::MHZ20.union(HeChannelWidthSet::MHZ20),
        HeChannelWidthSet::MHZ20
    );
}

#[test]
fn an_enabled_rts_threshold_spans_its_units_at_32_microseconds() {
    enum Air {}
    for units in [1, 64, 1022] {
        let threshold = HeTxopDurationRtsThreshold::new(units).unwrap();
        assert_eq!(threshold.span::<Air>().as_micros(), u64::from(units) * 32);
    }
}

/// The padding a peer asks for: its Nominal Packet Padding without PPE Thresholds, and with them each
/// constellation's by the 242-tone RU's PPET8 and PPET16. The thresholds stand behind the HE-MCS maps,
/// of which a peer of 160 MHz has a pair more, and one of 80+80 MHz another (IEEE Std 802.11-2024,
/// Table 9-377).
#[test]
fn the_padding_follows_the_nominal_one_or_the_thresholds_of_the_242_tone_ru() {
    let operation = [0xff, 0x07, 0x24, 0x04, 0x00, 0x01, 0x1b, 0xfc, 0xff];
    let mut capability = [
        0xff, 0x1a, 0x23, 0x05, 0x00, 0x18, 0x12, 0x00, 0x10, 0x22, 0x20, 0x02, 0xc0, 0x0f, 0x41,
        0x95, 0x08, 0x00, 0xcc, 0x00, 0xfa, 0xff, 0xfa, 0xff, 0x19, 0x1c, 0xc7, 0x71,
    ];
    let padding = |capability: &[u8]| {
        parse_he_peer_state(capability, &operation).map(|state| state.packet_padding)
    };
    let all = |padding| Ok(HePacketPaddings::all(padding));
    // PPE Thresholds present: RU242 selected, PPET8 none and PPET16 zero.
    capability[24] = 0x08;
    capability[25] = 0x1c;
    assert_eq!(padding(&capability), all(HePacketPadding::Us16));
    for (widths, maps) in [(0b0100, 4), (0b1000, 4), (0b1100, 8)] {
        let mut wide = capability.to_vec();
        wide[1] += maps;
        wide[9] |= widths << 1;
        assert_eq!(
            padding(&wide[..wide.len()]),
            Err(HeElementError::LengthMismatch)
        );
        // The maps themselves say what no thresholds could: every stream not supported.
        wide.splice(24..24, std::iter::repeat_n(0xff, usize::from(maps)));
        assert_eq!(padding(&wide), all(HePacketPadding::Us16), "{widths:#b}");
        let short = usize::from(maps) + 25;
        wide.truncate(short);
        wide[1] = u8::try_from(short - 2).unwrap();
        assert_eq!(padding(&wide), Err(HeElementError::TooShort), "{widths:#b}");
    }
    // By Table 26-13 of IEEE Std 802.11-2024, each constellation's index against both thresholds; 7 is
    // none, and thresholds without the 242-tone RU ask for nothing.
    let (none, us8, us16) = (
        HePacketPadding::None,
        HePacketPadding::Us8,
        HePacketPadding::Us16,
    );
    for (ppet8, ppet16, [bpsk, qpsk, qam16, qam64, qam256]) in [
        (0, 7, [us8; 5]),
        (7, 0, [us16; 5]),
        (7, 7, [none; 5]),
        (7, 3, [none, none, none, us16, us16]),
        (4, 7, [none, none, none, none, us8]),
        (1, 3, [none, us8, us8, us16, us16]),
        (0, 1, [us8, us16, us16, us16, us16]),
        (5, 6, [none; 5]),
        // Two that are alike no peer may send (9.4.2.247.5); the table still has an answer.
        (0, 0, [none, us16, us16, us16, us16]),
    ] {
        let expected = HePacketPaddings {
            bpsk,
            qpsk,
            qam16,
            qam64,
            qam256,
        };
        for (named, expected) in [(true, expected), (false, HePacketPaddings::default())] {
            let field = PpeFields::from_bytes([0; 2])
                .with_ru0(named)
                .with_ppet8(ppet8)
                .and_then(|field| field.with_ppet16(ppet16))
                .unwrap();
            capability[24..26].copy_from_slice(&field.to_bytes());
            assert_eq!(
                padding(&capability),
                Ok(expected),
                "{ppet8} {ppet16} {named}"
            );
        }
    }
    // Without PPE Thresholds the nominal code is read.
    capability[15] &= 0x7f;
    for (code, expected) in [
        (0, all(HePacketPadding::None)),
        (1, all(HePacketPadding::Us8)),
        (2, all(HePacketPadding::Us16)),
        (3, all(HePacketPadding::Us16)),
    ] {
        capability[18] = (capability[18] & 0x3f) | (code << 6);
        assert_eq!(padding(&capability), expected, "code {code}");
    }
}

#[test]
fn a_packet_padding_lasts_its_microseconds() {
    enum Air {}
    for (padding, micros) in [
        (HePacketPadding::None, 0),
        (HePacketPadding::Us8, 8),
        (HePacketPadding::Us16, 16),
    ] {
        assert_eq!(padding.span::<Air>().as_micros(), micros);
    }
}

/// Every set of a BSS against each support of a device of one stream: the first stream's codes in their
/// order, and any support asked of a second one or of the eighth is more than it has.
#[test]
fn a_basic_set_lies_in_what_one_stream_has() {
    use HeMcsNssSupport::{Mcs0To7, Mcs0To9, Mcs0To11, NotSupported};
    let none = HeMcsMap::from_bytes([0xff; 2]);
    let code = oer_portable_values_bounded::bits::U8::new;
    for (support, has) in [
        (NotSupported, [false, false, false, true]),
        (Mcs0To7, [true, false, false, true]),
        (Mcs0To9, [true, true, false, true]),
        (Mcs0To11, [true, true, true, true]),
    ] {
        for (asked, has) in (0..).zip(has) {
            let set = none.with_nss1(code(asked).unwrap());
            assert_eq!(set.is_within(support), has, "{support:?} {asked}");
            for more in 0..3 {
                let more = code(more).unwrap();
                assert!(!set.with_nss2(more).is_within(support));
                assert!(!set.with_nss8(more).is_within(support));
            }
        }
    }
}

#[test]
fn the_highest_mcs_is_rounded_down_to_a_range_with_a_code() {
    use crate::phy::HeMcs;
    let up_to = |mcs| HeMcsNssSupport::up_to(Some(HeMcs::new(mcs).unwrap()));
    assert_eq!(HeMcsNssSupport::up_to(None), HeMcsNssSupport::NotSupported);
    assert_eq!(up_to(6), HeMcsNssSupport::NotSupported);
    assert_eq!([7, 8].map(up_to), [HeMcsNssSupport::Mcs0To7; 2]);
    assert_eq!([9, 10].map(up_to), [HeMcsNssSupport::Mcs0To9; 2]);
    assert_eq!(up_to(11), HeMcsNssSupport::Mcs0To11);
}

/// An access point of HE-MCS 0 to 9 that runs its network by no threshold.
pub(crate) const ADVERTISED: HeAdvertisement = HeAdvertisement::new(
    HeLocalCapabilities {
        mac: HeMacCapabilities::from_bytes([0; 6]).with_om_control(true),
        phy: HePhyCapabilities::from_bytes([0; 11]),
        receive: HeMcsNssSupport::Mcs0To9,
        transmit: HeMcsNssSupport::Mcs0To9,
    },
    HeOperationFields::from_bytes([0xf0, 0x3f, 0, 0, 0, 0]),
    HeMcsNssSupport::Mcs0To7,
);

/// The two elements of a network, as a station of ours reads them: what the access point has, its color in use and whole, and
/// the set that it asks of everybody.
#[test]
fn a_network_s_elements_say_what_it_was_made_of() {
    let color = BssColor::new(37).unwrap();
    let network = ADVERTISED.network(color);
    let (capability, operation) = network.elements().split_at(HE_CAPABILITIES_IE_MIN_LEN);
    let said = parse_he_capabilities(capability).unwrap();
    assert_eq!(said.receive_nss1(), HeMcsNssSupport::Mcs0To9);
    assert_eq!(said.transmit_nss1(), HeMcsNssSupport::Mcs0To9);
    let state = parse_he_peer_state(capability, operation).unwrap();
    assert_eq!((state.bss_color(), network.color()), (color, color));
    assert!(state.bss_color_enabled() && !state.partial_bss_color());
    assert_eq!(state.rts_threshold(), TxopRtsSaid::Off);
    let basic = parse_he_operation(operation).unwrap().basic_mcs_nss();
    assert!(basic.is_met_by(HeMcsMap::from_bytes([0xfc, 0xff])));
    assert_eq!(basic.to_bytes(), [0xfc, 0xff]);
}

/// Every draw is a color, and every color is drawn (IEEE Std 802.11-2024, 26.17.3.2).
#[test]
fn a_network_draws_each_of_the_sixty_three_colors() {
    let drawn: std::collections::BTreeSet<u8> = (0..=u8::MAX)
        .map(|octet| BssColor::drawn(octet).get())
        .collect();
    assert!(drawn.into_iter().eq(1..=63));
}
