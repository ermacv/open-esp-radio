extern crate std;

use std::vec::Vec;

use super::*;
use crate::channel::ChannelWidth;

const NOW: TsfInstant = TsfInstant::from_micros(1_000);

/// One Measurement Request element: its token, mode, type, channel and time.
fn asked(token: u8, mode: u8, of: u8, channel: u8, begins: u64) -> Vec<u8> {
    let mut element = std::vec![38, 14, token, mode, of, channel];
    element.extend_from_slice(&begins.to_le_bytes());
    element.extend_from_slice(&[10, 0]);
    element
}

fn hears(
    reports: &mut MeasurementReports,
    dialog: u8,
    elements: &[Vec<u8>],
    now: Option<TsfInstant>,
) {
    let mut body = std::vec![0, 0, dialog];
    body.extend(elements.iter().flatten());
    let Some(SpectrumRequest::Measure(token, requests)) = SpectrumRequest::parse(&body) else {
        panic!("it asks for measurements");
    };
    reports.asked((token, requests), now, |channel| channel <= 13);
}

/// The bodies of the frames that go until nothing is owed.
fn go(reports: &mut MeasurementReports) -> Vec<Vec<u8>> {
    let mut frames = Vec::new();
    loop {
        let mut output = [0xff; MEASUREMENT_REPORTS_CAPACITY];
        let Some((body, these)) = reports.encode(&mut output) else {
            assert!(!reports.is_owed());
            return frames;
        };
        frames.push(body.to_vec());
        assert!(reports.is_owed(), "until it goes");
        reports.goes(these);
    }
}

fn answers(elements: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut reports = MeasurementReports::NONE;
    hears(&mut reports, 9, elements, Some(NOW));
    go(&mut reports)
}

fn unmeasured(number: u8) -> Vec<u8> {
    std::vec![39, 15, number, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x10]
}

/// A Basic one of a channel that the station can use is not measured, whenever it is to begin; one that should have begun is late;
/// of a channel that it cannot use, and the two that are not obligatory, it is not capable.
#[test]
fn each_measurement_has_its_answer() {
    let not = |number, mode, of| std::vec![39, 3, number, mode, of];
    for (request, expected) in [
        (asked(1, 0, 0, 6, 0), unmeasured(1)),
        (asked(2, 0, 0, 6, 1_000), unmeasured(2)),
        (asked(3, 0, 0, 6, 999), not(3, 1, 0)),
        (asked(4, 0, 0, 14, 0), not(4, 2, 0)),
        (asked(5, 0, 1, 6, 0), not(5, 2, 1)),
        (asked(255, 0, 2, 6, 999), not(255, 2, 2)),
    ] {
        let mut body = std::vec![0, 1, 9];
        body.extend_from_slice(&expected);
        assert_eq!(answers(&[request]), [body]);
    }
    let both = answers(&[asked(5, 0, 1, 6, 0), asked(1, 0, 0, 6, 0)]);
    assert_eq!(
        both,
        [[&[0, 1, 9][..], &unmeasured(1), &not(5, 2, 1)].concat()]
    );
    // Nobody knows the network's time yet.
    let mut reports = MeasurementReports::NONE;
    hears(&mut reports, 9, &[asked(1, 0, 0, 6, 1)], None);
    assert_eq!(
        go(&mut reports),
        [[&[0, 1, 9][..], &unmeasured(1)].concat()]
    );
}

#[test]
fn what_asks_for_no_measurement_has_no_answer() {
    let nothing: [Vec<u8>; 0] = [];
    for elements in [
        &nothing[..],
        // It turns requests and reports on.
        &[asked(1, 0x0e, 0, 6, 0)],
        // A radio measurement goes in another frame.
        &[asked(1, 0, 5, 6, 0)],
        &[asked(0, 0, 0, 6, 0)],
        // Its channel, its time and its length are not whole.
        &[std::vec![38, 3, 8, 0, 0]],
        &[std::vec![38, 13, 1, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0, 0, 10]],
        &[std::vec![39, 14, 1, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0, 0, 10, 0]],
    ] {
        assert_eq!(answers(elements), nothing, "{elements:?}");
    }
}

/// Every number that a frame can give is answered once, whatever lies between them, over as many frames as it takes.
#[test]
fn every_measurement_of_the_longest_request_is_answered() {
    let mut elements = Vec::new();
    for number in (1..=255).rev() {
        elements.push(std::vec![38, 3, number, 0, 0]);
        elements.push(asked(number, 0, 0, 6, 0));
    }
    let frames = answers(&elements);
    assert_eq!(frames.len(), 255_usize.div_ceil(REPORTS_A_FRAME));
    let whole: Vec<u8> = frames
        .iter()
        .flat_map(|frame| {
            assert_eq!(frame[..3], [0, 1, 9]);
            frame[3..].to_vec()
        })
        .collect();
    let expected: Vec<u8> = (1..=255).flat_map(unmeasured).collect();
    assert_eq!(whole, expected);
}

/// A request that comes while answers are owed takes the place of the one before, and one that asks for nothing ends them: what is
/// owed does not grow by what comes.
#[test]
fn the_last_request_is_the_one_that_is_answered() {
    let mut reports = MeasurementReports::NONE;
    let many: Vec<_> = (1..=40).map(|number| asked(number, 0, 0, 6, 0)).collect();
    hears(&mut reports, 1, &many, None);
    let mut output = [0; MEASUREMENT_REPORTS_CAPACITY];
    let (_, these) = reports.encode(&mut output).unwrap();
    reports.goes(these);
    for dialog in 2..=200 {
        hears(&mut reports, dialog, &[asked(7, 0, 0, 6, 0)], None);
    }
    assert_eq!(
        go(&mut reports),
        [[&[0, 1, 200][..], &unmeasured(7)].concat()]
    );
    hears(&mut reports, 1, &many, None);
    hears(&mut reports, 2, &[], None);
    assert!(!reports.is_owed());
}

#[test]
fn a_rate_has_its_least_signal() {
    use crate::phy::{HtGuardInterval, HtMcs, HtRate};
    let ht = |mcs, bandwidth| {
        let mcs = HtMcs::new(mcs).unwrap();
        least_signal(PhyRate::Ht(
            HtRate::new(mcs, bandwidth, HtGuardInterval::Normal).unwrap(),
        ))
    };
    assert_eq!(
        least_signal(PhyRate::Legacy(LegacyRate::Dsss1M)),
        Dbm::new(-80)
    );
    assert_eq!(
        least_signal(PhyRate::Legacy(LegacyRate::Ofdm24M)),
        Dbm::new(-74)
    );
    assert_eq!(ht(7, PpduBandwidth::Mhz20), Dbm::new(-64));
    assert_eq!(ht(0, PpduBandwidth::Mhz40), Dbm::new(-79));
}

#[test]
fn a_request_for_the_power_is_answered_by_its_token() {
    let Some(SpectrumRequest::Power(token)) = SpectrumRequest::parse(&[0, 2, 7, 34, 0]) else {
        panic!("it asks for the power");
    };
    let margin = LinkMargin::of(Dbm::new(-60), Dbm::new(-82));
    assert_eq!(
        tpc_report(token, Dbm::new(-3), margin),
        [0, 3, 7, 35, 2, 0xfd, 22]
    );
    assert_eq!(
        LinkMargin::of(Dbm::new(100), Dbm::new(-100)),
        LinkMargin(i8::MAX)
    );
    for other in [
        // Another category, another action, no token, no element.
        &[4, 2, 7, 34, 0][..],
        &[0, 3, 7, 34, 0],
        &[0, 2, 0, 34, 0],
        &[0, 2, 7],
        &[0, 2],
    ] {
        assert_eq!(SpectrumRequest::parse(other), None, "{other:?}");
    }
}

#[test]
fn channels_that_follow_one_another_are_one_group() {
    let of = |two: &[u8], five: &[u8]| {
        let two: Vec<_> = two
            .iter()
            .map(|number| Channel::ghz2_4(*number, ChannelWidth::Mhz20).unwrap())
            .collect();
        let five = five
            .iter()
            .map(|number| Channel::ghz5(*number, ChannelWidth::Mhz20).unwrap());
        let all: Vec<_> = two.into_iter().chain(five).collect();
        SupportedChannels::new(all.iter().copied())
            .as_bytes()
            .to_vec()
    };
    let whole: Vec<u8> = (1..=13).collect();
    assert_eq!(of(&whole, &[]), [36, 2, 1, 13]);
    assert_eq!(of(&[11, 1, 6, 2], &[]), [36, 6, 1, 2, 6, 1, 11, 1]);
    assert_eq!(of(&[13], &[36, 40, 44, 149]), [36, 6, 13, 1, 36, 3, 149, 1]);
    let every = SupportedChannels::new(Channel::ALL.iter().copied());
    let every = every.as_bytes();
    assert_eq!(usize::from(every[1]) + 2, every.len());
}
