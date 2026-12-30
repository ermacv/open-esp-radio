use super::*;
use crate::channel::{Channel, ChannelWidth};
use crate::rates::AdvertisedRate::{Basic, Other};
use crate::rates::SupportedRate;
use crate::sequence::seq;
use oer_protocols_ieee802_wire::Eui48;

/// The classes of a station that operates on channel 6 alone.
fn on_channel_6() -> SupportedOperatingClasses {
    let channel = Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap();
    SupportedOperatingClasses::new(channel, [channel])
}

const SOURCE: [u8; 6] = [0x02, 0x00, 0x00, 0x12, 0x34, 0x56];

#[test]
fn encodes_wildcard_probe_request() {
    let mut output = [0xa5; 64];
    let length = ProbeRequest {
        destination: Eui48::BROADCAST,
        source: Eui48::new(SOURCE),
        bssid: Eui48::BROADCAST,
        sequence_number: seq(0x123),
        ssid: b"",
        supported_rates: &[
            Basic(SupportedRate::Dsss1M),
            Basic(SupportedRate::Dsss2M),
            Basic(SupportedRate::Cck5M5),
            Basic(SupportedRate::Cck11M),
        ],
        operates: on_channel_6(),
        ht_capability: None,
        he_capability: None,
    }
    .encode(&mut output)
    .unwrap()
    .len();

    assert_eq!(length, 39);
    assert_eq!(&output[0..2], &[0x40, 0x00]);
    assert_eq!(&output[2..4], &[0, 0]);
    assert_eq!(&output[4..10], &[0xff; 6]);
    assert_eq!(&output[10..16], &SOURCE);
    assert_eq!(&output[16..22], &[0xff; 6]);
    assert_eq!(&output[22..24], &[0x30, 0x12]);
    assert_eq!(&output[24..32], &[0, 0, 1, 4, 0x82, 0x84, 0x8b, 0x96]);
    // Class 81, and that it follows an extended channel switch.
    assert_eq!(&output[32..39], &[59, 2, 81, 81, 127, 1, 0x04]);
    assert_eq!(output[39], 0xa5);
}

#[test]
fn encodes_directed_request_and_extended_rates() {
    let rates = [
        Basic(SupportedRate::Dsss1M),
        Basic(SupportedRate::Dsss2M),
        Basic(SupportedRate::Cck5M5),
        Basic(SupportedRate::Cck11M),
        Other(SupportedRate::Ofdm6M),
        Other(SupportedRate::Ofdm9M),
        Other(SupportedRate::Ofdm12M),
        Other(SupportedRate::Ofdm18M),
        Other(SupportedRate::Ofdm24M),
        Other(SupportedRate::Ofdm36M),
        Other(SupportedRate::Ofdm48M),
        Other(SupportedRate::Ofdm54M),
    ];
    let mut output = [0; 64];
    let length = ProbeRequest {
        destination: Eui48::BROADCAST,
        source: Eui48::new(SOURCE),
        bssid: Eui48::BROADCAST,
        sequence_number: seq(0),
        ssid: b"open",
        supported_rates: &rates,
        operates: on_channel_6(),
        ht_capability: None,
        he_capability: None,
    }
    .encode(&mut output)
    .unwrap()
    .len();

    assert_eq!(length, 53);
    assert_eq!(&output[24..30], &[0, 4, b'o', b'p', b'e', b'n']);
    assert_eq!(
        &output[30..40],
        &[1, 8, 0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24]
    );
    assert_eq!(&output[40..46], &[50, 4, 0x30, 0x48, 0x60, 0x6c]);
}

/// An HT station's request has its HT Capabilities between its operating classes and its Extended
/// Capabilities, as the standard orders them.
#[test]
fn an_ht_stations_probe_says_so() {
    let mut element = [7; 28];
    element[..2].copy_from_slice(&[45, 26]);
    let mut output = [0; 128];
    let frame = ProbeRequest {
        destination: Eui48::BROADCAST,
        source: Eui48::new(SOURCE),
        bssid: Eui48::BROADCAST,
        sequence_number: seq(0),
        ssid: b"",
        supported_rates: &[Basic(SupportedRate::Dsss1M)],
        operates: on_channel_6(),
        ht_capability: Some(&element),
        he_capability: None,
    }
    .encode(&mut output)
    .unwrap();
    assert_eq!(&frame[29..33], &[59, 2, 81, 81]);
    assert_eq!(&frame[33..61], &element);
    assert_eq!(&frame[61..], &[127, 1, 0x05]);
    assert_eq!(element[2] & 2, 2, "able of 40 MHz, so it takes reports");
}

#[test]
fn rejects_invalid_inputs_before_touching_output() {
    let mut output = [0xa5; 31];
    let error = ProbeRequest {
        destination: Eui48::BROADCAST,
        source: Eui48::new(SOURCE),
        bssid: Eui48::BROADCAST,
        sequence_number: seq(0),
        ssid: b"",
        supported_rates: &[
            Basic(SupportedRate::Dsss1M),
            Basic(SupportedRate::Dsss2M),
            Basic(SupportedRate::Cck5M5),
            Basic(SupportedRate::Cck11M),
        ],
        operates: on_channel_6(),
        ht_capability: None,
        he_capability: None,
    }
    .encode(&mut output)
    .unwrap_err();
    assert_eq!(error, ProbeRequestError::OutputTooSmall { required: 39 });
    assert_eq!(output, [0xa5; 31]);

    assert_eq!(
        ProbeRequest {
            destination: Eui48::BROADCAST,
            source: Eui48::new(SOURCE),
            bssid: Eui48::BROADCAST,
            sequence_number: seq(0),
            ssid: &[0; MAX_SSID_LEN + 1],
            supported_rates: &[Basic(SupportedRate::Dsss1M)],
            operates: on_channel_6(),
            ht_capability: None,
            he_capability: None,
        }
        .encode(&mut [0; 64]),
        Err(ProbeRequestError::SsidTooLong)
    );
    assert_eq!(
        ProbeRequest {
            destination: Eui48::BROADCAST,
            source: Eui48::new(SOURCE),
            bssid: Eui48::BROADCAST,
            sequence_number: seq(0),
            ssid: b"",
            supported_rates: &[],
            operates: on_channel_6(),
            ht_capability: None,
            he_capability: None,
        }
        .encode(&mut [0; 64]),
        Err(ProbeRequestError::NoSupportedRates)
    );
}

#[test]
fn a_management_header_round_trips_and_a_short_frame_is_refused() {
    let mut frame = [0_u8; 26];
    frame[..2].copy_from_slice(&0x40d0_u16.to_le_bytes());
    frame[2..4].copy_from_slice(&0x013a_u16.to_le_bytes());
    frame[4..10].copy_from_slice(&[0x01, 0, 0x5e, 0, 0, 1]);
    frame[10..16].copy_from_slice(&[2; 6]);
    frame[16..22].copy_from_slice(&[4; 6]);
    frame[22..24].copy_from_slice(&0x1230_u16.to_le_bytes());
    frame[24..].copy_from_slice(&[7, 8]);
    let (header, body) = ManagementHeader::split(&frame).unwrap();
    assert!(header.frame_control.protected());
    assert_eq!(header.duration.to_bytes(), [0x3a, 0x01]);
    assert_eq!(header.transmitter, Eui48::new([2; 6]));
    assert_eq!(header.bssid, Eui48::new([4; 6]));
    assert_eq!(header.sequence_control.sequence().get(), 0x123);
    assert_eq!(body, &[7, 8]);
    assert_eq!(header.to_bytes(), frame[..24]);
    assert_eq!(ManagementHeader::split(&frame[..23]), None);
}

#[test]
fn a_dialog_token_is_any_octet_and_a_nonzero_sequence_skips_zero() {
    assert_eq!(DialogToken::ZERO.value(), 0);
    for value in 0..=u8::MAX {
        assert_eq!(DialogToken::new(value).value(), value);
    }
    assert_eq!(DialogToken::new(1).next_nonzero(), DialogToken::new(2));
    assert_eq!(DialogToken::new(254).next_nonzero(), DialogToken::new(255));
    assert_eq!(DialogToken::new(255).next_nonzero(), DialogToken::new(1));
}

#[test]
fn an_association_id_is_1_to_2007_and_its_field_has_both_markers() {
    for value in 0..=u16::MAX {
        let id = AssociationId::new(value);
        assert_eq!(id.is_some(), (1..=2007).contains(&value), "{value}");
        if let Some(id) = id {
            assert_eq!(id.value(), value);
            assert_eq!(id.field().to_bytes(), (value | 0xc000).to_le_bytes());
            assert_eq!(AssociationId::from_field(id.field()), Some(id));
        }
    }
    assert_eq!(
        AssociationId::from_field(AidField::from_bytes([1, 0])),
        AssociationId::new(1)
    );
}

/// The identifiers' places begin at zero, and no two identifiers share one.
#[test]
fn an_identifier_has_its_place_among_the_identifiers() {
    for value in 1..=AssociationId::MAX {
        let place = AssociationId::new(value).unwrap().index();
        assert_eq!(place.get() + 1, usize::from(value));
    }
}

/// Only an interval of the comeback's type is one: a key's lifetime is a count of seconds, and neither
/// a zero nor a cut element says a time.
#[test]
fn a_timeout_interval_is_read_by_its_type() {
    use crate::tsf::ComebackTime;
    let element = association_comeback_element(ComebackTime::new(0x0102));
    assert_eq!(element, [56, 5, 3, 2, 1, 0, 0]);
    let read = |change: &dyn Fn(&mut [u8; 7])| {
        let mut element = element;
        change(&mut element);
        association_comeback(&element)
    };
    assert_eq!(read(&|_| ()), Some(ComebackTime::new(0x0102)));
    for other in [0, 1, 2, 4] {
        assert_eq!(read(&|element| element[2] = other), None, "{other}");
    }
    assert_eq!(read(&|element| element[3..].fill(0)), None);
    assert_eq!(association_comeback(&element[..6]), None);
}
