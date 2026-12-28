use super::*;
use std::vec::Vec;

/// An HT Capabilities element with this first information.
fn ht(info: HtCapabilityInfo) -> Vec<u8> {
    let mut element = std::vec![45, 26];
    element.extend(info.to_bytes());
    element.resize(HT_CAPABILITY_IE_LEN, 0);
    element
}

/// An Overlapping BSS Scan Parameters element, its fields in their order.
fn parameters(fields: [u16; 7]) -> Vec<u8> {
    let mut element = std::vec![74, 14];
    for field in fields {
        element.extend([(field & 0xff) as u8, (field >> 8) as u8]);
    }
    element
}

/// What `hostapd` says by `obss_interval=300`: the standard's own values.
const DEFAULTS: [u16; 7] = [20, 10, 300, 200, 20, 5, 25];

#[test]
fn a_bss_is_read_by_what_it_says_and_by_what_it_leaves_out() {
    let able = HtCapabilityInfo::from_bytes([0; 2]).with_width40(true);
    let elements = [
        &[0, 1, b'n'][..],
        &[3, 1, 6],
        &ht(able),
        &[59, 2, 83, 81],
        &parameters([30, 20, 10, 400, 40, 5, 0]),
        &[127, 1, 0b101],
    ]
    .concat();
    let said = BssCoexistence::read(&elements).unwrap();
    assert_eq!(
        said.ht,
        HtSaid::Has {
            able: HtWidth::Mhz40,
            around: FortyMhzAround::Allowed
        }
    );
    assert_eq!(said.channel, Some(Ghz2_4Primary::Channel6));
    assert_eq!(
        said.class,
        OperatingClassSaid::Operates(OperatingClass::GHZ2_4_MHZ40_ABOVE)
    );
    assert!(said.takes_reports);
    let parameters = said.parameters.unwrap();
    let times = |dwell, total| ScanTimes {
        dwell: TimeUnits::new(dwell),
        total: TimeUnits::new(total),
    };
    assert_eq!(parameters.passive(), times(30, 400));
    assert_eq!(parameters.active(), times(20, 40));
    assert_eq!(parameters.interval(), Duration::from_secs(10));

    // One of 802.11b, which says nothing of all that.
    let legacy = BssCoexistence::read(&[0, 1, b'b', 3, 1, 15]).unwrap();
    assert_eq!(
        legacy,
        BssCoexistence {
            ht: HtSaid::Nothing,
            channel: None,
            class: OperatingClassSaid::Nothing,
            takes_reports: false,
            parameters: None,
        }
    );
    let intolerant = ht(HtCapabilityInfo::from_bytes([0; 2]).with_forty_mhz_intolerant(true));
    let said = BssCoexistence::read(&intolerant).unwrap();
    assert_eq!(
        said.ht,
        HtSaid::Has {
            able: HtWidth::Mhz20,
            around: FortyMhzAround::Intolerant
        }
    );
    // The bit beside it alone, and a field of no octet.
    for others in [&[127, 1, 0b100][..], &[127, 0]] {
        assert!(!BssCoexistence::read(others).unwrap().takes_reports);
    }
}

/// A cut list, or HT Capabilities that cannot be read, make no BSS without HT.
#[test]
fn a_bss_that_is_not_read_whole_is_not_said_to_be_without_ht() {
    assert_eq!(BssCoexistence::read(&[3, 1, 6, 45, 26, 2]), None);
    assert_eq!(BssCoexistence::read(&[3, 1, 6, 45]), None);
    assert_eq!(BssCoexistence::read(&[3, 1, 6, 45, 2, 2, 0]), None);
}

#[test]
fn parameters_are_taken_whole_and_within_their_ranges() {
    let read = |fields| {
        BssCoexistence::read(&parameters(fields))
            .unwrap()
            .parameters
    };
    assert_eq!(read(DEFAULTS), Some(OverlapScanParameters::DEFAULT));
    // The least and the most of each, and one beyond.
    let least = [5, 10, 10, 200, 20, 5, 0];
    let most = [1_000, 1_000, 900, 10_000, 10_000, 100, 100];
    assert!(read(least).is_some());
    assert!(read(most).is_some());
    for place in 0..DEFAULTS.len() {
        let mut above = DEFAULTS;
        above[place] = most[place] + 1;
        assert_eq!(read(above), None, "{place}");
        if let Some(value) = least[place].checked_sub(1) {
            let mut below = DEFAULTS;
            below[place] = value;
            assert_eq!(read(below), None, "{place}");
        }
    }
    let short = &parameters(DEFAULTS)[2..15];
    let cut = [&[74, 13], short].concat();
    assert_eq!(BssCoexistence::read(&cut).unwrap().parameters, None);
}

#[test]
fn a_report_has_an_element_for_each_class_with_a_channel() {
    let channels = |numbers: &[u8]| {
        Set::of_each(
            numbers
                .iter()
                .map(|number| Ghz2_4Primary::new(*number).unwrap()),
        )
    };
    let reports = [
        IntolerantChannels {
            class: OperatingClass::UNKNOWN,
            channels: channels(&[11, 1]),
        },
        IntolerantChannels {
            class: OperatingClass::GHZ2_4_MHZ40_BELOW,
            channels: Set::EMPTY,
        },
        IntolerantChannels {
            class: OperatingClass::GHZ2_4_MHZ20,
            channels: channels(&[6]),
        },
    ];
    let says = Coexistence::NOTHING.with_twenty_mhz_request(true);
    let mut out = [0; Coexistence::capacity::<3>()];
    let action = says.encode_action(reports, &mut out).unwrap();
    assert_eq!(action, [4, 0, 72, 1, 0b100, 73, 3, 0, 1, 11, 73, 2, 81, 6]);
    assert_eq!(Coexistence::parse_action(action), Some(says));
    assert_eq!(says.encode_action(reports, &mut [0; 13]), None);

    // The capacity is that of every channel in each class.
    let every = [IntolerantChannels {
        class: OperatingClass::UNKNOWN,
        channels: Set::all(),
    }; 3];
    let whole = Coexistence::NOTHING.encode_action(every, &mut out).unwrap();
    assert_eq!(whole.len(), Coexistence::capacity::<3>());
    let numbers: Vec<u8> = (1..=14).collect();
    assert_eq!(whole[8..22], numbers);
}

#[test]
fn a_request_of_the_access_point_is_read_and_nothing_else_is_one() {
    let asks = Coexistence::parse_action(&[4, 0, 72, 1, 1]).unwrap();
    assert!(asks.information_request() && !asks.twenty_mhz_request());
    for other in [
        &[4, 0][..],
        // Another category, another action, another element, another length.
        &[9, 0, 72, 1, 1],
        &[4, 4, 72, 1, 1],
        &[4, 0, 73, 1, 1],
        &[4, 0, 72, 2, 1, 0],
        &[4, 0, 72, 1],
    ] {
        assert_eq!(Coexistence::parse_action(other), None, "{other:?}");
    }
}

#[test]
fn a_channel_of_the_band_has_its_number() {
    for number in 0..=u8::MAX {
        let channel = Ghz2_4Primary::new(number);
        assert_eq!(channel.is_some(), (1..=14).contains(&number));
        assert_eq!(channel.map_or(number, Ghz2_4Primary::number), number);
    }
    assert_eq!(
        Set::<Ghz2_4Primary>::all().members().count(),
        Ghz2_4Primary::COUNT
    );
}

/// No octets make a panic, and what is read is within its bounds.
#[test]
fn any_octets_are_read_or_refused() {
    let seeds: [&[u8]; 3] = [
        &parameters(DEFAULTS),
        &[4, 0, 72, 1, 1, 73, 2, 81, 6],
        &ht(HtCapabilityInfo::from_bytes([2, 0x40])),
    ];
    let count = if cfg!(miri) { 200 } else { 20_000 };
    crate::fuzz::inputs(&seeds, count, 64, |bytes| {
        let _ = Coexistence::parse_action(bytes);
        if let Some(parameters) = BssCoexistence::read(bytes).and_then(|said| said.parameters) {
            assert!(parameters.interval() >= Duration::from_secs(10));
        }
    });
}
