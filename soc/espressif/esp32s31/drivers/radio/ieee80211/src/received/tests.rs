use std::collections::BTreeSet;
use std::vec::Vec;

use oer_protocols_ieee80211_wire::channel::ChannelWidth;
use oer_protocols_ieee80211_wire::phy::{
    Dcm, DsssPreamble, FecCoding, HeGiLtf, HeMcs, HeRate, LegacyRate, PpduBandwidth, SpatialStreams,
};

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
    // IEEE Std 802.11-2024, 19.3.9.4.3: bit 3 of HT-SIG2, after HT-SIG1's 24.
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

/// A receive header as the MAC writes it without HE-SIG-B: the tail's two lengths and its state.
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

/// A state of either end that is not success, and HE-SIG-B, which makes the tail lie elsewhere, are
/// refused before any length is believed. A length of the channel's estimate is no octet in the buffer.
#[test]
fn a_failed_reception_and_he_sig_b_are_refused_and_an_estimates_length_is_not() {
    let written = FrameBytes::new(28);
    let good = header(32, 36, 0);
    assert!(frame(&good, written).is_ok());
    for state in 1..=u8::MAX {
        assert_eq!(
            frame(&header(32, 36, state), written),
            Err(Unvouched::State(state))
        );
    }
    let mut told = [0_usize; 3];
    for (at, value) in
        (0..WifiRxControlPrefix::SIZE).flat_map(|at| (1..=u8::MAX).map(move |value| (at, value)))
    {
        let mut header = good;
        header[at] = value;
        let prefix = WifiRxControlPrefix::new(header.first_chunk().unwrap());
        let state = prefix.rxend_state().value();
        let expected = if prefix.he_sig_b().present() {
            told[0] += 1;
            Err(Unvouched::HeSigB)
        } else if state != 0 {
            told[1] += 1;
            Err(Unvouched::State(state))
        } else {
            told[2] += usize::from(prefix.channel_estimate().length() != 0);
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
            let meta = told.meta(channel, Dbm::new(noise), RxEvidence::Unavailable);
            assert_eq!(
                meta.common().rssi_dbm,
                RxEvidence::HardwareObserved(Dbm::new(level))
            );
            assert_eq!(
                meta.common().noise_floor_dbm,
                RxEvidence::HardwareObserved(Dbm::new(noise))
            );
            assert_eq!(meta.link_metric().snr().db(), level.wrapping_sub(noise));
        }
        levels.insert(level);
    }
    assert_eq!(levels.len(), 256);
}

/// `header` of a unit that the port vouches for, of `format`, with the RATE octet `code` and the two
/// words of its SIG-A.
fn of(format: BbFormat, code: u8, (first, second): (u32, u16)) -> RxEvidence<PhyRate> {
    let mut found = headers().find(|header| {
        WifiRxControlPrefix::new(header)
            .bb_format()
            .bb_format_variant()
            == Some(format)
    });
    let header = found.as_mut().unwrap();
    // Where a value lies is the layout's to say: a place is found by what is read of it.
    let mut set = |bytes: &[u8], reads: &dyn Fn(&WifiRxControlPrefix<'_>) -> bool| {
        if reads(&WifiRxControlPrefix::new(header)) {
            return;
        }
        let at = (0..=header.len() - bytes.len())
            .find(|&at| {
                let mut other = *header;
                other[at..at + bytes.len()].copy_from_slice(bytes);
                reads(&WifiRxControlPrefix::new(&other))
            })
            .unwrap();
        header[at..at + bytes.len()].copy_from_slice(bytes);
    };
    set(&[code], &|prefix| prefix.rate().rate() == code);
    set(&first.to_le_bytes(), &|prefix| {
        prefix.he_siga1().value() == first
    });
    set(&second.to_le_bytes(), &|prefix| {
        prefix.he_siga2().value() == second
    });
    rate(header)
}

/// The codes and words that the runs captured, each with the rate that was sent
/// (`HW_WIFIMAC_RX_RATE_CODES_20261225`): an HT and an HE PPDU have the code of 6 Mb/s.
#[test]
fn each_captured_header_says_the_rate_that_was_sent() {
    let legacy = |rate| RxEvidence::HardwareObserved(PhyRate::Legacy(rate));
    for (code, sent) in [
        (0, LegacyRate::Dsss1M),
        (1, LegacyRate::Dsss2M(DsssPreamble::Long)),
        (2, LegacyRate::Cck5M5(DsssPreamble::Long)),
        (3, LegacyRate::Cck11M(DsssPreamble::Long)),
    ] {
        assert_eq!(of(BbFormat::DsssCck, code, (0, 0)), legacy(sent));
    }
    assert_eq!(of(BbFormat::Ofdm, 11, (0, 0)), legacy(LegacyRate::Ofdm6M));
    let ht = HtSig::from_bytes(0x8f01_5f87_u32.to_le_bytes()).rate();
    assert_eq!(
        of(BbFormat::Ht, 11, (0x8f01_5f87, 0)),
        RxEvidence::HardwareObserved(PhyRate::Ht(ht.unwrap()))
    );
    let he = (0x0040_4027, 0x417f);
    let sent = HeRate::new(
        HeMcs::new(4).unwrap(),
        SpatialStreams::ONE,
        PpduBandwidth::Mhz20,
        HeGiLtf::Ltf2xGi1600Ns,
        FecCoding::Bcc,
        Dcm::NotUsed,
    );
    assert_eq!(
        of(BbFormat::HeSu, 11, he),
        RxEvidence::HardwareObserved(PhyRate::He(sent.unwrap()))
    );
}

/// Nothing is said by the code of 6 Mb/s that such a PPDU has, nor by a code of no rate.
#[test]
fn a_header_that_names_no_rate_of_ours_gives_no_evidence() {
    for format in [
        BbFormat::Vht,
        BbFormat::HeMu,
        BbFormat::HeErSu,
        BbFormat::HeTb,
        BbFormat::VhtMu,
    ] {
        assert_eq!(
            of(format, 11, (0x0020_4007, 0x597f)),
            RxEvidence::Unavailable
        );
    }
    // MCS 32, a reserved HE-MCS, and the code between the preambles.
    assert_eq!(of(BbFormat::Ht, 11, (32, 0)), RxEvidence::Unavailable);
    assert_eq!(
        of(BbFormat::HeSu, 11, (12 << 3, 0)),
        RxEvidence::Unavailable
    );
    assert_eq!(of(BbFormat::DsssCck, 4, (0, 0)), RxEvidence::Unavailable);
}

/// Every non-HT rate that the port sends comes back of its own code.
#[test]
fn a_code_is_the_same_rate_both_ways() {
    let mut rates = Vec::new();
    for code in 0..32 {
        let code = U32::<5>::new(code).unwrap();
        if let Some(rate) = MacLegacyRate::from_code(code) {
            assert_eq!(crate::transmit::program::legacy(of_legacy(rate)), rate);
            rates.push(of_legacy(rate));
        }
    }
    assert_eq!(rates.len(), 15);
}

/// The octets of a receive header that the MAC may write behind the unit's completion.
///
/// SOURCE: `HW_RX_HEADER_LATE_WRITE_20261118`, `HW_RX_JOINED_HEADER_WHOLE_20261224`.
pub(crate) const LATE: core::ops::Range<usize> = 48..56;

/// So a copy of the header that is taken before that write and one behind it say the same.
#[test]
fn no_octet_that_the_mac_writes_late_is_read() {
    let channel = Channel::ghz2_4(13, ChannelWidth::Mhz20).unwrap();
    let read = |header: &[u8; HEADER]| {
        let frame = frame(header, FrameBytes::new(28)).unwrap();
        let (octets, mic) = (frame.octets, frame.mic);
        (
            octets,
            mic,
            frame.began(),
            frame.meta(channel, Dbm::new(-91), RxEvidence::Unavailable),
        )
    };
    // Of every format, for each says its rate and its aggregation by fields of its own.
    let mut told = 0;
    for header in headers() {
        let mut whole = [0; HEADER];
        whole[..header.len()].copy_from_slice(&header);
        whole[header.len()..].copy_from_slice(&[32, 0, 36, 0, 0, 0, 0, 0]);
        if frame(&whole, FrameBytes::new(28)).is_err() {
            continue;
        }
        told += 1;
        let before = read(&whole);
        for late in [0x00, 0xff, 0x5a] {
            whole[LATE].fill(late);
            assert_eq!(read(&whole), before, "{late:#x}");
        }
    }
    assert!(told > 0);
}

/// The port without HE.
struct Ht;

impl oer_protocols_ieee80211_contracts_lower_mac::Ieee80211Capabilities for Ht {
    const CAPS: oer_protocols_ieee80211_contracts_lower_mac::LowerMacCapabilities = {
        let mut caps = crate::capabilities::CAPS;
        caps.formats.he = oer_portable_values_bounded::Set::EMPTY;
        caps.rates.he_max_mcs = None;
        caps
    };
}

/// A station of ours announces what this port sends and what its long place holds: it builds.
const _: oer_protocols_ieee80211_wire::station::AssociationCapabilities = {
    use oer_soc_espressif_family_radio_ieee80211_policy::station::association;
    association::<Ht, 56, { longest_in(LONG_PLACE) }>()
};
