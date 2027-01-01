//! A scenario as it is played: what the application in the interpreter is told, the frames that land meanwhile, and whether all
//! came out that went in.

use std::collections::VecDeque;
use std::sync::Arc;

use oer_protocols_ieee802_wire::EtherType;
use oer_tools_test_passes_told as told;

use crate::beacon::{self, Names};
use crate::frames::{BEACON, Carries, DATA, Ends, ITS_PORT, QOS_DATA, Way, carries};
use crate::lease::Leases;
use crate::radio::{AskedFor, Manner, Order, Play, Role, Step, Turn, What};
use crate::stream::{Fate, Stream, TEXT};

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
    /// A step of the text, whose things are made as it comes to it: what the other side says depends on what it heard.
    Step(Step),
    /// The application is told this, the thing first and then its numbers.
    Tell([u32; 5]),
    /// These land.
    Land(Vec<Vec<u8>>),
    /// What the other side answers lands, and the air goes on, until it has nothing more to say: so many rounds may follow.
    Answers(u32),
    /// A stream that both sides ended is over, and the program lets it go.
    LetsGo,
    /// All that the other side said was acknowledged.
    IsAcknowledged,
    /// The air had nothing of ours since the last look.
    AirWasEmpty,
    /// It had one beacon, which names these.
    Beacon(Names),
    /// All is there that should be.
    Judge,
}

/// What passes between what we sent and what the other side answers, in microseconds. With none of it the network measures a round
/// trip of nothing, and sends the last segment again at once, for it waits two of them for a word of it.
///
/// SOURCE: RFC 8985, 7.2 (the time of a probe).
const ROUND_TRIP: u32 = 1_000;
/// So many rounds of answers may a step have: more than a whole window takes, of one segment a round.
const ROUNDS: u32 = 64;

/// So many datagrams came out, and octets of the stream: those that the program read, and those on the air, which of the stream
/// are the ones that its other side has in order.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Out {
    read: u64,
    aired: u64,
    streamed_in: u64,
    streamed_out: u64,
    /// Addresses that a server gave, ours or the other side's.
    leased: u64,
}

/// What the other side has to say, and has not said yet.
#[derive(Debug)]
struct Answer {
    station: u8,
    ether_type: EtherType,
    packet: Vec<u8>,
}

pub(crate) struct Played {
    play: Arc<Play>,
    facts: Vec<u32>,
    /// What the application was told last.
    telling: [u32; 5],
    /// What it asks before the first thing, by the number of each.
    asked: [u32; 8],
    /// What is left to be done of this go, each with its line, and the number of the go; nought before the first.
    left: VecDeque<(usize, Act)>,
    go: u32,
    /// By the station the numbers that it used, for data and for what has no data.
    numbers: Vec<[u16; 2]>,
    echoes: u16,
    /// The other side of the one stream, and what it answered that has not landed yet.
    stream: Option<Stream>,
    connections: u16,
    answers: Vec<Answer>,
    /// What lands as the network takes the next frame, by interrupts.
    meanwhile: VecDeque<Vec<Vec<u8>>>,
    leases: Leases,
    /// Whom each beacon named that went since the last look.
    beacons: Vec<Option<Names>>,
    /// What went before the program said whose the addresses are.
    early: Vec<Vec<u8>>,
    /// What a program that sends without a stop had given and not seen gone at the end of the last go.
    carried: u64,
    /// What has to come out, and what did.
    due: Out,
    out: Out,
    /// The frames with data that went, whatever they carry, and those at the last look.
    went: u64,
    looked: u64,
    /// What the image has no room for: it is no fault of anybody's.
    pub(crate) left_out: Option<String>,
    /// Why it does not hold, with its line.
    pub(crate) failure: Option<String>,
}

/// The octets of `before`, and of so many segments more.
fn octets_of(before: u64, segments: u32) -> u64 {
    before.saturating_add(u64::from(segments).saturating_mul(TEXT.into()))
}

fn word(of: [u32; 2]) -> [u8; 6] {
    let ([a, b, c, d], [_, _, e, f]) = (of[0].to_be_bytes(), of[1].to_be_bytes());
    [a, b, c, d, e, f]
}

impl Played {
    pub(crate) fn new(play: Arc<Play>) -> Self {
        let linked = usize::from(play.linked);
        let gives = u32::from(play.does_give());
        let asked_for = match play.asked_for {
            AskedFor::Nothing => 0,
            AskedFor::Watched => told::WATCHED,
            AskedFor::Timed => told::TIMED,
        };
        let is_the_access_point = u32::from(play.role == Role::AccessPointOfBoth);
        let mut asked = [0; 8];
        let leases = match play.way {
            Way::ToTheSystem => Leases::of_clients(play.linked),
            Way::FromTheSystem => Leases::of_a_server(play.lease.unwrap_or_default()),
        };
        for (part, is) in [
            (told::LINKED, play.linked.into()),
            (told::DOES_GIVE, gives),
            (told::IS_LEASED, play.lease.is_some().into()),
            (told::BEACONS, play.beacons.unwrap_or_default().into()),
            (told::ASKED_FOR, asked_for),
            (told::BESIDE, play.beside.into()),
            (told::IS_THE_ACCESS_POINT, is_the_access_point),
        ] {
            if let Some(place) = usize::try_from(part).ok().and_then(|at| asked.get_mut(at)) {
                *place = is;
            }
        }
        Self {
            play,
            facts: Vec::new(),
            telling: [0; 5],
            asked,
            carried: 0,
            left: VecDeque::new(),
            go: 0,
            numbers: vec![[AS_LINKED, 0]; linked],
            echoes: 0,
            stream: None,
            connections: 0,
            answers: Vec::new(),
            meanwhile: VecDeque::new(),
            leases,
            beacons: Vec::new(),
            early: Vec::new(),
            due: Out::default(),
            out: Out::default(),
            went: 0,
            looked: 0,
            left_out: None,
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
        if of == told::STREAMED {
            self.out.streamed_in = self.out.streamed_in.saturating_add(is.into());
            return;
        }
        let needs = self.play.asks_for();
        for (what, asks, room) in [
            (told::PLACES, self.play.linked.into(), "clients"),
            (told::UNREAD, needs.unread, "datagrams unread"),
            (told::WRITTEN, needs.written, "segments that it sent"),
            (told::WINDOW, needs.window, "segments that come"),
        ] {
            if of == what && asks > is {
                let why = format!("the image has room for {is} {room}, not {asks}");
                self.left_out.get_or_insert(why);
            }
        }
        let Ok(at) = usize::try_from(of) else { return };
        if at >= self.facts.len() {
            self.facts.resize(at.saturating_add(1), 0);
        }
        if let Some(fact) = self.facts.get_mut(at) {
            *fact = is;
        }
    }

    /// `frame` of ours went on the air, and was acknowledged if it is such a one.
    pub(crate) fn aired(&mut self, frame: &[u8]) {
        match frame.first() {
            Some(&BEACON) => {
                if self.go != 0 {
                    self.beacons.push(beacon::names(frame));
                }
                return;
            }
            Some(&(DATA | QOS_DATA)) => {}
            _ => return,
        }
        self.went = self.went.saturating_add(1);
        if self.go == 0 {
            self.early.push(frame.to_vec());
            return;
        }
        match carries(frame) {
            Some(Carries::Datagram) => self.out.aired = self.out.aired.saturating_add(1),
            Some(Carries::Segment(packet)) => self.hears(packet),
            Some(Carries::Lease(packet)) => self.hears_of_a_lease(frame, packet),
            Some(Carries::Resolution(packet)) => {
                // An access point asks everyone, and the one answers whose the address is.
                let answers = (0..self.play.linked).filter_map(|station| {
                    Some(Answer {
                        station,
                        ether_type: EtherType::ARP,
                        packet: self.ends(station).resolves(packet)?,
                    })
                });
                let answers: Vec<_> = answers.collect();
                self.answers.extend(answers);
            }
            Some(Carries::Other) => {}
            None => self.fails(self.last_line(), "a frame of ours is not of one packet"),
        }
    }

    /// The station that `frame` goes to hears a message of its lease.
    fn hears_of_a_lease(&mut self, frame: &[u8], packet: &[u8]) {
        let to = frame.get(4..10);
        let is_to = |station: &u8| to == Some(&self.ends(*station).station[..]);
        let Some(station) = (0..self.play.linked).find(is_to) else {
            return self.fails(self.last_line(), "a message is to no client");
        };
        let ends = self.ends(station);
        match self.leases.hears(station, &ends, packet) {
            Ok(heard) => {
                self.out.leased = self.out.leased.saturating_add(heard.is_given.into());
                self.answers.extend(heard.answer.map(|packet| Answer {
                    station,
                    ether_type: EtherType::IPV4,
                    packet,
                }));
            }
            Err(why) => self.fails(self.last_line(), why),
        }
    }

    /// The other side of the stream hears `packet`, and has its answers ready.
    fn hears(&mut self, packet: &[u8]) {
        let line = self.last_line();
        let Some(mut stream) = self.stream.take() else {
            return self.fails(line, "a segment is of no stream");
        };
        let station = stream.station();
        match stream.hears(&self.ends(station), packet) {
            Ok(answers) => self
                .answers
                .extend(answers.into_iter().map(|packet| Answer {
                    station,
                    ether_type: EtherType::IPV4,
                    packet,
                })),
            Err(why) => self.fails(line, why),
        }
        self.stream = Some(stream);
    }

    /// The line of the last step of a go.
    fn last_line(&self) -> usize {
        self.play.go.last().map_or(1, |(line, _)| *line)
    }

    /// The `part` of what the application does next; `lands` has a frame land.
    pub(crate) fn told(
        &mut self,
        part: u32,
        mut lands: impl FnMut(&[u8]) -> Result<(), String>,
    ) -> u32 {
        if part == told::LANDS_MEANWHILE {
            let Some(frames) = self.meanwhile.pop_front() else {
                return 0;
            };
            for frame in frames {
                if let Err(why) = lands(&frame) {
                    self.fails(self.last_line(), &why);
                }
            }
            return 1;
        }
        if part != 0 {
            let part = usize::try_from(part).ok();
            let said = if self.go == 0 {
                &self.asked[..]
            } else {
                &self.telling[..]
            };
            return part.and_then(|at| said.get(at)).copied().unwrap_or(0);
        }
        loop {
            if self.failure.is_some() || self.left_out.is_some() {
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
                Act::Step(step) => self.before_the_rest(|played| played.step(line, step)),
                Act::Answers(rounds) => self.before_the_rest(|played| played.answers(line, rounds)),
                Act::LetsGo => self.before_the_rest(|played| played.lets_go(line)),
                Act::IsAcknowledged => {
                    let stream = self.stream.as_ref();
                    if !stream.is_some_and(Stream::has_its_acknowledgement) {
                        self.fails(line, "the other side waits for an acknowledgement");
                    }
                }
                Act::AirWasEmpty => {
                    if self.went != self.looked {
                        self.fails(line, "the air has something");
                    }
                }
                Act::Beacon(names) => {
                    let went = core::mem::take(&mut self.beacons);
                    if went != [Some(names)] {
                        let why = format!("the beacons that went name {went:?}");
                        self.fails(line, &why);
                    }
                }
                Act::Judge => self.judges(line),
            }
        }
    }

    /// What `does` has to be done goes before all that is left.
    fn before_the_rest(&mut self, does: impl FnOnce(&mut Self)) {
        let rest = core::mem::take(&mut self.left);
        does(self);
        self.left.extend(rest);
    }

    /// What the other side has to answer lands behind this, and then the air goes on; so many rounds are left.
    fn answers(&mut self, line: usize, rounds: u32) {
        let mut answers = core::mem::take(&mut self.answers);
        if answers.is_empty()
            && let Some(station) = self.stream.as_ref().map(Stream::station)
        {
            let ends = self.ends(station);
            let owed = self.stream.as_mut().and_then(|stream| stream.rests(&ends));
            answers.extend(owed.map(|packet| Answer {
                station,
                ether_type: EtherType::IPV4,
                packet,
            }));
        }
        if answers.is_empty() {
            return;
        }
        let Some(rounds) = rounds.checked_sub(1) else {
            return self.fails(line, "the two sides come to no end");
        };
        let frames: Vec<_> = answers
            .iter()
            .map(|answer| {
                let number = self.number(answer.station, 0);
                let ends = self.ends(answer.station);
                ends.data_of(number, answer.ether_type, &answer.packet)
            })
            .collect();
        self.tell(line, [told::LATER, ROUND_TRIP, 0, 0, 0]);
        self.lands(line, frames, Turn::Each);
        self.tell(line, [told::AIR, 0, 0, 0, 0]);
        self.left.push_back((line, Act::Answers(rounds)));
    }

    /// The frames that one interrupt tells of.
    fn at_once(&self) -> usize {
        let at_once = usize::try_from(self.fact(told::TOLD_AT_ONCE));
        at_once.unwrap_or(1).max(1)
    }

    /// `frames` land, as many at an interrupt as the image has told of at once.
    fn lands(&mut self, line: usize, frames: Vec<Vec<u8>>, turn: Turn) {
        let behind = match turn {
            Turn::Each => told::RESTS,
            Turn::BehindAll => told::LEVEL_ALONE,
        };
        for frames in frames.chunks(self.at_once()) {
            self.left.push_back((line, Act::Land(frames.to_vec())));
            self.tell(line, [told::INTERRUPTED, behind, 0, 0, 0]);
        }
        if turn == Turn::BehindAll {
            self.tell(line, [told::REST, 0, 0, 0, 0]);
        }
    }

    /// Lets a stream go that is over; one that an end is under way of fails.
    fn lets_go(&mut self, line: usize) {
        let Some(mut stream) = self.stream.take_if(|stream| stream.is_over()) else {
            if self.stream.as_ref().is_some_and(Stream::is_ending) {
                self.fails(line, "the stream does not come to its end");
            }
            return;
        };
        self.out.streamed_out = self.out.streamed_out.saturating_add(stream.heard());
        self.tell(line, [told::LETS_GO, 0, 0, 0, 0]);
    }

    /// Whether all came out that was given or landed.
    fn judges(&mut self, line: usize) {
        if let Some(stream) = &mut self.stream {
            self.out.streamed_out = self.out.streamed_out.saturating_add(stream.heard());
        }
        let gives_on = self.play.go.iter().any(|(_, step)| {
            matches!(
                step,
                Step::Gives {
                    manner: Manner::WithoutAStop,
                    ..
                }
            )
        });
        if gives_on {
            // What is under way behind a go comes and goes by some; where it grew by all that the go gave, nothing went.
            let given = self.carried.saturating_add(self.due.aired);
            let left = given.saturating_sub(self.out.aired);
            if self.go > WARM && self.out.aired == 0 {
                self.fails(line, "nothing went in this go");
            }
            self.carried = left;
            self.due.aired = self.out.aired;
        }
        let (due, out) = (self.due, self.out);
        if due.read != out.read {
            let why = format!("{} datagrams were read of {}", out.read, due.read);
            self.fails(line, &why);
        }
        if due.aired != out.aired {
            let why = format!("{} frames were on the air of {}", out.aired, due.aired);
            self.fails(line, &why);
        }
        if !self.meanwhile.is_empty() {
            self.fails(
                line,
                "the network took nothing, and so nothing landed meanwhile",
            );
        }
        if !self.beacons.is_empty() {
            self.fails(line, "a beacon went that nobody looked for");
        }
        if due.leased != out.leased {
            let why = format!("{} addresses were leased of {}", out.leased, due.leased);
            self.fails(line, &why);
        }
        for (what, due, out) in [
            ("were read", due.streamed_in, out.streamed_in),
            ("came to the other side", due.streamed_out, out.streamed_out),
        ] {
            if due != out {
                let why = format!("{out} octets of the stream {what} of {due}");
                self.fails(line, &why);
            }
        }
        (self.due, self.out) = (Out::default(), Out::default());
        self.looked = self.went;
    }

    /// The things of the next go, and before the first those that are not counted.
    fn next_go(&mut self) {
        let play = self.play.clone();
        if self.go == 0 {
            // What went as the stations were linked is of no step.
            self.out = Out::default();
            self.looked = self.went;
            // What the network asked as soon as it had its link is heard now.
            self.go = 1;
            for frame in core::mem::take(&mut self.early) {
                if let Some(Carries::Lease(packet)) = carries(&frame) {
                    self.hears_of_a_lease(&frame, packet);
                }
            }
            self.go = 0;
            self.due.leased = play.lease.is_some().into();
            self.left.push_back((1, Act::Answers(ROUNDS)));
            for (line, step) in &play.before {
                self.left.push_back((*line, Act::Step(*step)));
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
            self.left.push_back((*line, Act::Step(*step)));
        }
        self.left.push_back((last, Act::LetsGo));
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
            way: self.play.way,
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
                first,
                among,
                meanwhile,
                what,
                count,
                octets,
                turn,
                order,
            } => {
                let by = (first, among);
                let (Some(mut frames), Some(more)) = (
                    self.frames(by, what, (count, octets), order),
                    self.frames(by, what, (meanwhile, octets), order),
                ) else {
                    return self.fails(line, "no packet has so many octets");
                };
                if order == Order::FirstLast && !frames.is_empty() {
                    frames.rotate_left(1);
                }
                if more.is_empty() {
                    self.lands(line, frames, turn);
                } else {
                    self.tell(line, [told::MEANWHILE, 0, 0, 0, 0]);
                    self.meanwhile = more.chunks(self.at_once()).map(<[_]>::to_vec).collect();
                    self.lands(line, frames, turn);
                }
                let count = count.saturating_add(meanwhile);
                match what {
                    What::Datagram => self.due.read = self.due.read.saturating_add(count.into()),
                    What::Echo => self.due.aired = self.due.aired.saturating_add(count.into()),
                    What::Segment => self.due.streamed_in = octets_of(self.due.streamed_in, count),
                    What::ForAnother(_) => {}
                }
            }
            Step::Gives {
                manner: _,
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
            Step::AirEnds => {
                self.tell(line, [told::AIR, 0, 0, 0, 0]);
                self.left.push_back((line, Act::Answers(ROUNDS)));
            }
            Step::Connects(station) => {
                // Each has a port of its own, as the last one's pair may rest yet.
                self.connections = self.connections.wrapping_add(1);
                let port = ITS_PORT.wrapping_add(self.connections);
                let mut stream = Stream::new(station, port);
                let Some(packet) = stream.opens(&self.ends(station)) else {
                    return self.fails(line, "no packet has its SYN");
                };
                self.stream = Some(stream);
                let number = self.number(station, 0);
                let frame = self.ends(station).data(number, &packet);
                self.lands(line, vec![frame], Turn::Each);
                // Its SYN is answered, and the answer acknowledged.
                self.step(line, Step::AirEnds);
                self.tell(line, [told::ACCEPTS, 0, 0, 0, 0]);
            }
            Step::ProgramEnds => self.tell(line, [told::ENDS, 0, 0, 0, 0]),
            Step::Ends(station) => {
                let ends = self.ends(station);
                let packet = self.stream.as_mut().and_then(|stream| stream.ends(&ends));
                let Some(packet) = packet else {
                    return self.fails(line, "no packet has its end");
                };
                let frame = ends.data(self.number(station, 0), &packet);
                self.lands(line, vec![frame], Turn::Each);
            }
            Step::IsAcknowledged(_) => self.left.push_back((line, Act::IsAcknowledged)),
            Step::Writes { count, loss } => {
                if let Some(stream) = &mut self.stream {
                    stream.loses(count, loss);
                }
                self.tell(line, [told::WRITES, count, TEXT, 0, 0]);
                self.due.streamed_out = octets_of(self.due.streamed_out, count);
            }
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
            Step::Asks { first, among } => {
                let asks = (first..first.saturating_add(among)).map(|station| {
                    let ends = self.ends(station);
                    let packet = self.leases.asks(station, &ends)?;
                    Some(ends.data(self.number(station, 0), &packet))
                });
                let Some(frames) = asks.collect() else {
                    return self.fails(line, "a client has its word");
                };
                self.lands(line, frames, Turn::Each);
                self.due.leased = self.due.leased.saturating_add(among.into());
            }
            Step::Renews(station) => {
                let ends = self.ends(station);
                let Some(packet) = self.leases.renews(station, &ends) else {
                    return self.fails(line, "the client has no address");
                };
                let frame = ends.data(self.number(station, 0), &packet);
                self.lands(line, vec![frame], Turn::Each);
                self.due.leased = self.due.leased.saturating_add(1);
            }
            Step::Beacon(names) => self.left.push_back((line, Act::Beacon(names))),
            Step::TakesBack => self.leases.refuses(),
            Step::IsLeased => self.due.leased = self.due.leased.saturating_add(1),
            Step::Nothing => self.tell(line, [told::NOTHING, 0, 0, 0, 0]),
        }
    }

    /// So many frames from `first` on, by turns of so many stations, each of its own number.
    fn frames(
        &mut self,
        (first, among): (u8, u8),
        what: What,
        (count, octets): (u32, u32),
        order: Order,
    ) -> Option<Vec<Vec<u8>>> {
        if what == What::Segment {
            let ends = self.ends(first);
            let fate = match order {
                Order::FirstLost => Fate::IsLost,
                Order::AsSent | Order::FirstLast => Fate::Comes,
            };
            let packets = self.stream.as_mut()?.says(&ends, count, fate)?;
            let frames = packets
                .iter()
                .map(|packet| ends.data(self.number(first, 0), packet));
            return Some(frames.collect());
        }
        let octets = usize::try_from(octets).ok()?;
        let turns = (0..among.max(1)).map(|at| first.saturating_add(at));
        let turns = turns.cycle().zip(0..count);
        turns
            .map(|(station, _)| {
                let ends = self.ends(station);
                let to = match what {
                    What::ForAnother(other) => {
                        let other = self.ends(other);
                        Ends {
                            own_ip: other.station_ip,
                            ..ends
                        }
                    }
                    _ => ends,
                };
                let packet = if what == What::Echo {
                    self.echoes = self.echoes.wrapping_add(1);
                    to.echo(octets, self.echoes)?
                } else {
                    to.datagram(octets)?
                };
                let number = self.number(station, 0);
                Some(match what {
                    What::ForAnother(other) => {
                        ends.data_to(number, &packet, self.ends(other).station)
                    }
                    _ => ends.data(number, &packet),
                })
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
                let packet = played.ends(0).datagram(8).unwrap();
                let frame = played.ends(0).data(1, &packet);
                played.aired(&frame);
            }
        });
        assert_eq!(
            empty.failure.as_deref(),
            Some("a.pass:5: the air has something")
        );
    }

    /// What the other side answers lands behind the air, by rounds, before the next step: the SYN that the network answers is
    /// acknowledged before the program takes the connection. Octets that it has not in order are a failure.
    #[test]
    fn the_other_side_answers_before_the_next_step() {
        let text = "scenario a\nof station\nbefore\n  peer 1 connects stream 1\ngo\n  program sends 1 segment of stream 1\n  air ends\n";
        let scenario = Scenario::read("a.pass", text).unwrap();
        let mut played = Played::new(Arc::new(crate::radio::play(&scenario, "station").unwrap()));
        for (of, is) in [(told::PLACES, 1), (told::TOLD_AT_ONCE, 8), (told::PORT, 7)] {
            played.says(of, is);
        }
        // Our side of the handshake, written by another of its kind, which says nothing behind it.
        let mut syn = Some(());
        let things = told_of(&mut played, |played, thing| {
            if thing == told::AIR && syn.take().is_some() {
                let ends = played.ends(0);
                let packet = Stream::new(0, 9).opens(&ends).unwrap();
                played.aired(&ends.data(1, &packet));
            }
        });
        let opens = [
            (told::INTERRUPTED, 1),
            (told::AIR, 0),
            // Its answer has its way to go.
            (told::LATER, 0),
            (told::INTERRUPTED, 1),
            (told::AIR, 0),
            (told::ACCEPTS, 0),
            (told::LATER, 0),
            (told::WRITES, 0),
        ];
        assert_eq!(things[..8], opens);
        let why = "a.pass:7: 0 octets of the stream came to the other side of 1460";
        assert_eq!(played.failure.as_deref(), Some(why));
    }

    /// What a station asked as it was linked, before its program said whose the addresses are, is answered before the first step; and
    /// an address that nobody gave is a failure.
    #[test]
    fn a_station_that_asked_early_is_answered() {
        let text = "scenario a\nof station\nthere\n  address leased for 60 s\ngo\n  30 s pass\n  expect the address is leased\n";
        let scenario = Scenario::read("a.pass", text).unwrap();
        let mut played = Played::new(Arc::new(crate::radio::play(&scenario, "station").unwrap()));
        assert_eq!(played.told(told::IS_LEASED, |_| Ok(())), 1);
        // What a client asks, as it goes to the station's access point.
        let ends = played.ends(0);
        let asks = Leases::of_clients(1).asks(0, &ends).unwrap();
        played.aired(&ends.data(1, &asks));
        for (of, is) in [(told::PLACES, 1), (told::TOLD_AT_ONCE, 8), (told::PORT, 7)] {
            played.says(of, is);
        }
        let things = told_of(&mut played, |_, _| {});
        assert_eq!(things[..2], [(told::LATER, 0), (told::INTERRUPTED, 1)]);
        let why = "a.pass:7: 0 addresses were leased of 2";
        assert_eq!(played.failure.as_deref(), Some(why));
    }

    /// A beacon is looked for by whom it names, and one that no step looked for is a failure too.
    #[test]
    fn a_beacon_is_looked_for_by_whom_it_names() {
        let failure = |go: &str| {
            let text =
                format!("scenario a\nof access point\nthere\n  beacons with DTIM 1\ngo\n{go}");
            let scenario = Scenario::read("a.pass", &text).unwrap();
            let play = crate::radio::play(&scenario, "access point").unwrap();
            let mut played = Played::new(Arc::new(play));
            // One with a word for the first client, as the time passes.
            let named = beacon::tests::beacon(&[0, 1, 0, 0b10]);
            told_of(&mut played, |played, thing| {
                if thing == told::AIR {
                    played.aired(&named);
                }
            });
            played.failure
        };
        assert_eq!(
            failure("  air ends\n  expect a beacon that names client 1\n"),
            None
        );
        assert_eq!(
            failure("  air ends\n  expect a beacon\n").as_deref(),
            Some("a.pass:7: the beacons that went name [Some(Client(0))]")
        );
        assert_eq!(
            failure("  air ends\n").as_deref(),
            Some("a.pass:6: a beacon went that nobody looked for")
        );
    }

    /// What lands as the network takes a frame lands as the program asks for it, whenever that is; and a go in which it never asked
    /// fails.
    #[test]
    fn what_lands_meanwhile_lands_as_it_is_asked_for() {
        let text = "scenario a\nof station\ngo\n  peer 1 sends 2 datagrams, and 9 as the network takes the first\n  program reads\n";
        let goes = |takes: bool| {
            let scenario = Scenario::read("a.pass", text).unwrap();
            let play = crate::radio::play(&scenario, "station").unwrap();
            assert_eq!(play.together(), 11);
            let mut played = Played::new(Arc::new(play));
            for (of, is) in [(told::PLACES, 1), (told::TOLD_AT_ONCE, 8), (told::PORT, 7)] {
                played.says(of, is);
            }
            let mut landed = Vec::new();
            told_of(&mut played, |played, thing| {
                if thing == told::INTERRUPTED && takes {
                    let mut lands = || {
                        let mut some = 0;
                        let is_more = played.told(told::LANDS_MEANWHILE, |_| {
                            some += 1;
                            Ok(())
                        });
                        (is_more, some)
                    };
                    landed = vec![lands(), lands(), lands()];
                }
                if thing == told::READS {
                    played.says(told::HEARD, 11);
                }
            });
            (played.failure, landed)
        };
        assert_eq!(goes(true), (None, vec![(1, 8), (1, 1), (0, 0)]));
        let why = "a.pass:5: the network took nothing, and so nothing landed meanwhile";
        assert_eq!(goes(false).0.as_deref(), Some(why));
    }

    /// A program that sends without a stop may have some under way behind each go, and fails where nothing goes.
    #[test]
    fn a_flow_goes_on_from_go_to_go() {
        let failure = |goes: usize| {
            let go = "  program sends 2 datagrams to peer 1, without a stop\n";
            let mut played = played("access point", go);
            told_of(&mut played, |played, thing| {
                if thing == told::GIVES {
                    let packet = played.ends(0).datagram(8).unwrap();
                    let frame = played.ends(0).data(1, &packet);
                    for _ in 0..goes {
                        played.aired(&frame);
                    }
                }
            });
            played.failure
        };
        assert_eq!(failure(1), None);
        let why = "a.pass:4: nothing went in this go";
        assert_eq!(failure(0).as_deref(), Some(why));
    }

    #[test]
    fn an_image_with_less_room_leaves_the_scenario_out() {
        let text = "scenario a\nof access point\nthere\n  clients 3\ngo\n  air ends\n";
        let scenario = Scenario::read("a.pass", text).unwrap();
        let play = crate::radio::play(&scenario, "access point").unwrap();
        let mut played = Played::new(Arc::new(play));
        played.says(told::PLACES, 2);
        assert_eq!(played.told(0, |_| Ok(())), told::OVER);
        let why = "the image has room for 2 clients, not 3";
        assert_eq!(played.left_out.as_deref(), Some(why));
        assert_eq!(played.failure, None);
    }
}
