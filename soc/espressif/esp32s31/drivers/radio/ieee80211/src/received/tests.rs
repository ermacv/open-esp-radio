use std::collections::BTreeSet;
use std::vec::Vec;

use oer_protocols_ieee80211_wire::channel::ChannelWidth;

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
    // A format's own evidence decides; the other's value changes nothing.
    for (signal, members) in [
        (NOTHING, Members::NotSole),
        (NOTHING, Members::Sole),
        (aggregate(), Members::NotSole),
        (aggregate(), Members::Sole),
    ] {
        for legacy in [BbFormat::DsssCck, BbFormat::Ofdm] {
            assert_eq!(
                carried(Some(legacy), signal, members),
                observed(Aggregation::Single)
            );
        }
        let ht = if signal.aggregation() {
            Aggregation::Ampdu
        } else {
            Aggregation::Single
        };
        assert_eq!(carried(Some(BbFormat::Ht), signal, members), observed(ht));
        let he = match members {
            Members::Sole => Aggregation::SMpdu,
            Members::NotSole => Aggregation::Ampdu,
        };
        assert_eq!(carried(Some(BbFormat::HeSu), signal, members), observed(he));
    }
}

#[test]
fn a_format_no_run_showed_gives_no_evidence() {
    let seen = [
        BbFormat::DsssCck,
        BbFormat::Ofdm,
        BbFormat::Ht,
        BbFormat::HeSu,
    ];
    // Every code of the field, those that name no format among them.
    let mut untold = 0;
    for header in headers() {
        let format = WifiRxControlPrefix::new(&header)
            .bb_format()
            .bb_format_variant();
        if format.is_some_and(|format| seen.contains(&format)) {
            continue;
        }
        untold += 1;
        assert_eq!(aggregation(&header), RxEvidence::Unavailable);
        assert_eq!(
            carried(format, aggregate(), Members::Sole),
            RxEvidence::Unavailable
        );
    }
    assert_eq!(untold, 12 * 16);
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
    let he = headers()
        .find(|header| {
            WifiRxControlPrefix::new(header)
                .bb_format()
                .bb_format_variant()
                == Some(BbFormat::HeSu)
        })
        .unwrap();
    let mut told = [0_usize; 2];
    for other in headers() {
        let header: [u8; WifiRxControlPrefix::SIZE] = core::array::from_fn(|at| he[at] | other[at]);
        let prefix = WifiRxControlPrefix::new(&header);
        if prefix.bb_format().bb_format_variant() != Some(BbFormat::HeSu) {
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
    // IEEE Std 802.11-2020, 19.3.9.4.3: bit 3 of HT-SIG2, after HT-SIG1's 24.
    const AGGREGATION: u32 = 1 << 27;
    let ht = headers()
        .find(|header| {
            WifiRxControlPrefix::new(header)
                .bb_format()
                .bb_format_variant()
                == Some(BbFormat::Ht)
        })
        .unwrap();
    let mut told = [0_usize; 2];
    for other in headers() {
        let header: [u8; WifiRxControlPrefix::SIZE] = core::array::from_fn(|at| ht[at] | other[at]);
        let prefix = WifiRxControlPrefix::new(&header);
        if prefix.bb_format().bb_format_variant() != Some(BbFormat::Ht) {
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

/// A receive header as the MAC writes it with nothing optional: the tail's two lengths and its state.
fn header(signal: u16, dump: u16, state: u8) -> [u8; HEADER] {
    let mut header = [0; HEADER];
    let tail = header.last_chunk_mut::<8>().unwrap();
    let ([s0, s1], [d0, d1]) = (signal.to_le_bytes(), dump.to_le_bytes());
    *tail = [s0, s1, d0, d1, state, 0, 0, 0];
    header
}

/// The headers and the ring's lengths that the runs captured
/// (`HW_RX_LENGTHS_OF_A_FRAME_20261224`), each with the frame that was in the buffer.
#[test]
fn each_frame_that_was_captured_has_its_exact_length_and_its_mic_s_end() {
    for (signal, dump, written, octets, mic) in [
        (32, 36, 28, 28, Mic::AsSent),
        (48, 52, 44, 44, Mic::AsSent),
        (704, 708, 700, 700, Mic::AsSent),
        (1_504, 1_508, 1_500, 1_500, Mic::AsSent),
        (1_538, 1_542, 1_536, 1_534, Mic::AsSent),
        (48, 44, 36, 36, Mic::Checked),
        (46, 42, 36, 34, Mic::Checked),
        (84, 80, 72, 72, Mic::Checked),
    ] {
        let header = header(signal, dump, 0);
        let told = frame(&header, FrameBytes::new(written)).unwrap();
        assert_eq!(
            (told.octets.get(), told.mic),
            (octets, mic),
            "{signal} {dump}"
        );
    }
}

/// Of all pairs of the two lengths around a frame of 34 octets, those alone are taken that leave no
/// octet unaccounted: as sent, or eight fewer.
#[test]
fn lengths_that_do_not_agree_are_refused() {
    let written = FrameBytes::new(36);
    let mut taken = Vec::new();
    for signal in 0..200 {
        for dump in 0..200 {
            match frame(&header(signal, dump, 0), written) {
                Ok(Frame { octets, mic, .. }) => {
                    let octets = octets.get();
                    assert_eq!(usize::from(dump), octets + 8);
                    let cut = if mic == Mic::Checked { 8 } else { 0 };
                    assert_eq!(usize::from(signal), octets + cut + 4);
                    taken.push(octets);
                }
                Err(refused) => assert_eq!(refused, Unvouched::Length),
            }
        }
    }
    taken.sort_unstable();
    // The lengths that round up to 36, each twice.
    assert_eq!(taken, [33, 33, 34, 34, 35, 35, 36, 36]);
}

/// A state of either end that is not success, and optional octets, which make the tail lie
/// elsewhere, are refused before any length is believed.
#[test]
fn a_failed_reception_and_optional_octets_are_refused() {
    let written = FrameBytes::new(28);
    let good = header(32, 36, 0);
    assert!(frame(&good, written).is_ok());
    for state in 1..=u8::MAX {
        assert_eq!(
            frame(&header(32, 36, state), written),
            Err(Unvouched::State(state))
        );
    }
    let mut told = [0_usize; 2];
    for (at, value) in
        (0..WifiRxControlPrefix::SIZE).flat_map(|at| (1..=u8::MAX).map(move |value| (at, value)))
    {
        let mut header = good;
        header[at] = value;
        let prefix = WifiRxControlPrefix::new(header.first_chunk().unwrap());
        let optional = prefix.channel_estimate().length() != 0 || prefix.he_sig_b().present();
        let state = prefix.rxend_state().value();
        let expected = if optional {
            told[0] += 1;
            Err(Unvouched::Optional)
        } else if state != 0 {
            told[1] += 1;
            Err(Unvouched::State(state))
        } else {
            Ok((28, Mic::AsSent))
        };
        let told = frame(&header, written).map(|told| (told.octets.get(), told.mic));
        assert_eq!(told, expected, "{at} {value}");
    }
    assert!(told.iter().all(|&count| count != 0), "{told:?}");
}

/// Of each header that the port vouches for: the level it says, the floor it came over, and the one
/// less the other, for every level there is.
#[test]
fn a_frame_has_its_level_the_noise_and_the_one_over_the_other() {
    let channel = Channel::ghz2_4(1, ChannelWidth::Mhz20).unwrap();
    let mut levels = BTreeSet::new();
    for prefix in headers() {
        let mut header = header(32, 36, 0);
        *header.first_chunk_mut().unwrap() = prefix;
        let Ok(told) = frame(&header, FrameBytes::new(28)) else {
            continue;
        };
        let level = WifiRxControlPrefix::new(&prefix)
            .rssi()
            .value()
            .cast_signed();
        for noise in [-96, -89] {
            let meta = told.meta(channel, Dbm::new(noise));
            assert_eq!(
                meta.common().rssi_dbm,
                RxEvidence::HardwareObserved(Dbm::new(level))
            );
            assert_eq!(
                meta.common().noise_floor_dbm,
                RxEvidence::HardwareObserved(Dbm::new(noise))
            );
            assert_eq!(meta.link_metric().db(), level.wrapping_sub(noise));
        }
        levels.insert(level);
    }
    assert_eq!(levels.len(), 256);
}
