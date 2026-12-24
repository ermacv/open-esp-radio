//! Streams that a third radio hears: the stand's router in monitor mode beside the pair, and
//! what it heard of the sender against what the sender and the receiver count.
//!
//! A count of the air refutes a board only where the capture is whole. So the two answers are
//! apart: what the ear missed leaves the case incomplete, and what it heard and the boards do
//! not say fails it.

use std::time::Duration;

use oer_hil_host_air::{Listened, Station, Table, judge};
use oer_hil_host_harness::{Cx, Failure, Need, Operation};
use oer_hil_services_radio_pair::{AmpduAir, Guard, HtAir, StreamPpdu, Width};
use oer_lab_records::{
    claims::spectrum::{self, Emits, Spectrum},
    readiness::ROUTER,
    router::{CAPTURE_OCTETS, CaptureReport, CaptureWidth, RouterOperation},
};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_wire::{
    channel::{ChannelWidth, Ghz2_4Channel},
    phy::{HtGuardInterval, HtMcs, HtRate, PhyRate, PpduBandwidth},
};

use crate::first_frame::stop_receiver;
use crate::stream::{self, Ran, Row};
use crate::{RECEIVER, SENDER};

/// How long the router may take to listen: its commands go over SSH, a wait of ten seconds
/// among them (`oer-lab-router`, `monitor`).
const READY: Duration = Duration::from_secs(30);
/// How long it may take to end: a second and a half more, two waits of ten seconds, and the
/// commands that take its interface down.
const END: Duration = Duration::from_secs(40);
/// The octets of a stream's MPDU beside its payload: a QoS header of 26, LLC/SNAP's 8 and the
/// FCS.
const BESIDE_PAYLOAD: u32 = 26 + 8 + 4;

/// The pair's channel, by the images' own (`esp32s31-case-c-sender`, `radio.rs`): 13, and with
/// `ht40` 9 with 13 above.
const ON_13: Ghz2_4Channel = match Ghz2_4Channel::new(13, ChannelWidth::Mhz20) {
    Ok(channel) => channel,
    Err(_) => panic!("channel 13 is one of 2.4 GHz"),
};
const ON_9_AND_13: Ghz2_4Channel = match Ghz2_4Channel::new(9, ChannelWidth::Mhz40Above) {
    Ok(channel) => channel,
    Err(_) => panic!("channel 9 with 13 above it is one of 2.4 GHz"),
};

/// What the cases of either build lease: the router, whose one radio listens for the pair
/// alone, and the pair's channel, by which the service lets it listen there.
pub(crate) const NEEDS: [Need; 2] = needs(ON_13);
pub(crate) const NEEDS_HT40: [Need; 2] = needs(ON_9_AND_13);

const fn needs(channel: Ghz2_4Channel) -> [Need; 2] {
    [
        Need::Exclusive(ROUTER),
        Need::Air(Spectrum::wifi(
            channel,
            spectrum::Need::Strict,
            Emits::Normal,
        )),
    ]
}

/// `stream-short`'s streams, at 20 MHz.
pub(crate) fn short(cx: &mut Cx<'_>) -> Result<(), Failure> {
    streams(cx, "heard-short", ON_13, &stream::SHORT)
}

/// `stream-short-ht40`'s. The answers go at 20 MHz in the primary channel, which is the ear's
/// too.
pub(crate) fn short_ht40(cx: &mut Cx<'_>) -> Result<(), Failure> {
    streams(cx, "heard-short-ht40", ON_9_AND_13, &stream::SHORT_HT40)
}

/// The boards brought up, then the ear, then `rows`: nothing that counts is sent before the
/// capture listens, nor after it is asked to stop.
fn streams(
    cx: &mut Cx<'_>,
    case: &str,
    channel: Ghz2_4Channel,
    rows: &[Row],
) -> Result<(), Failure> {
    let stations = stream::brought_up(cx)?;
    let listening = cx.operate(
        "air.pcap",
        Operation::Router {
            request: RouterOperation::MonitorCapture {
                channel: channel.primary(),
                width: match channel.width() {
                    ChannelWidth::Mhz20 => CaptureWidth::Ht20,
                    ChannelWidth::Mhz40Above => CaptureWidth::Ht40Above,
                    ChannelWidth::Mhz40Below => CaptureWidth::Ht40Below,
                },
                octets: CAPTURE_OCTETS,
            },
        },
    )?;
    listening.ready(READY)?;
    let (ran, mut failed) = stream::each(cx, case, rows)?;
    let given = listening.end(END)?;
    stop_receiver(cx)?;
    let report = serde_json::from_value::<CaptureReport>(given.result)
        .map_err(|error| Failure::Incomplete(format!("the capture's report: {error}")))?;
    let octets = std::fs::read(&given.file)
        .map_err(|error| Failure::Incomplete(format!("{}: {error}", given.file.display())))?;
    let stations = [(SENDER, stations.sender), (RECEIVER, stations.receiver)]
        .into_iter()
        .map(|(name, address)| {
            Some(Station {
                name: name.to_owned(),
                address: IndividualAddress::new(Eui48::new(address))?,
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| Failure::Fail("a board's address is no individual one".to_owned()))?;
    let table = judge(&octets, &stations)
        .map_err(|error| Failure::Incomplete(format!("the capture: {error}")))?;
    println!("{table}");
    let boards = Boards::of(&ran);
    cx.measure(
        "air",
        serde_json::json!({ "heard": table, "boards": boards }),
    );
    failed.extend(against(&table, &boards, rows));
    // A stream's own verdict needs no ear.
    if !failed.is_empty() {
        return Err(Failure::Fail(failed.join("; ")));
    }
    match missed(&table, &report, &boards) {
        None => Ok(()),
        Some(missed) => Err(Failure::Incomplete(format!("the ear: {missed}"))),
    }
}

/// What the boards count of the streams, all of them together.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
struct Boards {
    /// The sender's: the frames laid, and those an answer acknowledged.
    laid: u64,
    acknowledged: u64,
    /// The receiver's: the frames it gave, those that came again too.
    given: u64,
}

impl Boards {
    fn of(ran: &[Ran]) -> Self {
        ran.iter()
            .fold(Self::default(), |all, (sent, received)| Self {
                laid: all.laid.saturating_add(sent.tally.laid.into()),
                acknowledged: all
                    .acknowledged
                    .saturating_add(sent.tally.acknowledged.into()),
                given: all.given.saturating_add(received.stream.frames.into()),
            })
    }
}

/// The rate on the air of a stream of HT aggregates; none for a stream of another kind.
fn rate(row: &Row) -> Option<PhyRate> {
    let StreamPpdu::Aggregates {
        rate: AmpduAir::Ht(HtAir { mcs, guard, width }),
        ..
    } = row.stream.ppdu
    else {
        return None;
    };
    HtRate::new(
        HtMcs::new(mcs)?,
        match width {
            Width::Mhz20 => PpduBandwidth::Mhz20,
            Width::Mhz40 => PpduBandwidth::Mhz40,
        },
        match guard {
            Guard::Long => HtGuardInterval::Normal,
            Guard::Short => HtGuardInterval::Short,
        },
    )
    .map(PhyRate::Ht)
}

/// What was heard of the sender and the boards do not say: a frame more than were laid, a rate
/// or a length that no stream asked for.
fn against(table: &Table, boards: &Boards, rows: &[Row]) -> Vec<String> {
    let Some(sender) = table.station(SENDER) else {
        return vec!["the table has no row of the sender".to_owned()];
    };
    let mut failed = Vec::new();
    if sender.frames > boards.laid {
        failed.push(format!(
            "{} frames of the sender on the air, {} laid",
            sender.frames, boards.laid
        ));
    }
    for heard in &sender.rates {
        if heard.of.0.is_none() || !rows.iter().any(|row| rate(row) == heard.of.0) {
            failed.push(format!(
                "{} frames on the air at {}",
                heard.frames, heard.of
            ));
        }
    }
    for heard in &sender.lengths {
        if !rows
            .iter()
            .any(|row| u32::from(row.stream.length).saturating_add(BESIDE_PAYLOAD) == heard.of)
        {
            failed.push(format!(
                "{} frames of {} octets on the air",
                heard.frames, heard.of
            ));
        }
    }
    failed
}

/// What the capture lacks: without it no count of the air stands beside a board's.
fn missed(table: &Table, report: &CaptureReport, boards: &Boards) -> Option<String> {
    let Some(sender) = table.station(SENDER) else {
        return Some("no row of the sender".to_owned());
    };
    let counts = report.counts;
    if counts.dropped != 0 {
        return Some(format!("the router's kernel dropped {}", counts.dropped));
    }
    if table.records != counts.captured {
        return Some(format!(
            "{} frames in the file of {} captured",
            table.records, counts.captured
        ));
    }
    if let Err(touch) = table.within(Listened {
        from: report.listened.from,
        until: report.listened.until,
    }) {
        return Some(touch.to_string());
    }
    if sender.unheard != 0 {
        return Some(format!(
            "{} frames were acknowledged and not heard",
            sender.unheard
        ));
    }
    if sender.frames < boards.acknowledged {
        return Some(format!(
            "it heard {} frames of the {} that were acknowledged",
            sender.frames, boards.acknowledged
        ));
    }
    (sender.acknowledged < boards.acknowledged).then(|| {
        format!(
            "it heard answers for {} frames of the {} that were acknowledged",
            sender.acknowledged, boards.acknowledged
        )
    })
}

#[cfg(test)]
mod tests {
    use oer_hil_host_air::{Count, Rate, Row as Heard};
    use oer_lab_records::router::{CaptureCounts, CaptureListened};

    use super::*;

    const BOARDS: Boards = Boards {
        laid: 480,
        acknowledged: 480,
        given: 482,
    };

    fn heard() -> Heard {
        Heard {
            frames: 480,
            retries: 2,
            acknowledged: 480,
            rates: [rate(&stream::SHORT[0]), rate(&stream::SHORT[1])]
                .map(|rate| Count {
                    of: Rate(rate),
                    frames: 241,
                })
                .into(),
            lengths: vec![Count {
                of: 39,
                frames: 482,
            }],
            first: Some(Duration::from_secs(101)),
            last: Some(Duration::from_secs(104)),
            ..Heard::default()
        }
    }

    fn table(sender: Heard) -> Table {
        Table {
            stations: vec![(SENDER.to_owned(), sender)],
            records: 600,
            ..Table::default()
        }
    }

    fn report() -> CaptureReport {
        CaptureReport {
            interface: "oercap0".to_owned(),
            channel: 13,
            width: CaptureWidth::Ht20,
            centre_mhz: 2472,
            octets: CAPTURE_OCTETS,
            listened: CaptureListened {
                from: Duration::from_secs(100),
                until: Duration::from_secs(105),
            },
            went_on_ms: 1_500,
            bytes: 0,
            counts: CaptureCounts {
                captured: 600,
                received: 600,
                dropped: 0,
            },
            exit: String::new(),
            diagnostics: String::new(),
        }
    }

    #[test]
    fn a_whole_capture_that_agrees_with_the_boards_passes() {
        let table = table(heard());
        assert_eq!(against(&table, &BOARDS, &stream::SHORT), [""; 0]);
        assert_eq!(missed(&table, &report(), &BOARDS), None);
    }

    #[test]
    fn what_the_boards_do_not_say_fails() {
        let one = |sender: Heard, reason: &str| {
            let failed = against(&table(sender), &BOARDS, &stream::SHORT);
            assert_eq!(failed.len(), 1, "{failed:?}");
            assert!(failed[0].contains(reason), "{failed:?}");
        };
        one(
            Heard {
                frames: 481,
                ..heard()
            },
            "481 frames of the sender on the air, 480 laid",
        );
        // The streams of 40 MHz are of another case.
        for of in [Rate(rate(&stream::SHORT_HT40[0])), Rate(None)] {
            one(
                Heard {
                    rates: vec![Count { of, frames: 3 }],
                    ..heard()
                },
                "3 frames on the air at",
            );
        }
        one(
            Heard {
                lengths: vec![Count { of: 40, frames: 1 }],
                ..heard()
            },
            "1 frames of 40 octets",
        );
    }

    #[test]
    fn a_capture_that_lacks_something_is_no_evidence() {
        let lacks = |sender: Heard, report: CaptureReport, reason: &str| {
            let missed = missed(&table(sender), &report, &BOARDS).unwrap();
            assert!(missed.contains(reason), "{missed}");
        };
        let counts = |captured, dropped| CaptureReport {
            counts: CaptureCounts {
                captured,
                received: captured,
                dropped,
            },
            ..report()
        };
        lacks(heard(), counts(600, 1), "kernel dropped 1");
        lacks(heard(), counts(601, 0), "600 frames in the file of 601");
        for (first, last, end) in [(99, 104, "before"), (101, 105, "after")] {
            lacks(
                Heard {
                    first: Some(Duration::from_secs(first)),
                    last: Some(Duration::from_secs(last)),
                    ..heard()
                },
                report(),
                end,
            );
        }
        lacks(
            Heard {
                unheard: 1,
                ..heard()
            },
            report(),
            "1 frames were acknowledged and not heard",
        );
        lacks(
            Heard {
                frames: 479,
                ..heard()
            },
            report(),
            "heard 479 frames of the 480",
        );
        lacks(
            Heard {
                acknowledged: 479,
                ..heard()
            },
            report(),
            "answers for 479 frames of the 480",
        );
    }
}
