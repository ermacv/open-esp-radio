use super::*;

const NOTHING: HtSig = HtSig::from_bytes([0; 4]);

fn aggregate() -> HtSig {
    NOTHING.with_aggregation(true)
}

fn observed(value: Aggregation) -> RxEvidence<Aggregation> {
    RxEvidence::HardwareObserved(value)
}

#[test]
fn each_format_seen_is_told_by_its_own_evidence() {
    use WifiRxControlPrefixBbFormat as Format;
    // A format's own evidence decides; the other's value changes nothing.
    for (signal, members) in [
        (NOTHING, Members::NotSole),
        (NOTHING, Members::Sole),
        (aggregate(), Members::NotSole),
        (aggregate(), Members::Sole),
    ] {
        for legacy in [Format::BB_FORMAT_DSSS_CCK, Format::BB_FORMAT_OFDM] {
            assert_eq!(
                carried(legacy, signal, members),
                observed(Aggregation::Single)
            );
        }
        let ht = if signal.aggregation() {
            Aggregation::Ampdu
        } else {
            Aggregation::Single
        };
        assert_eq!(carried(Format::BB_FORMAT_HT, signal, members), observed(ht));
        let he = match members {
            Members::Sole => Aggregation::SMpdu,
            Members::NotSole => Aggregation::Ampdu,
        };
        assert_eq!(
            carried(Format::BB_FORMAT_HE_SU, signal, members),
            observed(he)
        );
    }
}

#[test]
fn a_format_no_run_showed_gives_no_evidence() {
    use WifiRxControlPrefixBbFormat as Format;
    let seen = [
        Format::BB_FORMAT_DSSS_CCK,
        Format::BB_FORMAT_OFDM,
        Format::BB_FORMAT_HT,
        Format::BB_FORMAT_HE_SU,
    ];
    for format in (0..=u8::MAX).filter(|format| !seen.contains(format)) {
        assert_eq!(
            carried(format, aggregate(), Members::Sole),
            RxEvidence::Unavailable
        );
    }
}

/// Every header whose octets are zero but one, with that octet's value.
fn headers() -> impl Iterator<Item = [u8; WifiRxControlPrefix::SIZE]> {
    (0..WifiRxControlPrefix::SIZE).flat_map(|at| {
        (0..=u8::MAX).map(move |value| {
            let mut header = [0; WifiRxControlPrefix::SIZE];
            header[at] = value;
            header
        })
    })
}

#[test]
fn a_header_of_he_tells_its_sole_member_by_the_macs_word() {
    use WifiRxControlPrefixBbFormat as Format;
    let he = headers()
        .find(|header| {
            WifiRxControlPrefix::new(header).bb_format().bb_format() == Format::BB_FORMAT_HE_SU
        })
        .unwrap();
    let mut told = [0_usize; 2];
    for other in headers() {
        let header: [u8; WifiRxControlPrefix::SIZE] = core::array::from_fn(|at| he[at] | other[at]);
        let prefix = WifiRxControlPrefix::new(&header);
        if prefix.bb_format().bb_format() != Format::BB_FORMAT_HE_SU {
            continue;
        }
        let sole = prefix.single_mpdu().single_mpdu();
        told[usize::from(sole)] += 1;
        let expected = if sole {
            Aggregation::SMpdu
        } else {
            Aggregation::Ampdu
        };
        assert_eq!(aggregation(&header), observed(expected));
    }
    assert!(told.iter().all(|&count| count != 0), "{told:?}");
}

#[test]
fn a_header_of_ht_tells_an_aggregate_by_its_ht_sig() {
    use WifiRxControlPrefixBbFormat as Format;
    // IEEE Std 802.11-2020, 19.3.9.4.3: bit 3 of HT-SIG2, after HT-SIG1's 24.
    const AGGREGATION: u32 = 1 << 27;
    let ht = headers()
        .find(|header| {
            WifiRxControlPrefix::new(header).bb_format().bb_format() == Format::BB_FORMAT_HT
        })
        .unwrap();
    let mut told = [0_usize; 2];
    for other in headers() {
        let header: [u8; WifiRxControlPrefix::SIZE] = core::array::from_fn(|at| ht[at] | other[at]);
        let prefix = WifiRxControlPrefix::new(&header);
        if prefix.bb_format().bb_format() != Format::BB_FORMAT_HT {
            continue;
        }
        let aggregate = prefix.he_siga1().value() & AGGREGATION != 0;
        told[usize::from(aggregate)] += 1;
        let expected = if aggregate {
            Aggregation::Ampdu
        } else {
            Aggregation::Single
        };
        assert_eq!(aggregation(&header), observed(expected));
    }
    assert!(told.iter().all(|&count| count != 0), "{told:?}");
}
