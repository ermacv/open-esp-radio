use super::*;

const CAPABILITIES: MacServiceCapabilities = MacServiceCapabilities {
    interfaces: MacInterfaceCapabilities {
        standalone_monitor: crate::Support::Unsupported,
        monitor_with_interfaces: crate::Support::Unsupported,
        raw_monitor_tap: crate::Support::Unsupported,
        normalized_monitor_tap: crate::Support::Unsupported,
        protocol_validated_monitor_tap: crate::Support::Unsupported,
    },
    channel_contexts: 1,
};

#[test]
fn implemented_monitor_taps_are_explicit() {
    assert!(
        !CAPABILITIES
            .interfaces
            .supports_monitor_tap(crate::MonitorTapPoint::Raw)
    );
}

#[test]
fn receive_metadata_keeps_absence_and_provenance_distinct() {
    let staged = MacRxMetadata {
        channel: RxEvidence::HardwareObserved(
            Channel::ghz2_4(
                6,
                oer_protocols_ieee80211_wire::channel::ChannelWidth::Mhz20,
            )
            .unwrap(),
        ),
        rate: RxEvidence::HardwareObserved(11_u8),
        rssi_dbm: RxEvidence::HardwareObserved(oer_protocols_ieee80211_wire::power::Dbm::new(-47)),
        crypto: RxEvidence::Unavailable,
        aggregation: RxEvidence::Unavailable,
        amsdu: RxEvidence::Unavailable,
    };
    assert!(staged.channel.is_available());
    assert!(!staged.crypto.is_available());

    let validated = MacRxMetadata {
        crypto: RxEvidence::ProtocolValidated(RxCryptoStatus::DecryptedAndIntegrityVerified),
        aggregation: RxEvidence::HardwareObserved(Aggregation::SMpdu),
        amsdu: RxEvidence::ProtocolValidated(false),
        ..staged
    };
    assert_ne!(validated.crypto, staged.crypto);
    assert_eq!(
        validated.aggregation.as_ref(),
        RxEvidence::HardwareObserved(&Aggregation::SMpdu)
    );
    assert_eq!(validated.amsdu, RxEvidence::ProtocolValidated(false));
}

#[test]
fn a_chip_rate_maps_to_the_portable_rate_with_its_provenance() {
    use oer_protocols_ieee80211_wire::phy::LegacyRate;

    let chip = MacRxMetadata {
        rate: RxEvidence::HardwareObserved(0x0b_u8),
        rssi_dbm: RxEvidence::HardwareObserved(oer_protocols_ieee80211_wire::power::Dbm::new(-50)),
        ..MacRxMetadata::unavailable()
    };
    let decode = |code| (code == 0x0b).then_some(PhyRate::Legacy(LegacyRate::Ofdm6M));
    let portable: MacRxMetadata = chip.map_rate(decode);
    assert_eq!(
        portable.rate,
        RxEvidence::HardwareObserved(PhyRate::Legacy(LegacyRate::Ofdm6M))
    );
    assert_eq!(portable.rssi_dbm, chip.rssi_dbm);
    let unknown = MacRxMetadata {
        rate: RxEvidence::HardwareObserved(0x1f_u8),
        ..chip
    };
    assert_eq!(unknown.map_rate(decode).rate, RxEvidence::Unavailable);
}

#[test]
fn a_rate_conversion_keeps_every_other_field_as_it_was() {
    let chip = MacRxMetadata {
        channel: RxEvidence::HardwareObserved(
            Channel::ghz2_4(
                11,
                oer_protocols_ieee80211_wire::channel::ChannelWidth::Mhz20,
            )
            .unwrap(),
        ),
        rate: RxEvidence::ProtocolValidated(7_u8),
        rssi_dbm: RxEvidence::HardwareObserved(oer_protocols_ieee80211_wire::power::Dbm::new(-61)),
        crypto: RxEvidence::ProtocolValidated(RxCryptoStatus::DecryptedAndIntegrityVerified),
        aggregation: RxEvidence::HardwareObserved(Aggregation::SMpdu),
        amsdu: RxEvidence::ProtocolValidated(true),
    };
    let portable = chip.map_rate(|code| Some(u16::from(code) + 1));
    assert_eq!(portable.rate, RxEvidence::ProtocolValidated(8_u16));
    assert_eq!(portable.channel, chip.channel);
    assert_eq!(portable.rssi_dbm, chip.rssi_dbm);
    assert_eq!(portable.crypto, chip.crypto);
    assert_eq!(portable.aggregation, chip.aggregation);
    assert_eq!(portable.amsdu, chip.amsdu);
}
