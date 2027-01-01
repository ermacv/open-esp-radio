//! A scenario as it is played: what the application in the interpreter is told, the frames that land meanwhile, and whether all
//! came out that went in.

use std::collections::VecDeque;
use std::sync::Arc;

use oer_tools_test_passes_told as told;

use crate::frames::{Ends, Way};
use crate::radio::{Order, Play, Step, Turn, What};

/// The goes before the count begins, and those that are counted.
const WARM: u32 = 24;
const COUNTED: u32 = 16;
/// What passes between two goes, in microseconds.
const BETWEEN: u32 = 1_000;
/// The frames that each station sent as it was linked: that by which it asked for our address. The next has the number behind.
const AS_LINKED: u16 = 1;

/// A thing that is done next.
#[derive(Debug)]
enum Act {
    /// The application is told this, the thing first and then its numbers.
    Tell([u32; 5]),
    /// These land.
    Land(Vec<Vec<u8>>),
    /// The air had nothing of ours since the last look.
    AirWasEmpty,
    /// All is there that should be.
    Judge,
}

/// So many frames and datagrams came out.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Out {
    read: u64,
    aired: u64,
}

pub(crate) struct Played {
    play: Arc<Play>,
    facts: Vec<u32>,
    /// What the application was told last.
    telling: [u32; 5],
    /// What is left to be done of this go, each with its line, and the number of the go; nought before the first.
    left: VecDeque<(usize, Act)>,
    go: u32,
    /// By the station the numbers that it used, for data and for what has no data.
    numbers: Vec<[u16; 2]>,
    echoes: u16,
    /// What has to come out, and what did.
    due: Out,
    out: Out,
    /// What had been on the air at the last look.
    looked: u64,
    /// Why it does not hold, with its line.
    pub(crate) failure: Option<String>,
}

fn word(of: [u32; 2]) -> [u8; 6] {
    let ([a, b, c, d], [_, _, e, f]) = (of[0].to_be_bytes(), of[1].to_be_bytes());
    [a, b, c, d, e, f]
}

impl Played {
    pub(crate) fn new(play: Arc<Play>) -> Self {
        let linked = usize::from(play.linked);
        let gives = u32::from(play.does_give());
        let mut telling = [0; 5];
        for (part, is) in [(told::LINKED, play.linked.into()), (told::DOES_GIVE, gives)] {
            if let Some(place) = usize::try_from(part)
                .ok()
                .and_then(|at| telling.get_mut(at))
            {
                *place = is;
            }
        }
        Self {
            play,
            facts: Vec::new(),
            telling,
            left: VecDeque::new(),
            go: 0,
            numbers: vec![[AS_LINKED, 0]; linked],
            echoes: 0,
            due: Out::default(),
            out: Out::default(),
            looked: 0,
            failure: None,
        }
    }

    fn fails(&mut self, line: usize, why: &str) {
        let says = format!("{}:{line}: {why}", self.play.file);
        self.failure.get_or_insert(says);
    }

    /// The program says of itself that `of` is `is`.
    pub(crate) fn says(&mut self, of: u32, is: u32) {
        if of == told::HEARD {
            self.out.read = self.out.read.saturating_add(is.into());
            return;
        }
        if of == told::PLACES && u32::from(self.play.linked) > is {
            let why = format!(
                "the image has {is} places for clients, not {}",
                self.play.linked
            );
            self.fails(1, &why);
        }
        let Ok(at) = usize::try_from(of) else { return };
        if at >= self.facts.len() {
            self.facts.resize(at.saturating_add(1), 0);
        }
        if let Some(fact) = self.facts.get_mut(at) {
            *fact = is;
        }
    }

    /// So many frames of ours with data went on the air.
    pub(crate) const fn aired(&mut self, frames: u64) {
        self.out.aired = self.out.aired.saturating_add(frames);
    }

    /// The `part` of what the application does next; `lands` has a frame land.
    pub(crate) fn told(
        &mut self,
        part: u32,
        mut lands: impl FnMut(&[u8]) -> Result<(), String>,
    ) -> u32 {
        if part != 0 {
            let part = usize::try_from(part).ok();
            return part
                .and_then(|at| self.telling.get(at))
                .copied()
                .unwrap_or(0);
        }
        loop {
            if self.failure.is_some() {
                return told::OVER;
            }
            let Some((line, act)) = self.left.pop_front() else {
                if self.go == WARM.saturating_add(COUNTED) {
                    return told::OVER;
                }
                self.next_go();
                continue;
            };
            match act {
                Act::Tell(telling) => {
                    self.telling = telling;
                    return telling[0];
                }
                Act::Land(frames) => {
                    for frame in frames {
                        if let Err(why) = lands(&frame) {
                            self.fails(line, &why);
                        }
                    }
                }
                Act::AirWasEmpty => {
                    if self.out.aired != self.looked {
                        self.fails(line, "the air has something");
                    }
                }
                Act::Judge => self.judges(line),
            }
        }
    }

    /// Whether all came out that was given or landed.
    fn judges(&mut self, line: usize) {
        let (due, out) = (self.due, self.out);
        if due.read != out.read {
            let why = format!("{} datagrams were read of {}", out.read, due.read);
            self.fails(line, &why);
        }
        if due.aired != out.aired {
            let why = format!("{} frames were on the air of {}", out.aired, due.aired);
            self.fails(line, &why);
        }
        (self.due, self.out, self.looked) = (Out::default(), Out::default(), 0);
    }

    /// The things of the next go, and before the first those that are not counted.
    fn next_go(&mut self) {
        let play = self.play.clone();
        if self.go == 0 {
            // What went as the stations were linked is of no step.
            self.out = Out::default();
            for (line, step) in &play.before {
                self.step(*line, *step);
            }
        }
        self.go = self.go.saturating_add(1);
        let last = play.go.last().map_or(1, |(line, _)| *line);
        let mark = |played: &mut Self, of: u32| {
            if played.go > WARM {
                played.tell(last, [told::MARKS, of, 0, 0, 0]);
            }
        };
        self.tell(last, [told::LATER, BETWEEN, 0, 0, 0]);
        mark(self, 1);
        for (line, step) in &play.go {
            self.step(*line, *step);
        }
        mark(self, 2);
        self.left.push_back((last, Act::Judge));
    }

    fn tell(&mut self, line: usize, telling: [u32; 5]) {
        self.left.push_back((line, Act::Tell(telling)));
    }

    fn fact(&self, of: u32) -> u32 {
        let at = usize::try_from(of).ok();
        at.and_then(|at| self.facts.get(at)).copied().unwrap_or(0)
    }

    /// The ends of a frame of `station`.
    fn ends(&self, station: u8) -> Ends {
        let mut its = word(told::STATION.map(|of| self.fact(of)));
        if let Some(last) = its.last_mut() {
            *last = last.wrapping_add(station);
        }
        Ends {
            own: word(told::OWN.map(|of| self.fact(of))),
            own_ip: self.fact(told::OWN_IP).to_be_bytes(),
            station: its,
            station_ip: self
                .fact(told::STATION_IP)
                .wrapping_add(station.into())
                .to_be_bytes(),
            port: u16::try_from(self.fact(told::PORT)).unwrap_or(0),
            // The image of an access point has places for several; that of a station for its one access point.
            way: if self.fact(told::PLACES) > 1 {
                Way::ToTheSystem
            } else {
                Way::FromTheSystem
            },
        }
    }

    /// The next number of `station`'s, for data or for a frame without any.
    fn number(&mut self, station: u8, of: usize) -> u16 {
        let numbers = self.numbers.get_mut(usize::from(station));
        let number = numbers.and_then(|numbers| numbers.get_mut(of));
        number.map_or(0, |number| {
            *number = number.wrapping_add(1) & 0xfff;
            *number
        })
    }

    fn step(&mut self, line: usize, step: Step) {
        let rests = [told::INTERRUPTED, told::RESTS, 0, 0, 0];
        match step {
            Step::Lands {
                from,
                what,
                count,
                octets,
                turn,
                order,
            } => {
                let Some(mut frames) = self.frames(from, what, count, octets) else {
                    return self.fails(line, "no packet has so many octets");
                };
                if order == Order::FirstLast && !frames.is_empty() {
                    frames.rotate_left(1);
                }
                let at_once = usize::try_from(self.fact(told::TOLD_AT_ONCE)).unwrap_or(1);
                for frames in frames.chunks(at_once.max(1)) {
                    self.left.push_back((line, Act::Land(frames.to_vec())));
                    self.tell(
                        line,
                        match turn {
                            Turn::Each => rests,
                            Turn::BehindAll => [told::INTERRUPTED, told::LEVEL_ALONE, 0, 0, 0],
                        },
                    );
                }
                if turn == Turn::BehindAll {
                    self.tell(line, [told::REST, 0, 0, 0, 0]);
                }
                match what {
                    What::Datagram => self.due.read = self.due.read.saturating_add(count.into()),
                    What::Echo => self.due.aired = self.due.aired.saturating_add(count.into()),
                }
            }
            Step::Gives {
                count,
                octets,
                first,
                among,
            } => {
                self.tell(
                    line,
                    [told::GIVES, count, octets, first.into(), among.into()],
                );
                self.due.aired = self.due.aired.saturating_add(count.into());
            }
            Step::Reads => self.tell(line, [told::READS, 0, 0, 0, 0]),
            Step::AirEnds => self.tell(line, [told::AIR, 0, 0, 0, 0]),
            Step::AirIsEmpty => {
                self.tell(line, [told::AIR, 0, 0, 0, 0]);
                self.left.push_back((line, Act::AirWasEmpty));
            }
            Step::Sleeps(station) | Step::Wakes(station) => {
                let number = self.number(station, 1);
                let frame = self
                    .ends(station)
                    .power(matches!(step, Step::Sleeps(_)), number);
                self.left.push_back((line, Act::Land(vec![frame])));
                self.tell(line, rests);
            }
            Step::Passes(micros) => self.tell(line, [told::LATER, micros, 0, 0, 0]),
            Step::Nothing => self.tell(line, [told::NOTHING, 0, 0, 0, 0]),
        }
    }

    /// So many frames of `station`, each of its own number.
    fn frames(&mut self, station: u8, what: What, count: u32, octets: u32) -> Option<Vec<Vec<u8>>> {
        let ends = self.ends(station);
        let octets = usize::try_from(octets).ok()?;
        let same = match what {
            What::Datagram => Some(ends.datagram(octets)?),
            What::Echo => None,
        };
        (0..count)
            .map(|_| {
                let packet = match &same {
                    Some(packet) => packet.clone(),
                    None => {
                        self.echoes = self.echoes.wrapping_add(1);
                        ends.echo(octets, self.echoes)?
                    }
                };
                Some(ends.data(self.number(station, 0), &packet))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenario::Scenario;

    fn played(role: &str, go: &str) -> Played {
        let text = format!("scenario a\nof {role}\ngo\n{go}");
        let scenario = Scenario::read("a.pass", &text).unwrap();
        let mut played = Played::new(Arc::new(crate::radio::play(&scenario, role).unwrap()));
        for (of, is) in [(told::PLACES, 15), (told::TOLD_AT_ONCE, 8), (told::PORT, 7)] {
            played.says(of, is);
        }
        played
    }

    /// What the application is told until it is over, when each thing does what it says: each number once, and the frames that
    /// landed before it.
    fn told_of(played: &mut Played, mut does: impl FnMut(&mut Played, u32)) -> Vec<(u32, usize)> {
        let mut things = Vec::new();
        loop {
            let mut landed = 0;
            let thing = played.told(0, |_| {
                landed += 1;
                Ok(())
            });
            if thing == told::OVER {
                return things;
            }
            things.push((thing, landed));
            does(played, thing);
        }
    }

    /// The goes before the count have no marks, each that is counted has two around its steps, and frames land by as many as
    /// one interrupt tells of.
    #[test]
    fn a_go_is_told_step_by_step_between_its_marks() {
        let mut played = played(
            "access point",
            "  client 1 sends 9 datagrams\n  program reads\n",
        );
        let things = told_of(&mut played, |played, thing| {
            if thing == told::READS {
                played.says(told::HEARD, 9);
            }
        });
        assert_eq!(played.failure, None);
        let go = [
            (told::INTERRUPTED, 8),
            (told::INTERRUPTED, 1),
            (told::READS, 0),
        ];
        let (later, mark) = ((told::LATER, 0), (told::MARKS, 0));
        assert_eq!(things[..4], [&[later][..], &go].concat());
        let last = &things[things.len() - 6..];
        assert_eq!(last, [&[later, mark][..], &go, &[mark]].concat());
        let marks = things
            .iter()
            .filter(|(thing, _)| *thing == told::MARKS)
            .count();
        assert_eq!(marks, 32);
    }

    /// What was given or landed and did not come out is a failure by the last line of the go, and nothing runs behind it.
    #[test]
    fn what_does_not_come_out_fails_by_its_line() {
        let mut read = played(
            "access point",
            "  client 1 sends 2 datagrams\n  program reads\n",
        );
        told_of(&mut read, |played, thing| {
            if thing == told::READS {
                played.says(told::HEARD, 1);
            }
        });
        assert_eq!(
            read.failure.as_deref(),
            Some("a.pass:5: 1 datagrams were read of 2")
        );
        let mut aired = played("access point", "  client 1 sends 1 echo\n  air ends\n");
        told_of(&mut aired, |_, _| {});
        assert_eq!(
            aired.failure.as_deref(),
            Some("a.pass:5: 0 frames were on the air of 1")
        );
        let mut empty = played(
            "access point",
            "  program sends 1 datagram to client 1\n  expect the air is empty\n",
        );
        told_of(&mut empty, |played, thing| {
            if thing == told::AIR {
                played.aired(1);
            }
        });
        assert_eq!(
            empty.failure.as_deref(),
            Some("a.pass:5: the air has something")
        );
    }

    #[test]
    fn an_image_with_fewer_places_refuses_the_scenario() {
        let text = "scenario a\nof access point\nthere\n  clients 3\ngo\n  air ends\n";
        let scenario = Scenario::read("a.pass", text).unwrap();
        let play = crate::radio::play(&scenario, "access point").unwrap();
        let mut played = Played::new(Arc::new(play));
        played.says(told::PLACES, 2);
        assert_eq!(played.told(0, |_| Ok(())), told::OVER);
        let why = "a.pass:1: the image has 2 places for clients, not 3";
        assert_eq!(played.failure.as_deref(), Some(why));
    }
}
