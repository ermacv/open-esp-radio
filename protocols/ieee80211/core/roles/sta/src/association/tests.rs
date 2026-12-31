mod associated_peer {
    use oer_protocols_ieee802_wire::Eui48;
    use oer_protocols_ieee80211_core_upper_mac::protection::{BasicRates, TxopRtsThreshold};

    use oer_protocols_ieee80211_wire::{
        channel_switch::OperatingClassSaid,
        ht::{HT_CAPABILITY_IE_LEN, HT_OPERATION_IE_LEN},
        protection::{ErpProtection, HtProtectionMode},
        scan::{JoinRecord, ScanRecord},
        station::AssociationResponse,
        station_beacon::HtOperationSaid,
    };

    use super::super::{HeDemand, StaAssociatedPeer, StaAssociatedPeerError, UnmetHe};
    use oer_protocols_ieee80211_contracts_lower_mac::{
        Band, Ieee80211Capabilities, LowerMacCapabilities, PhyFormat,
    };
    use oer_protocols_ieee80211_contracts_lower_mac::{BssChannel, Channel, ChannelWidth};
    use oer_protocols_ieee80211_core_upper_mac::phy_mode::{NegotiatedPhy, PeerFormat, PhyMode};
    use oer_protocols_ieee80211_testing_model::MODEL_CAPABILITIES;

    /// The formats of a request that admits every one.
    const ANY: oer_portable_values_bounded::Set<PhyFormat> = PhyFormat::NonHt
        .set()
        .union(PhyFormat::Ht.set())
        .union(PhyFormat::He.set());

    /// The model's port with the 5 GHz band too.
    #[derive(Debug, PartialEq)]
    struct TwoBands;

    impl Ieee80211Capabilities for TwoBands {
        const CAPS: LowerMacCapabilities = LowerMacCapabilities {
            bands: Band::Ghz2_4.set().union(Band::Ghz5.set()),
            ..MODEL_CAPABILITIES
        };
    }

    /// `channel`, as the port of two bands sends on it.
    fn on(channel: Channel) -> BssChannel<TwoBands> {
        oer_protocols_ieee80211_testing_model::channels::bss_channel(
            &oer_protocols_radio_regulatory::TEST_DOMAIN,
            channel,
        )
        .unwrap()
    }

    fn channel_6() -> BssChannel<TwoBands> {
        on(Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap())
    }

    const HE20_MCS9_CAPABILITY: [u8; 24] = [
        255, 22, 35, 0x03, 0x18, 0x9c, 0xca, 0x10, 0x80, 0x00, 0x10, 0x8a, 0x1b, 0x0d, 0xc0, 0x1f,
        0x00, 0x02, 0x82, 0x01, 0xfd, 0xff, 0xfd, 0xff,
    ];
    const HE20_OPERATION: [u8; 9] = [255, 7, 36, 0, 0, 0, 5, 0xfd, 0xff];

    fn he_access_point() -> ScanRecord {
        let mut access_point = ScanRecord::new(
            oer_protocols_ieee80211_wire::address::Bssid::new(
                oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 1]))
                    .unwrap(),
            )
            .unwrap(),
            crate::scan::tests::INTERVAL,
        );
        access_point
            .set_supported_rates(&[0x82, 0x84, 0x8b, 0x96])
            .unwrap();
        let mut ht_capability = [0; HT_CAPABILITY_IE_LEN];
        ht_capability[..2].copy_from_slice(&[45, 26]);
        ht_capability[4] = 0x17;
        // It receives the one-stream MCS.
        ht_capability[5] = 0xff;
        access_point.set_ht_capability_ie(Some(ht_capability));
        access_point
            .set_he_capability_ie(&HE20_MCS9_CAPABILITY)
            .unwrap();
        access_point.set_he_operation_ie(&HE20_OPERATION).unwrap();
        access_point
    }

    fn response(status_code: u16) -> AssociationResponse {
        AssociationResponse {
            capability_info:
                oer_protocols_ieee80211_wire::management::CapabilityInformation::from_bytes([0; 2]),
            status_code: oer_protocols_ieee80211_wire::status::StatusCode::new(status_code),
            association_id: oer_protocols_ieee80211_wire::management::AidField::from_bytes([
                7, 0xc0,
            ]),
            ht_peer: he_access_point().ht_peer_capabilities(),
            ht_operation: HtOperationSaid::Nothing,
            class: OperatingClassSaid::Nothing,
            he: oer_protocols_ieee80211_wire::station::ResponseHeElements::new(
                &HE20_MCS9_CAPABILITY,
                &HE20_OPERATION,
            )
            .unwrap(),
            wmm_element: oer_protocols_ieee80211_wire::scan::ElementPresence::Absent,
            wmm_parameters: None,
            association_comeback: None,
        }
    }

    #[test]
    fn an_he_association_keeps_the_peer_s_he_state() {
        let peer = StaAssociatedPeer::derive(
            &JoinRecord::of(&he_access_point()),
            oer_protocols_ieee80211_wire::protection::ErpProtection::NONE,
            &response(0),
            (ANY, he_mode(), UnmetHe::Binding),
            channel_6(),
        )
        .unwrap();
        let PeerFormat::He { ht, he } = peer.format else {
            panic!("an HE association has an HE peer: {:?}", peer.format)
        };
        assert_eq!(ht.ampdu_parameters().to_bytes(), [0x17]);
        assert_eq!(he.state.bss_color().get(), 5);
        // The MAC's facts are made of the peer's: spacing 5 of 0x17, and the AID.
        assert_eq!(
            he.association,
            oer_protocols_ieee80211_contracts_lower_mac::HeAssociation::new(
                &he.state,
                response(0).association_id,
                oer_protocols_ieee80211_wire::ht::HtAmpduParameters::from_bytes([0x17]).spacing(),
            )
            .unwrap()
        );
        // An HT association with the same access point has nothing of HE.
        let ht = StaAssociatedPeer::derive(
            &JoinRecord::of(&he_access_point()),
            oer_protocols_ieee80211_wire::protection::ErpProtection::NONE,
            &response(0),
            (ANY, ht_mode(), UnmetHe::Binding),
            channel_6(),
        )
        .unwrap();
        assert_eq!(
            ht.format.mode(),
            PhyMode::ht(oer_protocols_ieee80211_contracts_lower_mac::Width::Mhz20)
        );
        assert_eq!(ht.format.he(), None);
    }

    /// The two elements of a channel's powers, and no power of a cap below what the radio sends at.
    #[test]
    fn the_powers_of_a_channel_make_both_elements() {
        use super::super::{HePowerError, StaHePower};
        use oer_portable_values_power::Dbm;
        let of = |powers: [i8; 10]| StaHePower::new(Dbm::new(-11), powers.map(Dbm::new));
        let power = of([20, 20, 20, 20, 19, 19, 18, 18, 16, 15]).unwrap();
        assert_eq!(power.power_capability.minimum(), Dbm::new(-11));
        assert_eq!(power.power_capability.maximum(), Dbm::new(20));
        assert_eq!(power.ul_mu_power.below_mcs_0(), [0, 0, 0, 1, 1, 2, 2, 4, 5]);
        assert_eq!(of([-11; 10]).unwrap().ul_mu_power.below_mcs_0(), [0; 9]);
        assert_eq!(of([-12; 10]), Err(HePowerError::BelowTheLeast));
        let mut rising = [10; 10];
        rising[9] = 11;
        assert_eq!(of(rising), Err(HePowerError::AboveMcs0));
    }

    /// HE is offered by both of its elements, each of which parses; without that the network is joined as
    /// an HT one.
    #[test]
    fn he_needs_both_of_its_elements() {
        use super::super::{StaHePower, StaPhyRequest, negotiate};
        use oer_portable_values_power::Dbm;
        use oer_protocols_ieee80211_contracts_lower_mac::Width;
        use oer_protocols_ieee80211_wire::station::{HeUlMuPowerCapability, StaPowerCapability};
        let power = StaHePower {
            power_capability: StaPowerCapability::new(Dbm::new(-6), Dbm::new(20)).unwrap(),
            ul_mu_power: HeUlMuPowerCapability::new([20; 10].map(Dbm::new)).unwrap(),
        };
        let formats = PhyFormat::He.set().union(PhyFormat::Ht.set());
        let request = StaPhyRequest::<TwoBands>::new(formats, Width::Mhz20).unwrap();
        let offers = |access_point: &ScanRecord| {
            let (_, phy) = negotiate(
                &request,
                (Some(power), UnmetHe::Binding),
                access_point,
                &[],
                channel_6(),
            )
            .unwrap();
            matches!(phy, NegotiatedPhy::He { .. })
        };
        assert!(offers(&he_access_point()));
        let mut without = he_access_point();
        without.set_he_operation_ie(&[]).unwrap();
        assert!(!offers(&without));
        let mut without = he_access_point();
        without.set_he_capability_ie(&[]).unwrap();
        assert!(!offers(&without));
    }

    /// The set of a BSS decides whether the station is an HE one in it, and not how much its access point
    /// can: with 0 to 7 alone, both of it and asked, the station joins with HE; where the BSS asks for more
    /// than the port has, HE-MCS 10 and 11 or a second stream, it joins as an HT one. A set that the access point does
    /// not have itself, as all zeroes of one with a stream, is what the policy says. The response is asked the
    /// same, and says of the link whether a demand was disregarded.
    #[test]
    fn the_basic_he_set_decides_whether_a_network_is_joined_with_he() {
        use super::super::{StaPhyRequest, negotiate};
        use oer_protocols_ieee80211_contracts_lower_mac::Width;
        let formats = PhyFormat::He.set().union(PhyFormat::Ht.set());
        let request = StaPhyRequest::<TwoBands>::new(formats, Width::Mhz20).unwrap();
        let NegotiatedPhy::He {
            power_capability,
            he_ul_mu_power,
            ..
        } = he_mode()
        else {
            panic!("the join is an HE one")
        };
        let power = super::super::StaHePower {
            power_capability,
            ul_mu_power: he_ul_mu_power,
        };
        let one = [0xfd, 0xff, 0xfd, 0xff];
        let eleven = [0xfa, 0xff, 0xfa, 0xff];
        let met = Some(HeDemand::Met);
        let beyond = Some(HeDemand::Disregarded);
        let table = [
            (one, [0xfc, 0xff], met, met),
            (one, [0xfd, 0xff], met, met),
            ([0xfc, 0xff, 0xfc, 0xff], [0xfc, 0xff], met, met),
            // The access point has it, and the station has not.
            (eleven, [0xfe, 0xff], None, None),
            (eleven, [0xf0, 0xff], None, None),
            ([0x00; 4], [0x00; 2], None, None),
            // Neither has.
            (one, [0x00, 0x00], beyond, None),
            (one, [0xfe, 0xff], beyond, None),
            (one, [0xf0, 0xff], beyond, None),
            // It has all of it one way alone.
            ([0xfa, 0xff, 0xfd, 0xff], [0xf0, 0xff], beyond, None),
            ([0xfd, 0xff, 0xfa, 0xff], [0xf0, 0xff], beyond, None),
            // It has no stream of HE one way: it is no access point of HE, whatever it asks.
            ([0xff, 0xff, 0xfd, 0xff], [0xfc, 0xff], None, None),
            ([0xfd, 0xff, 0xff, 0xff], [0x00, 0x00], None, None),
        ];
        let rows = table
            .into_iter()
            .flat_map(|(maps, basic, disregards, binds)| {
                [
                    (maps, basic, UnmetHe::Disregarded, disregards),
                    (maps, basic, UnmetHe::Binding, binds),
                ]
            });
        for (maps, basic, unmet, demand) in rows {
            let mut capability = HE20_MCS9_CAPABILITY;
            capability[20..].copy_from_slice(&maps);
            let mut operation = HE20_OPERATION;
            operation[7..].copy_from_slice(&basic);
            let mut access_point = he_access_point();
            access_point.set_he_capability_ie(&capability).unwrap();
            access_point.set_he_operation_ie(&operation).unwrap();
            let (_, phy) = negotiate(
                &request,
                (Some(power), unmet),
                &access_point,
                &[],
                channel_6(),
            )
            .unwrap();
            let expected = if demand.is_some() {
                PhyMode::HE
            } else {
                PhyMode::ht(Width::Mhz20)
            };
            assert_eq!(phy.mode(), expected, "{maps:x?} {basic:x?} {unmet:?}");
            let mut response = response(0);
            response.he = oer_protocols_ieee80211_wire::station::ResponseHeElements::new(
                &capability,
                &operation,
            )
            .unwrap();
            let derived = StaAssociatedPeer::derive(
                &JoinRecord::of(&he_access_point()),
                ErpProtection::NONE,
                &response,
                (ANY, he_mode(), unmet),
                channel_6(),
            );
            let derived = derived.map(|peer| (peer.format.mode(), peer.demand));
            let refused = StaAssociatedPeerError::HeUnsupported;
            let expected = demand.map(|demand| (PhyMode::HE, demand)).ok_or(refused);
            assert_eq!(derived, expected, "{maps:x?} {basic:x?} {unmet:?}");
        }
    }

    /// What a network asks of its members is held against the format that the join would have: HT is met
    /// by HE too, hash to element by each, and what nobody knows by none, by its number.
    #[test]
    fn a_network_is_joined_only_with_what_it_asks_of_its_members() {
        use super::super::{NotNegotiated, StaPhyRequest, negotiate};
        use oer_portable_values_bounded::Set;
        use oer_protocols_ieee80211_contracts_lower_mac::Width;
        let [non_ht, ht] = [PhyFormat::NonHt.set(), PhyFormat::Ht.set()];
        // It has no power elements of HE, so none of its joins is an HE one.
        let joins = |formats: Set<PhyFormat>, asked: u8| {
            let mut access_point = he_access_point();
            access_point
                .set_extended_supported_rates(&[0x80 | asked])
                .unwrap();
            let request = StaPhyRequest::<TwoBands>::new(formats, Width::Mhz20).unwrap();
            match negotiate(
                &request,
                (None, UnmetHe::Binding),
                &access_point,
                &[],
                channel_6(),
            ) {
                Ok((_, phy)) => Ok(phy.mode()),
                Err(NotNegotiated::NotAMember(asked)) => Err(asked.number()),
                Err(other) => panic!("{other:?}"),
            }
        };
        let ht20 = PhyMode::ht(Width::Mhz20);
        assert_eq!(joins(non_ht, 127), Err(127));
        assert_eq!(joins(ht, 127), Ok(ht20));
        assert_eq!(joins(non_ht.union(ht), 122), Err(122));
        assert_eq!(joins(non_ht, 123), Ok(PhyMode::NON_HT));
        assert_eq!(joins(ht, 123), Ok(ht20));
        assert_eq!(joins(ht, 126), Err(126));
        assert_eq!(joins(ht, 85), Err(85));
    }

    /// A response that lacks one HE element, or both, does not take the station as an HE one.
    #[test]
    fn an_he_association_needs_both_elements_of_the_response() {
        for (capability, operation) in [
            (&HE20_MCS9_CAPABILITY[..], &[][..]),
            (&[][..], &HE20_OPERATION[..]),
            (&[][..], &[][..]),
        ] {
            let mut response = response(0);
            response.he = oer_protocols_ieee80211_wire::station::ResponseHeElements::new(
                capability, operation,
            )
            .unwrap();
            let derived = StaAssociatedPeer::derive(
                &JoinRecord::of(&he_access_point()),
                ErpProtection::NONE,
                &response,
                (ANY, he_mode(), UnmetHe::Binding),
                channel_6(),
            );
            assert!(derived.unwrap_err().he());
        }
    }

    /// A network without WMM contends as DCF does, and one whose WMM element cannot be read by the
    /// defaults of WMM.
    #[test]
    fn an_unreadable_wmm_element_is_no_missing_one() {
        use oer_protocols_ieee80211_wire::extensions::wmm::WmmParameterSet;
        let edca = |access_point: &ScanRecord| {
            StaAssociatedPeer::derive(
                &JoinRecord::of(access_point),
                ErpProtection::NONE,
                &response(0),
                (ANY, ht_mode(), UnmetHe::Binding),
                channel_6(),
            )
            .unwrap()
            .edca
        };
        let mut access_point = he_access_point();
        assert_eq!(edca(&access_point), WmmParameterSet::DCF);
        access_point
            .set_wmm_ie(&[221, 7, 0, 0x50, 0xf2, 2, 1, 1, 0])
            .unwrap();
        assert_eq!(edca(&access_point), WmmParameterSet::WMM_DEFAULT);
    }

    /// The HT elements of the response are the link's: what the access point receives, HT Protection
    /// and the width. Without an HT Operation element in it the scan's stays.
    #[test]
    fn the_responses_ht_elements_are_the_links() {
        use oer_protocols_ieee80211_wire::ht::{ht_operation_ie, ht_peer_capabilities};
        use oer_protocols_ieee80211_wire::protection::HtOperationProtection;
        let mut access_point = he_access_point();
        let channel = Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap();
        let protection = HtOperationProtection {
            mode: HtProtectionMode::TwentyMhz,
            non_greenfield_present: false,
        };
        access_point.set_ht_operation_ie(Some(ht_operation_ie(channel, protection)));
        let mut element = *access_point.ht_capability_ie_bytes().unwrap();
        element[4] = 0x0b;
        let mut response = response(0);
        response.ht_peer = ht_peer_capabilities(&element);
        let derive = |response: &AssociationResponse, phy| {
            StaAssociatedPeer::derive(
                &JoinRecord::of(&access_point),
                ErpProtection::NONE,
                response,
                (ANY, phy, UnmetHe::Binding),
                channel_6(),
            )
            .unwrap()
        };
        for phy in [ht_mode(), he_mode()] {
            let peer = derive(&response, phy);
            assert_eq!(
                peer.format.ht().unwrap().ampdu_parameters().to_bytes(),
                [0x0b]
            );
            assert_eq!(peer.protection.ht, HtProtectionMode::TwentyMhz);
        }
        response.ht_operation = HtOperationSaid::Operates {
            width: ChannelWidth::Mhz40Above,
            protection: HtProtectionMode::NonHtMixed,
        };
        let peer = derive(&response, ht_mode());
        assert_eq!(peer.protection.ht, HtProtectionMode::NonHtMixed);
        assert_eq!(peer.width.operates, ChannelWidth::Mhz40Above);
    }

    /// A response to an HT request without HT Capabilities makes a non-HT link where the request admits
    /// one, and none where it does not. An HE request is as it was.
    #[test]
    fn a_response_without_ht_makes_a_non_ht_link_or_none() {
        let mut response = response(0);
        response.ht_peer = None;
        let derive = |formats, phy| {
            StaAssociatedPeer::derive(
                &JoinRecord::of(&he_access_point()),
                ErpProtection::NONE,
                &response,
                (formats, phy, UnmetHe::Binding),
                channel_6(),
            )
            .map(|peer| peer.format.mode())
        };
        assert_eq!(derive(ANY, ht_mode()), Ok(PhyMode::NON_HT));
        let without = PhyFormat::Ht.set().union(PhyFormat::He.set());
        assert_eq!(
            derive(without, ht_mode()),
            Err(StaAssociatedPeerError::HtNotGranted)
        );
        assert!(!StaAssociatedPeerError::HtNotGranted.he());
        assert_eq!(derive(without, he_mode()), Ok(PhyMode::HE));
    }

    /// A PPDU goes at 40 MHz where the access point receives it, the network is that wide on the
    /// station's two channels and its class is one of 40 MHz: each of the three is asked.
    #[test]
    fn a_ppdu_is_40_mhz_wide_where_three_things_allow_it() {
        use oer_protocols_ieee80211_contracts_lower_mac::Width;
        use oer_protocols_ieee80211_core_upper_mac::protection::Widest;
        use oer_protocols_ieee80211_wire::channel_switch::OperatingClass;
        use oer_protocols_ieee80211_wire::ht::{HtCapabilityInfo, ht_peer_capabilities};
        let above = ChannelWidth::Mhz40Above;
        let widest = |takes, operates, class: Option<u8>, stands| {
            let mut element = *he_access_point().ht_capability_ie_bytes().unwrap();
            let info = HtCapabilityInfo::from_bytes([0; 2])
                .with_width40(takes)
                .with_dsss_cck_40(true);
            element[2..4].copy_from_slice(&info.to_bytes());
            let peer = ht_peer_capabilities(&element).unwrap();
            let mut response = response(0);
            response.ht_peer = Some(peer);
            response.ht_operation = HtOperationSaid::Operates {
                width: operates,
                protection: HtProtectionMode::None,
            };
            response.class = class.map_or(OperatingClassSaid::Nothing, |class| {
                OperatingClassSaid::Operates(OperatingClass::new(class))
            });
            let channel = Channel::ghz2_4(6, stands).unwrap();
            let width = Width::Mhz40;
            let link = StaAssociatedPeer::derive(
                &JoinRecord::of(&he_access_point()),
                ErpProtection::NONE,
                &response,
                (ANY, NegotiatedPhy::Ht { width, peer }, UnmetHe::Binding),
                on(channel),
            );
            link.unwrap().widest(channel)
        };
        for class in [83, 84] {
            assert_eq!(widest(true, above, Some(class), above), Widest::Channel);
        }
        // 81 is of 20 MHz, 116 of the other band, and 32 is 40 MHz by one country's table alone.
        for class in [None, Some(81), Some(116), Some(32), Some(0)] {
            assert_eq!(
                widest(true, above, class, above),
                Widest::Mhz20,
                "{class:?}"
            );
        }
        assert_eq!(widest(false, above, Some(83), above), Widest::Mhz20);
        for operates in [ChannelWidth::Mhz20, ChannelWidth::Mhz40Below] {
            assert_eq!(widest(true, operates, Some(83), above), Widest::Mhz20);
        }
        let twenty = ChannelWidth::Mhz20;
        assert_eq!(widest(false, twenty, None, twenty), Widest::Channel);
    }

    /// In a 40 MHz network DSSS and CCK go only where its access point allows them, and at 20 MHz as ever.
    #[test]
    fn a_40_mhz_network_allows_dsss_or_does_not() {
        use oer_protocols_ieee80211_contracts_lower_mac::Width;
        use oer_protocols_ieee80211_wire::ht::HtCapabilityInfo;
        let slowest = |allows, width| {
            let mut access_point = he_access_point();
            access_point
                .set_extended_supported_rates(&[0x18, 0x30])
                .unwrap();
            let mut element = *access_point.ht_capability_ie_bytes().unwrap();
            let info = HtCapabilityInfo::from_bytes([0; 2])
                .with_width40(true)
                .with_dsss_cck_40(allows);
            element[2..4].copy_from_slice(&info.to_bytes());
            access_point.set_ht_capability_ie(Some(element));
            let on_air = match width {
                Width::Mhz20 => ChannelWidth::Mhz20,
                Width::Mhz40 => ChannelWidth::Mhz40Above,
            };
            let peer = access_point.ht_peer_capabilities().unwrap();
            let mut response = response(0);
            response.ht_peer = Some(peer);
            let link = StaAssociatedPeer::derive(
                &JoinRecord::of(&access_point),
                ErpProtection::NONE,
                &response,
                (ANY, NegotiatedPhy::Ht { width, peer }, UnmetHe::Binding),
                on(Channel::ghz2_4(6, on_air).unwrap()),
            );
            link.unwrap().legacy_rates.slowest().data_rate().kbps()
        };
        assert_eq!(slowest(false, Width::Mhz40), 12_000);
        assert_eq!(slowest(true, Width::Mhz40), 1_000);
        assert_eq!(slowest(false, Width::Mhz20), 1_000);
    }

    /// An access point is associated with only by a rate both sides have on the channel, and the
    /// link has no other.
    #[test]
    fn an_association_has_a_rate_that_the_channel_carries() {
        let derive = |access_point: &ScanRecord, channel| {
            StaAssociatedPeer::derive(
                &JoinRecord::of(access_point),
                ErpProtection::NONE,
                &response(0),
                (ANY, ht_mode(), UnmetHe::Binding),
                channel,
            )
        };
        let in_5ghz = on(Channel::ghz5(36, ChannelWidth::Mhz20).unwrap());
        let mut access_point = he_access_point();
        assert_eq!(
            derive(&access_point, in_5ghz),
            Err(StaAssociatedPeerError::NoCommonRate),
            "it names DSSS and CCK alone"
        );
        assert!(!StaAssociatedPeerError::NoCommonRate.he());
        access_point
            .set_extended_supported_rates(&[0x18, 0x30])
            .unwrap();
        let floor = |channel| {
            let peer = derive(&access_point, channel).unwrap();
            peer.legacy_rates.slowest().data_rate().kbps()
        };
        assert_eq!(floor(in_5ghz), 12_000);
        assert_eq!(floor(channel_6()), 1_000);
    }

    /// The HE Capabilities element with Nominal Packet Padding code 3, the
    /// reserved one (IEEE Std 802.11-2024, 9.4.2.247.3): element byte 18,
    /// bits 7:6, without PPE Thresholds.
    fn reserved_padding_capability() -> [u8; 24] {
        let mut capability = HE20_MCS9_CAPABILITY;
        capability[18] |= 0xc0;
        capability
    }

    fn reserved_padding_peer(
        phy: NegotiatedPhy,
    ) -> Result<StaAssociatedPeer, StaAssociatedPeerError> {
        let capability = reserved_padding_capability();
        let mut access_point = he_access_point();
        access_point.set_he_capability_ie(&capability).unwrap();
        let mut response = response(0);
        response.he = oer_protocols_ieee80211_wire::station::ResponseHeElements::new(
            &capability,
            &HE20_OPERATION,
        )
        .unwrap();
        StaAssociatedPeer::derive(
            &JoinRecord::of(&access_point),
            ErpProtection::NONE,
            &response,
            (ANY, phy, UnmetHe::Binding),
            channel_6(),
        )
    }

    /// What a join decided with [`he_access_point`].
    fn he_mode() -> NegotiatedPhy {
        use oer_portable_values_power::Dbm;
        use oer_protocols_ieee80211_wire::station::{HeUlMuPowerCapability, StaPowerCapability};
        NegotiatedPhy::He {
            peer: he_access_point().ht_peer_capabilities().unwrap(),
            power_capability: StaPowerCapability::new(Dbm::new(0), Dbm::new(20)).unwrap(),
            he_ul_mu_power: HeUlMuPowerCapability::new([20; 10].map(Dbm::new)).unwrap(),
        }
    }

    fn ht_mode() -> NegotiatedPhy {
        NegotiatedPhy::Ht {
            width: oer_protocols_ieee80211_contracts_lower_mac::Width::Mhz20,
            peer: he_access_point().ht_peer_capabilities().unwrap(),
        }
    }

    /// A reserved nominal packet padding costs no association: the access point gets the longest. An HT
    /// association with it reads none.
    #[test]
    fn a_reserved_packet_padding_is_the_longest() {
        use oer_protocols_ieee80211_wire::he::{HePacketPadding, HePacketPaddings};
        let peer = reserved_padding_peer(he_mode()).unwrap();
        assert_eq!(
            peer.format.he().unwrap().state.packet_padding,
            HePacketPaddings::all(HePacketPadding::Us16)
        );
        assert!(
            reserved_padding_peer(ht_mode())
                .unwrap()
                .format
                .he()
                .is_none()
        );
    }

    #[test]
    fn a_refused_association_has_no_peer() {
        assert_eq!(
            StaAssociatedPeer::derive(
                &JoinRecord::of(&he_access_point()),
                oer_protocols_ieee80211_wire::protection::ErpProtection::NONE,
                &response(17),
                (ANY, he_mode(), UnmetHe::Binding),
                channel_6(),
            ),
            Err(StaAssociatedPeerError::Rejected(
                oer_protocols_ieee80211_wire::status::StatusCode::DENIED_NO_MORE_STAS
            ))
        );
    }

    #[test]
    fn the_peer_carries_every_bss_protection_fact() {
        let mut access_point = ScanRecord::new(
            oer_protocols_ieee80211_wire::address::Bssid::new(
                oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 1]))
                    .unwrap(),
            )
            .unwrap(),
            crate::scan::tests::INTERVAL,
        );
        access_point.capability_info =
            oer_protocols_ieee80211_wire::management::CapabilityInformation::from_bytes([
                0x21, 0x04,
            ]);
        access_point
            .set_supported_rates(&[0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24])
            .unwrap();
        access_point
            .set_extended_supported_rates(&[0x30, 0x48, 0x60, 0x6c])
            .unwrap();
        let mut ht_operation = [0; HT_OPERATION_IE_LEN];
        ht_operation[..2].copy_from_slice(&[61, 22]);
        ht_operation[4] = 0x03;
        access_point.set_ht_operation_ie(Some(ht_operation));
        let peer = StaAssociatedPeer::derive(
            &JoinRecord::of(&access_point),
            oer_protocols_ieee80211_wire::protection::ErpProtection::new(
                oer_protocols_ieee80211_wire::protection::ErpInformation::from_bytes([0x07]),
            ),
            &response(0),
            (ANY, ht_mode(), UnmetHe::Binding),
            channel_6(),
        )
        .unwrap();
        let rate_peer = peer.rate_peer();
        assert_eq!(rate_peer.legacy_rates.rates().count(), 12);
        assert!(
            rate_peer
                .legacy_rates
                .contains(oer_protocols_ieee80211_wire::phy::LegacyRate::Ofdm54M)
        );
        let protection = peer.protection;
        assert_eq!(
            protection.erp,
            ErpProtection::new(
                oer_protocols_ieee80211_wire::protection::ErpInformation::from_bytes([0])
                    .with_use_protection(true)
                    .with_barker(true)
            )
        );
        assert_eq!(protection.ht, HtProtectionMode::NonHtMixed);
        assert!(protection.short_preamble);
        assert_eq!(
            protection.basic_rates,
            BasicRates::from_rate_elements(&[0x82, 0x84, 0x8b, 0x96], &[])
        );
        assert_eq!(protection.he_txop_rts_threshold, TxopRtsThreshold::Off);
    }
}

mod request {
    use super::super::{StaPhyRequest, StaPhyRequestError};
    use oer_portable_values_bounded::Set;
    use oer_protocols_ieee80211_contracts_lower_mac::{
        FormatWidths, Ieee80211Capabilities, LowerMacCapabilities, PhyFormat, RateSupport,
        ReceiveRule, Support, Width,
    };
    use oer_protocols_ieee80211_wire::channel::Band;

    const fn capabilities(formats: FormatWidths) -> LowerMacCapabilities {
        LowerMacCapabilities {
            bands: Band::Ghz2_4.set(),
            formats,
            rates: RateSupport {
                dsss_cck: Support::Supported,
                ofdm: Support::Supported,
                ht_max_mcs: oer_protocols_ieee80211_wire::phy::HtMcs::new(7),
                ht_short_guard: Width::Mhz20.set().union(Width::Mhz40.set()),
                he_max_mcs: oer_protocols_ieee80211_wire::phy::HeMcs::new(9),
                he_dcm: Support::Supported,
                he_ldpc: Support::Supported,
                spatial_streams: oer_protocols_ieee80211_wire::phy::SpatialStreams::ONE,
            },
            ampdu: oer_protocols_ieee80211_contracts_lower_mac::AmpduCapabilities::NONE,
            max_mpdu_length: oer_protocols_ieee80211_contracts_lower_mac::MpduOctets::constant::<
                2304,
            >(),
            station_receive_filters: ReceiveRule::BSS_MEMBER,
            access_point_receive_filters: ReceiveRule::BSS_MEMBER,
            rx_block_ack_max_tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<7>(),
            rx_block_ack_max_window: Some(
                oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<64>(),
            ),
            rx_amsdu_in_ampdu: true,
            edca_max_aifsn: oer_portable_values_bounded::bits::U8::constant::<15>(),
            edca_max_cw_exponent: oer_portable_values_bounded::bits::U8::constant::<10>(),
            edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(
                u16::MAX,
            ),
        }
    }

    /// Non-HT at 20 MHz and HT at 20 and 40 MHz: no HE.
    struct WithoutHe;
    impl Ieee80211Capabilities for WithoutHe {
        const CAPS: LowerMacCapabilities = capabilities(FormatWidths {
            non_ht: Width::Mhz20.set(),
            ht: Width::Mhz20.set().union(Width::Mhz40.set()),
            he: Set::<Width>::EMPTY,
        });
    }

    /// Every format at 20 MHz only.
    struct Narrow;
    impl Ieee80211Capabilities for Narrow {
        const CAPS: LowerMacCapabilities = capabilities(FormatWidths {
            non_ht: Width::Mhz20.set(),
            ht: Width::Mhz20.set(),
            he: Width::Mhz20.set(),
        });
    }

    const BELOW_HE: Set<PhyFormat> = PhyFormat::NonHt.set().union(PhyFormat::Ht.set());

    /// Two requests are one where both their formats and their width are.
    #[test]
    fn a_request_is_its_formats_and_its_width() {
        let request = |formats, widest| StaPhyRequest::<WithoutHe>::new(formats, widest).unwrap();
        let ht = PhyFormat::Ht.set();
        let one = request(ht, Width::Mhz20);
        assert!(one == request(ht, Width::Mhz20));
        assert!(one != request(ht, Width::Mhz40));
        assert!(one != request(BELOW_HE, Width::Mhz20));
        let printed = std::format!("{one:?}");
        assert!(
            printed.contains("Ht") && printed.contains("Mhz20"),
            "{printed}"
        );
    }

    /// The constructor answers a request at run time as it does a constant:
    /// each refusal with its datum, and the requests the chip offers built.
    #[test]
    fn a_request_outside_the_chip_is_refused_with_its_reason() {
        assert_eq!(
            StaPhyRequest::<WithoutHe>::new(Set::<PhyFormat>::EMPTY, Width::Mhz20),
            Err(StaPhyRequestError::NoFormat)
        );
        assert_eq!(
            StaPhyRequest::<WithoutHe>::new(PhyFormat::He.set(), Width::Mhz20),
            Err(StaPhyRequestError::FormatNotOffered(PhyFormat::He))
        );
        assert_eq!(
            StaPhyRequest::<WithoutHe>::new(BELOW_HE.union(PhyFormat::He.set()), Width::Mhz40),
            Err(StaPhyRequestError::FormatNotOffered(PhyFormat::He))
        );
        let below_he = StaPhyRequest::<WithoutHe>::new(BELOW_HE, Width::Mhz40)
            .expect("non-HT and HT up to 40 MHz are offered");
        assert_eq!(
            (below_he.formats(), below_he.widest()),
            (BELOW_HE, Width::Mhz40)
        );
        assert_eq!(
            StaPhyRequest::<Narrow>::new(BELOW_HE, Width::Mhz40),
            Err(StaPhyRequestError::WidthNotOffered(Width::Mhz40))
        );
        assert_eq!(
            StaPhyRequest::<Narrow>::new(PhyFormat::He.set(), Width::Mhz40),
            Err(StaPhyRequestError::WidthNotOffered(Width::Mhz40))
        );
        assert!(StaPhyRequest::<Narrow>::new(PhyFormat::He.set(), Width::Mhz20).is_ok());
    }
}

/// Within one beacon every ERP element counts, in either order; a damaged one asks for protection and
/// long preambles; and each beacon is read alone.
#[test]
fn each_beacon_says_its_own_erp_protection() {
    use oer_protocols_ieee80211_wire::{
        management::AidField,
        protection::{ErpInformation, ErpProtection},
        station_beacon::parse_sta_beacon,
    };
    const BSSID: [u8; 6] = [0x20, 0x21, 0x22, 0x23, 0x24, 0x25];
    let of = |elements: &[u8]| {
        let mut frame = std::vec![0_u8; 36];
        frame[0] = 0x80;
        frame[4..10].fill(0xff);
        frame[10..16].copy_from_slice(&BSSID);
        frame[16..22].copy_from_slice(&BSSID);
        frame[32..34].copy_from_slice(&100_u16.to_le_bytes());
        frame.extend_from_slice(elements);
        let bssid = oer_protocols_ieee802_wire::Eui48::new(BSSID);
        let beacon = parse_sta_beacon(
            &frame,
            bssid,
            AidField::from_bytes([1, 0xc0]),
            oer_protocols_ieee80211_wire::channel::Band::Ghz2_4,
        )
        .unwrap();
        super::erp_protection(beacon.erp)
    };
    let asks = |protection, barker| {
        ErpProtection::new(
            ErpInformation::from_bytes([0])
                .with_use_protection(protection)
                .with_barker(barker),
        )
    };
    for (elements, said) in [
        (&[42, 1, 0x02, 42, 1, 0x00][..], asks(true, false)),
        (&[42, 1, 0x00, 42, 1, 0x02], asks(true, false)),
        (&[42, 1, 0x02, 42, 1, 0x02], asks(true, false)),
        (&[42, 1, 0x00], ErpProtection::NONE),
        (&[], ErpProtection::NONE),
        (&[42, 2, 0x02, 0x02], asks(true, true)),
        (&[42, 1, 0x04], asks(false, true)),
    ] {
        assert_eq!(of(elements), said, "{elements:?}");
    }
}
