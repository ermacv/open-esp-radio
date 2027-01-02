extern crate std;

use std::collections::BTreeSet;
use std::vec::Vec;

use oer_portable_time_values::Instant;
use oer_protocols_network_wire::tcp::SackBlock;

use super::{Fate, Flight, FlightView, How, Range, Stands, Times};
use crate::tcp::tests::{Chance, number, span};

fn at(micros: usize) -> Instant {
    Instant::from_micros(u64::try_from(micros).unwrap())
}

/// The stream octet by octet: what the records must say of it.
#[derive(Default)]
struct Reference {
    una: usize,
    /// By octet sent: when, how it stands, and whether it went before.
    octets: Vec<(usize, Stands, Times)>,
    /// Where the segments end.
    ends: BTreeSet<usize>,
}

impl Reference {
    fn segments(&self) -> Vec<(usize, usize)> {
        let mut from = self.una;
        self.ends
            .range(self.una + 1..)
            .map(|&to| (core::mem::replace(&mut from, to), to))
            .collect()
    }

    fn stands(&self, stands: Stands) -> Vec<(usize, usize)> {
        let mut all = self.segments();
        all.retain(|&(from, _)| self.octets[from].1 == stands);
        all
    }

    fn agrees(&self, flight: &FlightView) {
        let octets =
            |all: &[(usize, usize)]| span(all.iter().map(|(from, to)| to - from).sum::<usize>());
        assert_eq!(flight.first(), number(self.una));
        assert_eq!(flight.high(), number(self.octets.len()));
        assert_eq!(flight.outstanding(), span(self.octets.len() - self.una));
        assert_eq!(flight.segments(), self.segments().len());
        assert_eq!(flight.under_way(), octets(&self.stands(Stands::UnderWay)));
        let (lost, kept) = (self.stands(Stands::Lost), self.stands(Stands::Kept));
        assert_eq!(usize::from(flight.lost()), lost.len());
        assert_eq!(usize::from(flight.kept()), kept.len());
        assert_eq!(flight.kept_octets(), octets(&kept));
        let run = lost.first().map(|&(from, _)| {
            let to = (from..self.octets.len())
                .find(|&at| self.octets[at].1 != Stands::Lost)
                .unwrap_or(self.octets.len());
            range(from, to)
        });
        assert_eq!(flight.first_lost(), run);
        let last = self.segments().last().map(|&(from, to)| range(from, to));
        assert_eq!(flight.last(), last);
        for at in self.una..=self.octets.len() {
            let begins = self.segments().into_iter().find(|&(from, _)| from == at);
            let octets = begins.map(|(from, to)| span(to - from));
            assert_eq!(flight.begins_at(number(at)), octets);
        }
    }
}

fn range(from: usize, to: usize) -> Range {
    Range {
        at: number(from),
        end: number(to),
    }
}

/// Any segments sent and sent again, any acknowledgements and blocks, right
/// and wrong: the records say what became of every octet.
#[test]
fn the_records_are_the_stream() {
    let mut met = [0; 7];
    for seed in 0..400 {
        let mut chance = Chance(seed);
        let mut places = Flight::<12>::new();
        let flight = places.view_mut();
        flight.begin(number(0));
        let mut truth = Reference::default();
        for now in 1..80 {
            let high = truth.octets.len();
            match chance.below(6) {
                // Something new.
                0 | 1 if !flight.is_full() => {
                    let to = high + 1 + chance.below(9);
                    flight.goes(number(high), number(to), at(now));
                    truth
                        .octets
                        .resize(to, (now, Stands::UnderWay, Times::Once));
                    truth.ends.insert(to);
                    met[0] += 1;
                }
                // Something again, whole segments or a part, and new behind it.
                2 if high > truth.una && !flight.is_full() => {
                    let segments = truth.segments();
                    let (from, _) = segments[chance.below(segments.len())];
                    let to = from + 1 + chance.below(high + 3 - from);
                    flight.goes(number(from), number(to), at(now));
                    if to > high {
                        truth
                            .octets
                            .resize(to, (now, Stands::UnderWay, Times::Once));
                        met[1] += 1;
                    }
                    truth.ends.retain(|&end| end <= from || end >= to);
                    truth.ends.insert(to);
                    truth.octets[from..to].fill((now, Stands::UnderWay, Times::Again));
                }
                3 => {
                    let to = truth.una + chance.below(high - truth.una + 1);
                    // By place in the stream; the second is the first's rest.
                    let left = chance.below(high + 1);
                    let places = [
                        (chance.below(high + 4), chance.below(high + 4)),
                        (left, high),
                    ];
                    let places = &places[..chance.below(3)];
                    let blocks: Vec<_> = places
                        .iter()
                        .map(|&(left, right)| SackBlock {
                            left: number(left),
                            right: number(right),
                        })
                        .collect();
                    let before = truth.segments();
                    let mut expected = Vec::new();
                    let mut told = (to - truth.una, 0, 0);
                    for &(from, end) in &before {
                        let kept = truth.octets[from].1 == Stands::Kept;
                        if from < to && !kept {
                            told.1 += end.min(to) - from;
                        }
                        if end <= to && !kept {
                            expected.push((end, How::Acknowledged));
                        }
                    }
                    truth.una = to;
                    for (from, end) in truth.segments() {
                        let covers = |&(left, right): &(usize, usize)| {
                            left <= from && end <= right && right <= high
                        };
                        if truth.octets[from].1 != Stands::Kept && places.iter().any(covers) {
                            for octet in &mut truth.octets[from..end] {
                                octet.1 = Stands::Kept;
                            }
                            expected.push((end, How::Kept));
                            told.1 += end - from;
                            told.2 += end - from;
                            met[2] += 1;
                        }
                    }
                    let mut heard = Vec::new();
                    let said = flight.acknowledge(number(to), &blocks, |segment| {
                        heard.push((*segment, segment.how));
                    });
                    assert_eq!(
                        (said.acknowledged, said.delivered, said.held),
                        (span(told.0), span(told.1), span(told.2))
                    );
                    assert_eq!(heard.len(), expected.len());
                    for ((segment, how), (end, expected)) in heard.iter().zip(expected) {
                        assert_eq!((segment.end, *how), (number(end), expected));
                        let (sent, _, times) = truth.octets[end - 1];
                        assert_eq!((segment.sent, segment.times), (at(sent), times));
                    }
                }
                4 => {
                    let since = chance.below(now);
                    flight.lose(|segment| {
                        if segment.sent <= at(since) {
                            Fate::Lost
                        } else {
                            Fate::Stays
                        }
                    });
                    for (from, end) in truth.stands(Stands::UnderWay) {
                        if truth.octets[from].0 <= since {
                            for octet in &mut truth.octets[from..end] {
                                octet.1 = Stands::Lost;
                            }
                            met[3] += 1;
                        }
                    }
                }
                5 if chance.below(4) == 0 => {
                    let most = 1 + chance.below(9);
                    flight.lose_larger(span(most));
                    for (from, end) in truth.stands(Stands::UnderWay) {
                        if end - from > most {
                            for octet in &mut truth.octets[from..end] {
                                octet.1 = Stands::Lost;
                            }
                            met[6] += 1;
                        }
                    }
                    // Lost ones that border are one.
                    let octets = &truth.octets;
                    let una = truth.una;
                    truth.ends.retain(|&end| {
                        end <= una
                            || octets.get(end).is_none_or(|next| {
                                next.1 != Stands::Lost || octets[end - 1].1 != Stands::Lost
                            })
                    });
                    for (from, end) in truth.stands(Stands::Lost) {
                        let all = &mut truth.octets[from..end];
                        let sent = all.iter().map(|octet| octet.0).max().unwrap();
                        let again = all.iter().any(|octet| octet.2 == Times::Again);
                        let times = if again { Times::Again } else { Times::Once };
                        all.fill((sent, Stands::Lost, times));
                    }
                }
                5 if chance.below(6) == 0 => {
                    flight.forget_kept();
                    for (from, end) in truth.stands(Stands::Kept) {
                        for octet in &mut truth.octets[from..end] {
                            octet.1 = Stands::UnderWay;
                        }
                        met[4] += 1;
                    }
                    flight.lose_first();
                    if let Some(&(from, end)) = truth.segments().first()
                        && truth.octets[from].1 == Stands::UnderWay
                    {
                        for octet in &mut truth.octets[from..end] {
                            octet.1 = Stands::Lost;
                        }
                        met[5] += 1;
                    }
                }
                _ => {}
            }
            truth.agrees(flight);
        }
    }
    assert!(met.iter().all(|met| *met > 100), "{met:?}");
}

/// With every record in use a segment cannot be cut in two: the whole of it
/// counts as sent, and nothing else changes.
#[test]
fn a_part_of_a_segment_without_a_record_counts_as_the_whole() {
    let mut places = Flight::<2>::new();
    let flight = places.view_mut();
    flight.begin(number(0));
    flight.goes(number(0), number(10), at(1));
    flight.goes(number(10), number(20), at(2));
    assert!(flight.is_full());
    flight.lose_all();
    flight.goes(number(0), number(1), at(3));
    assert_eq!((flight.under_way(), flight.lost()), (span(10), 1));
    assert_eq!(flight.first_lost(), Some(range(10, 20)));
    assert_eq!(flight.segments(), 2);
}

/// A look that ends at the first that went later finds what a look at every segment finds, whatever went again meanwhile,
/// was acknowledged, lost or put together.
#[test]
fn a_look_that_ends_early_misses_nothing() {
    for seed in 0..400 {
        let mut chance = Chance(seed);
        let (mut early, mut whole) = (Flight::<12>::new(), Flight::<12>::new());
        let both = [early.view_mut(), whole.view_mut()];
        let [early, whole] = both;
        early.begin(number(0));
        whole.begin(number(0));
        let (mut una, mut high, mut now) = (0, 0, 0);
        for _ in 0..80 {
            now += chance.below(3);
            match chance.below(6) {
                0..=2 if !early.is_full() => {
                    let to = high + 10;
                    for flight in [&mut *early, &mut *whole] {
                        flight.goes(number(high), number(to), at(now));
                    }
                    high = to;
                }
                // One of them goes again.
                3 if una != high => {
                    let from = una + 10 * chance.below((high - una) / 10);
                    for flight in [&mut *early, &mut *whole] {
                        if flight.begins_at(number(from)).is_some() {
                            flight.goes(number(from), number(from + 10), at(now));
                        }
                    }
                }
                4 if una != high => {
                    una += 10 * chance.below((high - una) / 10 + 1);
                    for flight in [&mut *early, &mut *whole] {
                        flight.acknowledge(number(una), &[], |_| {});
                    }
                }
                _ if chance.below(8) == 0 => {
                    for flight in [&mut *early, &mut *whole] {
                        flight.lose_larger(span(5));
                    }
                }
                _ => {
                    let newest = at(now.saturating_sub(chance.below(6)));
                    let judge = |later: Fate| {
                        move |segment: &super::Delivered| {
                            if segment.sent < newest {
                                Fate::Lost
                            } else {
                                later
                            }
                        }
                    };
                    early.lose(judge(Fate::WentLater));
                    whole.lose(judge(Fate::Stays));
                }
            }
            assert_eq!(
                (early.lost(), early.under_way(), early.first_lost()),
                (whole.lost(), whole.under_way(), whole.first_lost()),
                "seed {seed}"
            );
        }
    }
}
