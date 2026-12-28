//! The count of a capture, one row a transmitter.

use std::{collections::BTreeMap, time::Duration};

use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_wire::{
    frame::{AddressFields, ControlSubtype, FrameType, MacHeader, QosAckPolicy, Retry},
    phy::PhyRate,
    qos::Tid,
    sequence::SequenceNumber,
};
use serde::Serialize;

use crate::{
    block_ack::BlockAck,
    pcap::{Records, Refusal},
    radiotap::{self, Fcs},
    sequence::{Acknowledged, Answer, Flow, Frame, Place},
};

/// The octets of an FCS.
const FCS: u32 = 4;

/// The longest that an Ack comes after what it answers was given up by the radio: the longest
/// PPDU of an MPDU, since a listener may give a frame the time of its start.
///
/// SOURCE: IEEE Std 802.11-2024, Table 9-34 (the maximum duration of a PPDU, 5.484 ms), and
/// 10.3.2.11 (the Ack one SIFS behind it).
const ANSWERED_WITHIN: Duration = Duration::from_millis(6);

/// The least time between the ends of two frames of one transmitter that are not in one A-MPDU,
/// beside the later one's own: a SIFS at 2.4 GHz and the preamble of an HT-mixed PPDU of one
/// stream. Inside an A-MPDU the spacing that a receiver may ask for is 16 us at most.
///
/// SOURCE: IEEE Std 802.11-2024, Table 19-25 (aSIFSTime 10 us at 2.4 GHz), 19.3.2, Figure 19-1
/// (the preamble's fields, 36 us with one HT-LTF) and Table 9-225 (Minimum MPDU Start Spacing).
const APART: Duration = Duration::from_micros(46);

/// A transmitter that has a row of its own.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Station {
    pub name: String,
    pub address: IndividualAddress,
}

/// What was heard of a transmitter's data frames. A frame is an MPDU that carries an MSDU, or a
/// part or a pack of them.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Row {
    /// The frames, each once by its sequence number.
    pub frames: u64,
    /// The times that a frame was heard again.
    pub retries: u64,
    /// The frames among them that were acknowledged, by an Ack or by a bit of a BlockAck.
    pub acknowledged: u64,
    /// The frames that were acknowledged and never heard: what the listener's radio missed. An
    /// Ack names no frame, so one of these may have been for a frame that carries no data.
    pub unheard: u64,
    /// The A-MPDUs, and the most frames heard of one.
    pub aggregates: u64,
    pub longest: u64,
    /// The frames at each rate, the retries too, the slowest rate first.
    pub rates: Vec<Count<Rate>>,
    /// The frames of each length on the air, the FCS among it, the retries too.
    pub lengths: Vec<Count<u32>>,
    /// The first and the last frame, since the epoch of the listener's clock.
    pub first: Option<Duration>,
    pub last: Option<Duration>,
}

/// The rate of a frame's PPDU; none where the capture does not tell it. Its text names it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rate(pub Option<PhyRate>);

impl std::fmt::Display for Rate {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            None => write!(formatter, "an unknown rate"),
            Some(PhyRate::Legacy(rate)) => {
                let kbps = rate.data_rate().kbps();
                write!(formatter, "{}.{} Mb/s", kbps / 1_000, kbps % 1_000 / 100)
            }
            Some(PhyRate::Ht(rate)) => write!(
                formatter,
                "HT{} MCS {} {} ns",
                rate.bandwidth().width().mhz(),
                rate.mcs().index(),
                if rate.short_gi() { 400 } else { 800 }
            ),
            Some(PhyRate::He(rate)) => write!(
                formatter,
                "HE{} MCS {} x{} {} ns",
                rate.bandwidth().width().mhz(),
                rate.mcs().index(),
                rate.spatial_streams().count(),
                rate.gi_ltf().guard_interval().get()
            ),
        }
    }
}

impl Serialize for Rate {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

/// So many frames of one kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct Count<T> {
    pub of: T,
    pub frames: u64,
}

/// The count of a capture.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Table {
    /// The stations asked for, in the order they were given.
    pub stations: Vec<(String, Row)>,
    /// Every other transmitter together.
    pub others: Row,
    /// The records of the capture.
    pub records: u64,
    /// The records whose FCS did not match, which count nowhere else.
    pub damaged: u64,
    /// The records that hold no frame this reads: a cut header, another version of the
    /// protocol, an extension frame.
    pub unread: u64,
    /// The BlockAcks of another variant than the Compressed one: what they acknowledge is not
    /// known, so `unheard` lacks it.
    pub unread_answers: u64,
}

/// When the capture surely listened, by the listener's clock.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Listened {
    pub from: Duration,
    pub until: Duration,
}

/// A station's frames touch an end of the capture: there may have been more of them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Touch {
    pub station: String,
    pub end: End,
}

/// An end of a capture.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum End {
    Beginning,
    End,
}

impl std::fmt::Display for Touch {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { station, end } = self;
        match end {
            End::Beginning => write!(
                formatter,
                "{station} was heard before the capture surely listened"
            ),
            End::End => write!(
                formatter,
                "{station} was heard after the capture was asked to stop"
            ),
        }
    }
}

impl Table {
    /// The row of the station `name`.
    pub fn station(&self, name: &str) -> Option<&Row> {
        self.stations
            .iter()
            .find_map(|(station, row)| (station == name).then_some(row))
    }

    /// Whether every frame of the stations lies inside what the capture surely listened to.
    ///
    /// # Errors
    /// The first station whose frames touch an end.
    pub fn within(&self, listened: Listened) -> Result<(), Touch> {
        for (station, row) in &self.stations {
            let end = if row.first.is_some_and(|first| first <= listened.from) {
                End::Beginning
            } else if row.last.is_some_and(|last| last >= listened.until) {
                End::End
            } else {
                continue;
            };
            return Err(Touch {
                station: station.clone(),
                end,
            });
        }
        Ok(())
    }
}

/// Whose row it is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Of {
    Station(usize),
    Others,
}

/// What a row is made of.
#[derive(Default)]
struct Counting {
    row: Row,
    /// By the rate's speed and its name, which tell one from another.
    rates: BTreeMap<(u32, String), Count<Rate>>,
    lengths: BTreeMap<u32, u64>,
    /// The A-MPDU that the last frame came in.
    aggregate: Option<Aggregate>,
}

/// An A-MPDU as far as it was heard.
#[derive(Clone, Copy)]
struct Aggregate {
    number: u32,
    /// Its last frame, by the radio's clock.
    at: Option<Duration>,
    frames: u64,
}

impl Aggregate {
    /// Whether the frame of `number` that came next `at`, so many octets at `rate`, is of it.
    fn goes_on(
        &self,
        number: u32,
        at: Option<Duration>,
        on_air: u32,
        rate: Option<PhyRate>,
    ) -> bool {
        if self.number == number {
            return true;
        }
        let (Some(last), Some(at)) = (self.at, at) else {
            return false;
        };
        let bits = u64::from(on_air).saturating_mul(8);
        let own = rate
            .and_then(|rate| {
                bits.saturating_mul(1_000_000)
                    .checked_div(rate.data_rate().kbps().into())
            })
            .map_or(Duration::ZERO, Duration::from_nanos);
        at.checked_sub(last)
            .is_some_and(|gap| gap < own.saturating_add(APART))
    }
}

/// One transmitter's numbers go by the receiver and the traffic identifier, which a frame
/// without QoS has none of (IEEE Std 802.11-2024, 10.3.2.14.2).
type Key = (Eui48, Eui48, Option<Tid>);

/// A frame that wants an Ack, until the next frame.
#[derive(Clone, Copy)]
struct Asked {
    by: Eui48,
    at: Duration,
    /// The data frame it was, where it was one.
    frame: Option<(Key, Place)>,
}

struct Judge<'a> {
    stations: &'a [Station],
    counting: Vec<Counting>,
    others: Counting,
    flows: BTreeMap<Key, Flow>,
    asked: Option<Asked>,
    table: Table,
}

/// Count the capture `file` for `stations`.
///
/// # Errors
/// The file is no whole capture of 802.11 frames with radiotap headers.
pub fn judge(file: &[u8], stations: &[Station]) -> Result<Table, Refusal> {
    let mut judge = Judge {
        stations,
        counting: stations.iter().map(|_| Counting::default()).collect(),
        others: Counting::default(),
        flows: BTreeMap::new(),
        asked: None,
        table: Table::default(),
    };
    for record in Records::new(file)? {
        let record = record?;
        judge.table.records = judge.table.records.saturating_add(1);
        judge.record(record.at, record.octets, record.length);
    }
    Ok(judge.table())
}

fn more(count: &mut u64) {
    *count = count.saturating_add(1);
}

impl Judge<'_> {
    fn of(&self, transmitter: Eui48) -> Of {
        self.stations
            .iter()
            .position(|station| station.address.get() == transmitter)
            .map_or(Of::Others, Of::Station)
    }

    fn counting(&mut self, of: Of) -> &mut Counting {
        match of {
            Of::Station(at) => match self.counting.get_mut(at) {
                Some(counting) => counting,
                None => &mut self.others,
            },
            Of::Others => &mut self.others,
        }
    }

    fn record(&mut self, at: Duration, octets: &[u8], length: u32) {
        let Some(received) = radiotap::read(octets) else {
            more(&mut self.table.unread);
            return;
        };
        if received.fcs == Fcs::Failed {
            more(&mut self.table.damaged);
            // What it was is not known, so what comes next answers nothing that is.
            self.asked = None;
            return;
        }
        let Ok(fields) = AddressFields::parse(received.frame) else {
            more(&mut self.table.unread);
            self.asked = None;
            return;
        };
        let asked = self.asked.take();
        match fields.control().kind() {
            FrameType::Data => {
                let on_air = length.saturating_sub(received.header.into());
                let on_air = match received.fcs {
                    Fcs::Absent => on_air.saturating_add(FCS),
                    Fcs::Present | Fcs::Failed => on_air,
                };
                self.data(at, &received, on_air);
            }
            FrameType::Management => {
                self.asked = fields
                    .transmitter()
                    .filter(|_| IndividualAddress::new(fields.receiver()).is_some())
                    .map(|by| Asked {
                        by,
                        at,
                        frame: None,
                    });
            }
            FrameType::Control => match fields.control().control_subtype() {
                ControlSubtype::Ack => self.ack(at, fields.receiver(), asked),
                ControlSubtype::BlockAck => self.block_ack(received.frame),
                _ => {}
            },
            FrameType::Extension => {}
        }
    }

    fn data(&mut self, at: Duration, received: &radiotap::Received<'_>, on_air: u32) {
        let Some(header) = MacHeader::decode(received.frame) else {
            more(&mut self.table.unread);
            return;
        };
        let (by, to) = (header.address2(), header.address1());
        let individual = IndividualAddress::new(to).is_some();
        // The Ack Policy of a frame inside an A-MPDU asks for a BlockAck.
        let wants_ack = individual
            && received.aggregate.is_none()
            && header
                .qos()
                .is_none_or(|qos| qos.ack_policy() == QosAckPolicy::Normal.field());
        let mut asked = Asked {
            by,
            at,
            frame: None,
        };
        if header.control().carries_msdu() {
            let key = (by, to, header.qos().map(|qos| qos.tid()));
            let retry = if header.control().retry() {
                Retry::Retransmission
            } else {
                Retry::First
            };
            let number = SequenceNumber::from_sequence_control(header.sequence_control());
            let (place, frame) = self.flows.entry(key).or_default().frame(number, retry, at);
            asked.frame = Some((key, place));
            let counting = self.counting(self.of(by));
            counting.frame(at, received, on_air, frame);
        }
        self.asked = wants_ack.then_some(asked);
    }

    fn ack(&mut self, at: Duration, to: Eui48, asked: Option<Asked>) {
        let asked =
            asked.filter(|asked| asked.by == to && at.saturating_sub(asked.at) <= ANSWERED_WITHIN);
        let answer = match asked {
            None => Answer::Unheard,
            // A frame that carries no data has no row.
            Some(Asked { frame: None, .. }) => return,
            Some(Asked {
                frame: Some((key, place)),
                ..
            }) => match self.flows.get_mut(&key) {
                Some(flow) => flow.acknowledge(place),
                None => return,
            },
        };
        self.counting(self.of(to)).answered(answer);
    }

    fn block_ack(&mut self, frame: &[u8]) {
        let Some(block_ack) = BlockAck::read(frame) else {
            more(&mut self.table.unread_answers);
            return;
        };
        let key = (
            block_ack.originator,
            block_ack.recipient,
            Some(block_ack.tid),
        );
        let of = self.of(block_ack.originator);
        // What comes behind the answer is of another A-MPDU.
        self.counting(of).aggregate = None;
        for number in block_ack.acknowledged() {
            let answer = self.flows.entry(key).or_default().answer(number);
            self.counting(of).answered(answer);
        }
    }

    fn table(self) -> Table {
        let Self {
            stations,
            counting,
            others,
            mut table,
            ..
        } = self;
        table.stations = stations
            .iter()
            .map(|station| station.name.clone())
            .zip(counting.into_iter().map(Counting::row))
            .collect();
        table.others = others.row();
        table
    }
}

impl Counting {
    fn frame(
        &mut self,
        at: Duration,
        received: &radiotap::Received<'_>,
        on_air: u32,
        frame: Frame,
    ) {
        match frame {
            Frame::First(acknowledged) => {
                more(&mut self.row.frames);
                if acknowledged == Acknowledged::Yes {
                    // It was told as unheard, and is heard now.
                    self.row.unheard = self.row.unheard.saturating_sub(1);
                    more(&mut self.row.acknowledged);
                }
            }
            Frame::Again => more(&mut self.row.retries),
        }
        let rate = Rate(received.rate);
        let speed = received.rate.map_or(0, |rate| rate.data_rate().kbps());
        let at_rate = self
            .rates
            .entry((speed, rate.to_string()))
            .or_insert(Count {
                of: rate,
                frames: 0,
            });
        more(&mut at_rate.frames);
        more(self.lengths.entry(on_air).or_default());
        self.row.first = self.row.first.or(Some(at));
        self.row.last = Some(at);
        self.aggregate = received.aggregate.map(|number| {
            let before = self
                .aggregate
                .filter(|last| last.goes_on(number, received.at, on_air, received.rate));
            if before.is_none() {
                more(&mut self.row.aggregates);
            }
            Aggregate {
                number,
                at: received.at,
                frames: before.map_or(1, |last| last.frames.saturating_add(1)),
            }
        });
        if let Some(Aggregate { frames, .. }) = self.aggregate {
            self.row.longest = self.row.longest.max(frames);
        }
    }

    fn answered(&mut self, answer: Answer) {
        match answer {
            Answer::Heard => more(&mut self.row.acknowledged),
            Answer::Unheard => more(&mut self.row.unheard),
            Answer::Again => {}
        }
    }

    fn row(self) -> Row {
        let Self {
            mut row,
            rates,
            lengths,
            ..
        } = self;
        row.rates = rates.into_values().collect();
        row.lengths = lengths
            .into_iter()
            .map(|(of, frames)| Count { of, frames })
            .collect();
        row
    }
}

impl std::fmt::Display for Table {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(
            formatter,
            "{:<16} {:>8} {:>8} {:>8} {:>8} {:>8} {:>8} {:>9}",
            "transmitter", "frames", "retries", "acked", "unheard", "ampdus", "longest", "seconds"
        )?;
        let others = ("(others)".to_owned(), self.others.clone());
        for (name, row) in self.stations.iter().chain([&others]) {
            let spanned = match (row.first, row.last) {
                (Some(first), Some(last)) => last.saturating_sub(first).as_secs_f64(),
                _ => 0.0,
            };
            writeln!(
                formatter,
                "{name:<16} {:>8} {:>8} {:>8} {:>8} {:>8} {:>8} {spanned:>9.3}",
                row.frames, row.retries, row.acknowledged, row.unheard, row.aggregates, row.longest
            )?;
            for Count { of, frames } in &row.rates {
                writeln!(formatter, "  {frames:>8} at {of}")?;
            }
            for Count { of, frames } in &row.lengths {
                writeln!(formatter, "  {frames:>8} of {of} octets")?;
            }
        }
        write!(
            formatter,
            "{} records, {} with a wrong FCS, {} unread, {} BlockAcks of another variant",
            self.records, self.damaged, self.unread, self.unread_answers
        )
    }
}
