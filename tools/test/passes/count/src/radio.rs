//! The first subject of the scenarios: a radio with its network, a station's or an access point's. Its words, and what each is for
//! the application in the interpreter, the other side and the air.

use crate::Result;
use crate::beacon::Names;
use crate::frames::Way;
use crate::scenario::{Line, Scenario};
use crate::stream::{Loss, TEXT};

/// Whom a scenario is of, as it says it.
pub(crate) const BOTH: &str = "both";
const ACCESS_POINT: &str = "access point";
const STATION: &str = "station";
/// What a role is called in a radio of both, beside another that is linked and silent: as `station of both`.
const OF_BOTH: &str = " of both";

/// In the place of a station, all of them.
const EVERYONE: u8 = 0xff;
/// The octets of a datagram that fills an Ethernet's packet.
const WHOLE: u32 = 1_472;
/// Those of the data of an echo, where nothing is said of them: what the command of most systems sends.
const ECHOED: u32 = 56;

/// What a frame of the other side has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum What {
    /// A datagram for the program's socket.
    Datagram,
    /// A request of ICMP that is echoed.
    Echo,
    /// A datagram for this client, in no socket of ours.
    ForAnother(u8),
    /// A whole segment of the one stream.
    Segment,
}

/// When the network has its turn of frames that land.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Turn {
    /// Behind each interrupt.
    Each,
    /// As all of them have landed.
    BehindAll,
}

/// Which goes first of frames that land.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Order {
    AsSent,
    /// The air lost the first, and it comes behind the others.
    FirstLast,
    /// The first is lost on its way to the air, and its sender has to find that out.
    FirstLost,
}

/// How the program gives what it gives.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Manner {
    /// Once, and it all goes in this go.
    Once,
    /// It is what it read, and counts as that.
    Onward,
    /// All the while: what has not gone at the end of a go goes in the next.
    WithoutAStop,
}

/// What the controller of an access point asked for of each client, as the program is told it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AskedFor {
    Nothing,
    Watched,
    /// And a time for which its agreement may be idle.
    Timed,
}

/// A step: a line in the subject's own terms. A station is told by its place, from nought.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Step {
    /// From `first`, and by turns from so many; and as the network takes the first of them so many more.
    Lands {
        first: u8,
        among: u8,
        meanwhile: u32,
        what: What,
        count: u32,
        octets: u32,
        turn: Turn,
        order: Order,
    },
    /// To `first`, and by turns among so many.
    Gives {
        manner: Manner,
        count: u32,
        octets: u32,
        first: u8,
        among: u8,
    },
    /// It opens the one stream, and the program takes it.
    Connects(u8),
    /// The program writes so many whole segments to its stream, of which `loss` goes lost behind the air.
    Writes {
        count: u32,
        loss: Loss,
    },
    /// The program says its end to the stream, and the other side.
    ProgramEnds,
    Ends(u8),
    /// All that the other side said is acknowledged.
    IsAcknowledged(u8),
    Reads,
    AirEnds,
    /// The air had nothing to take.
    AirIsEmpty,
    Sleeps(u8),
    Wakes(u8),
    /// So many microseconds pass.
    Passes(u32),
    Nothing,
    /// So many clients ask for an address each, from the first on.
    Asks {
        first: u8,
        among: u8,
    },
    /// A client renews the address that it has.
    Renews(u8),
    /// The server of the station's lease refuses the next that it is asked.
    TakesBack,
    /// An address was given in this go.
    IsLeased,
    /// One beacon went since the last look, and names these.
    Beacon(Names),
}

/// Whose program it is: of one role, or of the one or the other of both.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Role {
    Alone,
    StationOfBoth,
    AccessPointOfBoth,
}

/// A scenario in the subject's terms, with the line of each step.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Play {
    pub(crate) file: String,
    /// The stations that are linked.
    pub(crate) linked: u8,
    /// The clients of the silent access point, beside a station of both.
    pub(crate) beside: u8,
    /// Whether the access point of a radio of both plays.
    pub(crate) role: Role,
    pub(crate) asked_for: AskedFor,
    /// Which way a frame of the other side goes.
    pub(crate) way: Way,
    /// The seconds of a station's lease, if its address is leased.
    pub(crate) lease: Option<u32>,
    /// Of how many beacons of an access point one is a DTIM's, if they go.
    pub(crate) beacons: Option<u8>,
    pub(crate) before: Vec<(usize, Step)>,
    pub(crate) go: Vec<(usize, Step)>,
}

/// What a scenario asks an image to have room for at once.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Needs {
    pub(crate) unread: u32,
    pub(crate) written: u32,
    pub(crate) window: u32,
}

impl Play {
    /// What a go handles, by which its count is told: all that lands and all that the program gives, and one where there is
    /// neither.
    pub(crate) fn together(&self) -> u32 {
        let counts = self.go.iter().map(|(_, step)| match step {
            Step::Lands {
                count, meanwhile, ..
            } => count.saturating_add(*meanwhile),
            Step::Gives {
                manner: Manner::Onward,
                ..
            } => 0,
            Step::Gives { count, .. } | Step::Writes { count, .. } => *count,
            Step::Asks { among, .. } => (*among).into(),
            _ => 0,
        });
        counts.sum::<u32>().max(1)
    }

    /// The most that a step asks of an image: the datagrams that lie unread, and the segments under way from us and to us.
    pub(crate) fn asks_for(&self) -> Needs {
        let steps = self.before.iter().chain(&self.go);
        steps.fold(Needs::default(), |most, (_, step)| match step {
            Step::Lands {
                what: What::Datagram,
                count,
                meanwhile,
                ..
            } => Needs {
                unread: most.unread.max(count.saturating_add(*meanwhile)),
                ..most
            },
            Step::Lands {
                what: What::Segment,
                count,
                ..
            } => Needs {
                window: most.window.max(*count),
                ..most
            },
            Step::Writes { count, .. } => Needs {
                written: most.written.max(*count),
                ..most
            },
            _ => most,
        })
    }

    pub(crate) fn does_give(&self) -> bool {
        let steps = self.before.iter().chain(&self.go);
        let mut gives = steps.filter(|(_, step)| matches!(step, Step::Gives { .. }));
        gives.next().is_some()
    }
}

/// Whether `scenario` is of a program that `plays` this role.
pub(crate) fn is_of(scenario: &Scenario, plays: &str) -> bool {
    let mut of = scenario.of.split(" , ");
    of.any(|of| of == plays || of == BOTH && [STATION, ACCESS_POINT].contains(&plays))
}

/// A number that one word says.
fn number<N: TryFrom<u64>>(word: &str) -> Option<N> {
    N::try_from(word.parse().ok()?).ok()
}

/// The one of the other side that `words` begin with, by the role that the program plays, and the words behind it.
fn who<'w>(
    words: &'w [&'w str],
    plays: &str,
) -> std::result::Result<Option<(u8, &'w [&'w str])>, &'static str> {
    match words {
        ["peer", "1", rest @ ..] => Ok(Some((0, rest))),
        ["client", _, ..] if plays != ACCESS_POINT => Err("a station has no clients"),
        ["client", at, rest @ ..] => {
            let at = number::<u8>(at).and_then(|at| at.checked_sub(1));
            let at = at.ok_or("the clients have their numbers from 1 on")?;
            Ok(Some((at, rest)))
        }
        _ => Ok(None),
    }
}

/// So many of something, of so many octets, and the words behind.
fn how_many<'w>(words: &'w [&'w str], whole: u32) -> Option<(u32, u32, &'w [&'w str])> {
    let [count, _, rest @ ..] = words else {
        return None;
    };
    let count = number(count)?;
    match rest {
        ["of", octets, "octets", rest @ ..] => Some((count, number(octets)?, rest)),
        rest => Some((count, whole, rest)),
    }
}

/// The words behind `<n> segments of stream 1`, and the number: the image has a seat for one stream.
fn segments<'w>(
    words: &'w [&'w str],
) -> std::result::Result<Option<(u32, &'w [&'w str])>, &'static str> {
    match words {
        [
            count,
            "segment" | "segments",
            "of",
            "stream",
            "1",
            rest @ ..,
        ] => {
            let count = number(count).ok_or("it is no number of segments")?;
            Ok(Some((count, rest)))
        }
        [_, "segment" | "segments", "of", "stream", ..] => Err("the image has one stream"),
        _ => Ok(None),
    }
}

/// What the line says, for a program that plays `plays` with so many `linked`.
fn step(line: &Line, plays: &str, linked: u8) -> std::result::Result<Step, &'static str> {
    const UNKNOWN: &str = "it is no step of a radio with its network";
    let words = line.words();
    let of_them = |at: u8| {
        if at < linked {
            Ok(at)
        } else {
            Err("there are not so many clients")
        }
    };
    match words.as_slice() {
        ["program", "reads"] => return Ok(Step::Reads),
        ["program", "ends", "stream", "1"] => return Ok(Step::ProgramEnds),
        ["air", "ends"] => return Ok(Step::AirEnds),
        ["expect", "the", "air", "is", "empty"] => return Ok(Step::AirIsEmpty),
        ["expect", "the", "address", "is", "leased"] if plays == STATION => {
            return Ok(Step::IsLeased);
        }
        ["expect", whom @ .., "has", "its", "acknowledgement"] => {
            return match who(whom, plays)? {
                Some((at, [])) => of_them(at).map(Step::IsAcknowledged),
                _ => Err(UNKNOWN),
            };
        }
        ["expect", "a", "beacon", rest @ ..] if plays == ACCESS_POINT => {
            let names = match rest {
                [] => Names::Nobody,
                ["that", "names", "everyone"] => Names::Everyone,
                ["that", "names", whom @ ..] => match who(whom, plays)? {
                    Some((at, [])) => Names::Client(of_them(at)?),
                    _ => return Err(UNKNOWN),
                },
                _ => return Err(UNKNOWN),
            };
            return Ok(Step::Beacon(names));
        }
        ["each", "client", "asks", "for", "an", "address"] if plays == ACCESS_POINT => {
            return Ok(Step::Asks {
                first: 0,
                among: linked,
            });
        }
        ["nobody", "has", "anything"] => return Ok(Step::Nothing),
        [many, unit, "pass"] => {
            let unit = match *unit {
                "us" => 1,
                "ms" => 1_000,
                "s" => 1_000_000,
                _ => return Err(UNKNOWN),
            };
            let micros = number::<u32>(many).and_then(|many| many.checked_mul(unit));
            return micros.map(Step::Passes).ok_or("it is no time that passes");
        }
        ["each", "client", "sends", what @ ..] if plays == ACCESS_POINT => {
            return match (what.get(1), how_many(what, WHOLE)) {
                (Some(&("datagram" | "datagrams")), Some((count, octets, ["by", "turns"]))) => {
                    Ok(Step::Lands {
                        first: 0,
                        among: linked,
                        meanwhile: 0,
                        what: What::Datagram,
                        count,
                        octets,
                        turn: Turn::Each,
                        order: Order::AsSent,
                    })
                }
                _ => Err(UNKNOWN),
            };
        }
        ["program", "sends", "on", what @ ..] => {
            let Some((count, octets, ["to", whom @ ..])) = how_many(what, WHOLE) else {
                return Err(UNKNOWN);
            };
            return match who(whom, plays)? {
                Some((at, [])) => Ok(Step::Gives {
                    manner: Manner::Onward,
                    count,
                    octets,
                    first: of_them(at)?,
                    among: 1,
                }),
                _ => Err(UNKNOWN),
            };
        }
        ["program", "sends", what @ ..] => {
            if let Some((count, rest)) = segments(what)? {
                let loss = match rest {
                    [] => Loss::Nothing,
                    [",", "the", "first", "lost"] => Loss::First,
                    [",", "the", "last", "lost"] => Loss::Last,
                    [",", "the", "last", "lost", "twice"] => Loss::LastTwice,
                    _ => return Err(UNKNOWN),
                };
                return Ok(Step::Writes { count, loss });
            }
            let is = what.get(1).copied();
            if !matches!(is, Some("datagram" | "datagrams")) {
                return Err(UNKNOWN);
            }
            let (count, octets, rest) = how_many(what, WHOLE).ok_or(UNKNOWN)?;
            let (manner, rest) = match rest {
                [rest @ .., ",", "without", "a", "stop"] => (Manner::WithoutAStop, rest),
                rest => (Manner::Once, rest),
            };
            let ["to", whom @ ..] = rest else {
                return Err("a program sends to somebody");
            };
            let (first, among) = match whom {
                ["each", "client", "by", "turns"] if plays == ACCESS_POINT => (0, linked),
                ["the", "first", among, "clients", "by", "turns"] if plays == ACCESS_POINT => {
                    let among = number::<u8>(among).filter(|among| *among != 0);
                    (0, among.ok_or(UNKNOWN)?)
                }
                ["everyone"] if plays == ACCESS_POINT => (EVERYONE, 1),
                whom => match who(whom, plays)? {
                    Some((at, [])) => (of_them(at)?, 1),
                    _ => return Err(UNKNOWN),
                },
            };
            return Ok(Step::Gives {
                manner,
                count,
                octets,
                first,
                among,
            });
        }
        _ => {}
    }
    let Some((from, does)) = who(&words, plays)? else {
        return Err(UNKNOWN);
    };
    let from = of_them(from)?;
    match does {
        ["sleeps"] if plays == ACCESS_POINT => Ok(Step::Sleeps(from)),
        ["wakes"] if plays == ACCESS_POINT => Ok(Step::Wakes(from)),
        ["asks", "for", "an", "address"] if plays == ACCESS_POINT => Ok(Step::Asks {
            first: from,
            among: 1,
        }),
        ["renews", "its", "address"] if plays == ACCESS_POINT => Ok(Step::Renews(from)),
        ["takes", "the", "address", "back"] if plays == STATION => Ok(Step::TakesBack),
        ["ends", "stream", "1"] => Ok(Step::Ends(from)),
        ["connects", "stream", "1"] => Ok(Step::Connects(from)),
        ["connects", "stream", _] => Err("the image has one stream"),
        ["sends", what @ ..] => {
            if let Some((count, rest)) = segments(what)? {
                let order = match rest {
                    [] => Order::AsSent,
                    [",", "the", "first", "lost"] => Order::FirstLost,
                    _ => return Err(UNKNOWN),
                };
                return Ok(Step::Lands {
                    first: from,
                    among: 1,
                    meanwhile: 0,
                    what: What::Segment,
                    count,
                    octets: TEXT,
                    turn: Turn::Each,
                    order,
                });
            }
            let (what, whole) = match what.get(1).copied() {
                Some("datagram" | "datagrams") => (What::Datagram, WHOLE),
                Some("echo" | "echoes") => (What::Echo, ECHOED),
                _ => return Err(UNKNOWN),
            };
            let (count, octets, rest) =
                how_many(does.get(1..).unwrap_or_default(), whole).ok_or(UNKNOWN)?;
            let (mut turn, mut order, mut meanwhile) = (Turn::Each, Order::AsSent, 0);
            let mut what = what;
            let rest = match rest {
                ["for", "client", ..] if what == What::Datagram => {
                    let Some((at, rest)) = who(rest.get(1..).unwrap_or_default(), plays)? else {
                        return Err(UNKNOWN);
                    };
                    what = What::ForAnother(of_them(at)?);
                    rest
                }
                rest => rest,
            };
            for said in rest
                .split(|word| *word == ",")
                .filter(|said| !said.is_empty())
            {
                match said {
                    ["the", "first", "last"] => order = Order::FirstLast,
                    ["and", more, "as", "the", "network", "takes", "the", "first"] => {
                        meanwhile = number(more).ok_or(UNKNOWN)?;
                    }
                    ["before", "the", "network", "has", "its", "turn"] => turn = Turn::BehindAll,
                    _ => return Err(UNKNOWN),
                }
            }
            Ok(Step::Lands {
                first: from,
                among: 1,
                meanwhile,
                what,
                count,
                octets,
                turn,
                order,
            })
        }
        _ => Err(UNKNOWN),
    }
}

/// The one stream, as it stands between two steps: whose it is, and which sides have said their end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Streams {
    of: u8,
    other: Side,
    program: Side,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Side {
    Speaks,
    Ended,
}

/// The stream behind `step`, where it was `stream` before it: none once both sides have ended it.
fn of_the_stream(
    step: &Step,
    stream: Option<Streams>,
) -> std::result::Result<Option<Streams>, &'static str> {
    const NOBODY: &str = "nobody connected the stream";
    let of_its_own = |from: u8| match stream {
        None => Err(NOBODY),
        Some(stream) if stream.of != from => Err("the stream is another's"),
        Some(stream) => Ok(stream),
    };
    let speaks = |side: Side| match side {
        Side::Speaks => Ok(()),
        Side::Ended => Err("who ended the stream says no more"),
    };
    let mut is = match step {
        Step::Connects(_) if stream.is_some() => return Err("the image has one stream"),
        Step::Connects(of) => Streams {
            of: *of,
            other: Side::Speaks,
            program: Side::Speaks,
        },
        Step::Lands {
            what: What::Segment,
            first: from,
            ..
        }
        | Step::Ends(from) => {
            let stream = of_its_own(*from)?;
            speaks(stream.other)?;
            stream
        }
        Step::IsAcknowledged(from) => of_its_own(*from)?,
        Step::Writes { .. } | Step::ProgramEnds => {
            let stream = stream.ok_or(NOBODY)?;
            speaks(stream.program)?;
            stream
        }
        _ => return Ok(stream),
    };
    match step {
        Step::Ends(_) => is.other = Side::Ended,
        Step::ProgramEnds => is.program = Side::Ended,
        _ => {}
    }
    let is_over = (is.other, is.program) == (Side::Ended, Side::Ended);
    Ok((!is_over).then_some(is))
}

/// `scenario`, with one number for each, for a program that plays `plays`.
///
/// # Errors
///
/// A line has a word that is none of the subject's, or one that the role has not: with the file, the line and why.
pub(crate) fn play(scenario: &Scenario, plays: &str) -> Result<Play> {
    let (plays, role) = match plays.strip_suffix(OF_BOTH) {
        Some(ACCESS_POINT) => (ACCESS_POINT, Role::AccessPointOfBoth),
        Some(_) => (STATION, Role::StationOfBoth),
        None => (plays, Role::Alone),
    };
    debug_assert!([ACCESS_POINT, STATION].contains(&plays));
    let (mut linked, mut beside) = (1, 1);
    let mut asked_for = AskedFor::Nothing;
    let mut lease = None;
    let mut beacons = None;
    for line in &scenario.there {
        match line.words().as_slice() {
            // Beside a station they are linked to the other role.
            ["clients", many] if role == Role::StationOfBoth => match number(many) {
                Some(many) => beside = many,
                None => return scenario.refuse(line.at, "it is no number of clients"),
            },
            ["each", "client", "is", "watched", rest @ ..] if plays == ACCESS_POINT => {
                asked_for = match rest {
                    [] => AskedFor::Watched,
                    [",", "and", "its", "agreement", "has", "a", "time"] => AskedFor::Timed,
                    _ => {
                        return scenario
                            .refuse(line.at, "it is nothing that a controller asks for");
                    }
                };
            }
            ["clients", _] if plays != ACCESS_POINT => {
                return scenario.refuse(line.at, "a station has no clients");
            }
            ["clients", many] => match number(many) {
                Some(many) if many != 0 => linked = many,
                _ => return scenario.refuse(line.at, "there is a client at the least"),
            },
            ["beacons", "with", "DTIM", _] if plays != ACCESS_POINT => {
                return scenario.refuse(line.at, "a station has no beacons");
            }
            ["beacons", "with", "DTIM", every] => match number(every) {
                Some(every) if every != 0 => beacons = Some(every),
                _ => return scenario.refuse(line.at, "every so many beacons is a DTIM's"),
            },
            ["address", "leased", "for", _, "s"] if plays != STATION => {
                return scenario.refuse(line.at, "an access point has its own address");
            }
            ["address", "leased", "for", seconds, "s"] => match number(seconds) {
                Some(seconds) if seconds != 0 => lease = Some(seconds),
                _ => return scenario.refuse(line.at, "a lease lasts for some seconds"),
            },
            _ => return scenario.refuse(line.at, "it is nothing that is there with a radio"),
        }
    }
    let steps = |lines: &[Line]| -> Result<Vec<(usize, Step)>> {
        let steps = lines.iter().map(|line| match step(line, plays, linked) {
            Ok(step) => Ok((line.at, step)),
            Err(why) => scenario.refuse(line.at, why),
        });
        steps.collect()
    };
    let play = Play {
        file: scenario.file.clone(),
        linked,
        beside,
        role,
        asked_for,
        way: if plays == ACCESS_POINT {
            Way::ToTheSystem
        } else {
            Way::FromTheSystem
        },
        lease,
        beacons,
        before: steps(&scenario.before)?,
        go: steps(&scenario.go)?,
    };
    for (at, step) in play.before.iter().chain(&play.go) {
        if lease.is_none() && matches!(step, Step::TakesBack | Step::IsLeased) {
            return scenario.refuse(*at, "the station has its own address");
        }
    }
    for (at, step) in play.before.iter().chain(&play.go) {
        if beacons.is_none() && matches!(step, Step::Beacon(_)) {
            return scenario.refuse(*at, "no beacons go");
        }
    }
    let behind = |steps: &[(usize, Step)], stream| {
        steps.iter().try_fold(stream, |stream, (at, step)| {
            of_the_stream(step, stream).or_else(|why| scenario.refuse(*at, why))
        })
    };
    let before = behind(&play.before, None)?;
    if behind(&play.go, before)? != before {
        let last = play.go.last().map_or(1, |(at, _)| *at);
        return scenario.refuse(last, "a go leaves the stream as it found it");
    }
    Ok(play)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(role: &str, there: &str, go: &str) -> Scenario {
        let text = format!("scenario a\nof {role}\nthere\n  {there}\ngo\n  {go}\n");
        Scenario::read("a.pass", &text).unwrap()
    }

    #[test]
    fn a_line_is_a_step_of_the_role() {
        for (role, line, step) in [
            (
                STATION,
                "peer 1 sends 24 datagrams, the first last, before the network has its turn",
                Step::Lands {
                    first: 0,
                    among: 1,
                    meanwhile: 0,
                    what: What::Datagram,
                    count: 24,
                    octets: WHOLE,
                    turn: Turn::BehindAll,
                    order: Order::FirstLast,
                },
            ),
            (
                ACCESS_POINT,
                "client 3 sends 1 echo of 1400 octets",
                Step::Lands {
                    first: 2,
                    among: 1,
                    meanwhile: 0,
                    what: What::Echo,
                    count: 1,
                    octets: 1_400,
                    turn: Turn::Each,
                    order: Order::AsSent,
                },
            ),
            (
                ACCESS_POINT,
                "program sends 8 datagrams of 1460 octets to each client by turns",
                Step::Gives {
                    manner: Manner::Once,
                    count: 8,
                    octets: 1_460,
                    first: 0,
                    among: 4,
                },
            ),
            (
                ACCESS_POINT,
                "program sends 8 datagrams to client 2",
                Step::Gives {
                    manner: Manner::Once,
                    count: 8,
                    octets: WHOLE,
                    first: 1,
                    among: 1,
                },
            ),
            (ACCESS_POINT, "client 1 sleeps", Step::Sleeps(0)),
            (STATION, "nobody has anything", Step::Nothing),
            (STATION, "300 ms pass", Step::Passes(300_000)),
        ] {
            let there = if role == STATION {
                "# nobody else"
            } else {
                "clients 4"
            };
            let play = play(&of(role, there, line), role).unwrap();
            assert_eq!(play.go, [(6, step)], "{line}");
        }
    }

    /// What a role or the subject has not is refused by its line before anything runs.
    #[test]
    fn a_word_that_is_none_of_the_role_s_is_refused() {
        for (role, there, go, says) in [
            (
                ACCESS_POINT,
                "clients 2",
                "expect a beacon that names client 1",
                "a.pass:6: no beacons go",
            ),
            (
                ACCESS_POINT,
                "beacons with DTIM 0",
                "air ends",
                "a.pass:4: every so many beacons is a DTIM's",
            ),
            (
                STATION,
                "# none",
                "expect the address is leased",
                "a.pass:6: the station has its own address",
            ),
            (
                ACCESS_POINT,
                "address leased for 120 s",
                "air ends",
                "a.pass:4: an access point has its own address",
            ),
            (
                STATION,
                "# none",
                "peer 1 sends 8 segments of stream 1",
                "a.pass:6: nobody connected the stream",
            ),
            (
                STATION,
                "# none",
                "program sends 8 segments of stream 2",
                "a.pass:6: the image has one stream",
            ),
            (
                STATION,
                "# none",
                "peer 1 connects stream 1",
                "a.pass:6: a go leaves the stream as it found it",
            ),
            (STATION, "# none", "9000 s pass", "a.pass:6: it is no time"),
            (
                STATION,
                "clients 2",
                "air ends",
                "a.pass:4: a station has no clients",
            ),
            (
                STATION,
                "# none",
                "client 1 sleeps",
                "a.pass:6: a station has no clients",
            ),
            (
                STATION,
                "# none",
                "peer 1 sleeps",
                "a.pass:6: it is no step",
            ),
            (
                ACCESS_POINT,
                "clients 2",
                "client 3 sends 1 echo",
                "a.pass:6: there are not so many",
            ),
            (
                ACCESS_POINT,
                "a microwave",
                "air ends",
                "a.pass:4: it is nothing that is there",
            ),
            (
                ACCESS_POINT,
                "clients 2",
                "client 1 sends 1 echo, at once",
                "a.pass:6: it is no step",
            ),
        ] {
            let refused = play(&of(role, there, go), role).unwrap_err().to_string();
            assert!(refused.starts_with(says), "{refused}");
        }
    }

    /// Beside a station of both the clients are the other role's, and its own are an access point's; `of both` is of the two that
    /// are alone.
    #[test]
    fn a_role_of_both_stands_beside_the_other() {
        let text = "scenario a\nof access point , station of both, access point of both\nthere\n  clients 4\ngo\n  peer 1 sends 1 datagram\n";
        let scenario = Scenario::read("a.pass", text).unwrap();
        let of = |plays: &str| {
            assert!(is_of(&scenario, plays), "{plays}");
            let play = play(&scenario, plays).unwrap();
            (play.role, play.linked, play.beside, play.way)
        };
        let (up, down) = (Way::ToTheSystem, Way::FromTheSystem);
        assert_eq!(of(ACCESS_POINT), (Role::Alone, 4, 1, up));
        assert_eq!(
            of("access point of both"),
            (Role::AccessPointOfBoth, 4, 1, up)
        );
        assert_eq!(of("station of both"), (Role::StationOfBoth, 1, 4, down));
        assert!(!is_of(&scenario, STATION));
        let both = Scenario::read("a.pass", "scenario a\nof both\ngo\n  air ends\n").unwrap();
        let of_both = ROLES.map(|plays| is_of(&both, plays));
        assert_eq!(of_both, [true, true, false, false]);
    }

    /// The stream is of the one who connected it, and its frames go the way of the role.
    #[test]
    fn a_stream_is_of_who_connected_it() {
        let text = |who: &str| {
            format!(
                "scenario a\nof access point\nthere\n  clients 2\nbefore\n  client 2 connects stream 1\ngo\n  \
                 {who} sends 8 segments of stream 1, the first lost\n"
            )
        };
        let read = |who: &str| play(&Scenario::read("a.pass", &text(who)).unwrap(), ACCESS_POINT);
        let of_it = read("client 2").unwrap();
        assert_eq!((of_it.way, of_it.together()), (Way::ToTheSystem, 8));
        assert!(matches!(
            of_it.go[0].1,
            Step::Lands {
                first: 1,
                what: What::Segment,
                order: Order::FirstLost,
                ..
            }
        ));
        let why = read("client 1").unwrap_err().to_string();
        assert_eq!(why, "a.pass:8: the stream is another's");
        let of_a_station = play(&of(STATION, "# none", "air ends"), STATION).unwrap();
        assert_eq!(of_a_station.way, Way::FromTheSystem);
    }

    /// A go may open a stream if it ends it, by both sides; and a side that ended says no more.
    #[test]
    fn who_ended_a_stream_says_no_more() {
        let why = |go: &str| {
            let text = format!("scenario a\nof station\ngo\n  peer 1 connects stream 1\n{go}");
            let scenario = Scenario::read("a.pass", &text).unwrap();
            play(&scenario, STATION).err().map(|why| why.to_string())
        };
        let ends = ["  peer 1 ends stream 1\n", "  program ends stream 1\n"];
        assert_eq!(why(&ends.concat()), None);
        let left = "a.pass:5: a go leaves the stream as it found it";
        assert_eq!(why(ends[0]).as_deref(), Some(left));
        let no_more = "a.pass:6: who ended the stream says no more";
        for (end, says) in [
            (ends[0], "  peer 1 sends 1 segment of stream 1\n"),
            (ends[1], "  program sends 1 segment of stream 1\n"),
        ] {
            assert_eq!(why(&[end, says].concat()).as_deref(), Some(no_more));
        }
    }

    /// The scenarios of the tree, which are the subject here.
    const ROLES: [&str; 4] = [
        STATION,
        ACCESS_POINT,
        "station of both",
        "access point of both",
    ];
    const TREE: [(&str, &str); 38] = [
        (
            "a-beacon-for-a-sleeper.pass",
            include_str!("../../scenarios/a-beacon-for-a-sleeper.pass"),
        ),
        (
            "a-beacon.pass",
            include_str!("../../scenarios/a-beacon.pass"),
        ),
        (
            "a-connection-that-we-end.pass",
            include_str!("../../scenarios/a-connection-that-we-end.pass"),
        ),
        (
            "a-connection.pass",
            include_str!("../../scenarios/a-connection.pass"),
        ),
        (
            "a-lease-given.pass",
            include_str!("../../scenarios/a-lease-given.pass"),
        ),
        (
            "a-lease-kept.pass",
            include_str!("../../scenarios/a-lease-kept.pass"),
        ),
        (
            "a-lease-renewed.pass",
            include_str!("../../scenarios/a-lease-renewed.pass"),
        ),
        (
            "a-lease-taken-back.pass",
            include_str!("../../scenarios/a-lease-taken-back.pass"),
        ),
        (
            "an-acknowledgement-waits.pass",
            include_str!("../../scenarios/an-acknowledgement-waits.pass"),
        ),
        ("an-echo.pass", include_str!("../../scenarios/an-echo.pass")),
        ("echoes.pass", include_str!("../../scenarios/echoes.pass")),
        (
            "nothing-with-clients.pass",
            include_str!("../../scenarios/nothing-with-clients.pass"),
        ),
        ("nothing.pass", include_str!("../../scenarios/nothing.pass")),
        (
            "received-as-a-stream.pass",
            include_str!("../../scenarios/received-as-a-stream.pass"),
        ),
        (
            "received-as-datagrams.pass",
            include_str!("../../scenarios/received-as-datagrams.pass"),
        ),
        (
            "received-behind-a-hole.pass",
            include_str!("../../scenarios/received-behind-a-hole.pass"),
        ),
        (
            "received-behind.pass",
            include_str!("../../scenarios/received-behind.pass"),
        ),
        (
            "received-by-turns.pass",
            include_str!("../../scenarios/received-by-turns.pass"),
        ),
        (
            "received-for-another-client.pass",
            include_str!("../../scenarios/received-for-another-client.pass"),
        ),
        (
            "received-from-one.pass",
            include_str!("../../scenarios/received-from-one.pass"),
        ),
        (
            "received-meanwhile.pass",
            include_str!("../../scenarios/received-meanwhile.pass"),
        ),
        (
            "received-with-a-loss.pass",
            include_str!("../../scenarios/received-with-a-loss.pass"),
        ),
        (
            "received.pass",
            include_str!("../../scenarios/received.pass"),
        ),
        (
            "relayed-by-a-program.pass",
            include_str!("../../scenarios/relayed-by-a-program.pass"),
        ),
        (
            "sent-again-by-time.pass",
            include_str!("../../scenarios/sent-again-by-time.pass"),
        ),
        (
            "sent-as-a-stream.pass",
            include_str!("../../scenarios/sent-as-a-stream.pass"),
        ),
        (
            "sent-as-datagrams.pass",
            include_str!("../../scenarios/sent-as-datagrams.pass"),
        ),
        (
            "sent-beside-sleepers.pass",
            include_str!("../../scenarios/sent-beside-sleepers.pass"),
        ),
        (
            "sent-by-agreements-of-a-time.pass",
            include_str!("../../scenarios/sent-by-agreements-of-a-time.pass"),
        ),
        (
            "sent-by-turns.pass",
            include_str!("../../scenarios/sent-by-turns.pass"),
        ),
        (
            "sent-to-a-sleeper.pass",
            include_str!("../../scenarios/sent-to-a-sleeper.pass"),
        ),
        (
            "sent-to-everyone.pass",
            include_str!("../../scenarios/sent-to-everyone.pass"),
        ),
        (
            "sent-to-one.pass",
            include_str!("../../scenarios/sent-to-one.pass"),
        ),
        (
            "sent-to-watched-clients.pass",
            include_str!("../../scenarios/sent-to-watched-clients.pass"),
        ),
        (
            "sent-with-a-loss.pass",
            include_str!("../../scenarios/sent-with-a-loss.pass"),
        ),
        (
            "sent-with-its-last-lost.pass",
            include_str!("../../scenarios/sent-with-its-last-lost.pass"),
        ),
        (
            "sent-without-a-stop.pass",
            include_str!("../../scenarios/sent-without-a-stop.pass"),
        ),
        ("sent.pass", include_str!("../../scenarios/sent.pass")),
    ];

    /// A word comes with the case that needs it: each step, and each way of it, stands in a scenario of the tree.
    #[test]
    fn no_word_is_without_a_scenario_that_uses_it() {
        let mut steps = Vec::new();
        for (file, text) in TREE {
            let scenario = Scenario::read(file, text).unwrap();
            for role in ROLES {
                if is_of(&scenario, role) {
                    for (_, one) in scenario.choices() {
                        let play = play(&one, role).unwrap();
                        steps.extend(play.before.into_iter().chain(play.go).map(|(_, step)| step));
                    }
                }
            }
        }
        let used = |is: fn(&Step) -> bool| assert!(steps.iter().any(is));
        used(|step| {
            matches!(
                step,
                Step::Lands {
                    what: What::Datagram,
                    ..
                }
            )
        });
        used(|step| {
            matches!(
                step,
                Step::Lands {
                    what: What::Echo,
                    ..
                }
            )
        });
        used(|step| {
            matches!(
                step,
                Step::Lands {
                    turn: Turn::BehindAll,
                    ..
                }
            )
        });
        used(|step| {
            matches!(
                step,
                Step::Lands {
                    order: Order::FirstLast,
                    ..
                }
            )
        });
        used(|step| matches!(step, Step::Gives { among: 1, .. }));
        used(|step| matches!(step, Step::Gives { among: 2.., .. }));
        used(|step| {
            matches!(
                step,
                Step::Lands {
                    what: What::Segment,
                    ..
                }
            )
        });
        used(|step| {
            matches!(
                step,
                Step::Lands {
                    order: Order::FirstLost,
                    ..
                }
            )
        });
        used(|step| matches!(step, Step::Connects(_)));
        used(|step| {
            matches!(
                step,
                Step::Writes {
                    loss: Loss::Nothing,
                    ..
                }
            )
        });
        used(|step| {
            matches!(
                step,
                Step::Writes {
                    loss: Loss::First,
                    ..
                }
            )
        });
        used(|step| {
            matches!(
                step,
                Step::Writes {
                    loss: Loss::Last,
                    ..
                }
            )
        });
        used(|step| {
            matches!(
                step,
                Step::Writes {
                    loss: Loss::LastTwice,
                    ..
                }
            )
        });
        used(|step| matches!(step, Step::ProgramEnds));
        used(|step| matches!(step, Step::Ends(_)));
        used(|step| matches!(step, Step::IsAcknowledged(_)));
        used(|step| matches!(step, Step::Reads));
        used(|step| matches!(step, Step::AirEnds));
        used(|step| matches!(step, Step::AirIsEmpty));
        used(|step| matches!(step, Step::Sleeps(_)));
        used(|step| matches!(step, Step::Wakes(_)));
        used(|step| matches!(step, Step::Passes(_)));
        used(|step| matches!(step, Step::Nothing));
        used(|step| matches!(step, Step::Lands { among: 2.., .. }));
        used(|step| matches!(step, Step::Lands { meanwhile: 1.., .. }));
        used(|step| {
            matches!(
                step,
                Step::Lands {
                    what: What::ForAnother(_),
                    ..
                }
            )
        });
        used(|step| {
            matches!(
                step,
                Step::Gives {
                    manner: Manner::Onward,
                    ..
                }
            )
        });
        used(|step| {
            matches!(
                step,
                Step::Gives {
                    manner: Manner::WithoutAStop,
                    ..
                }
            )
        });
        used(|step| matches!(step, Step::Asks { among: 1, .. }));
        used(|step| matches!(step, Step::Asks { among: 2.., .. }));
        used(|step| matches!(step, Step::Renews(_)));
        used(|step| matches!(step, Step::TakesBack));
        used(|step| matches!(step, Step::IsLeased));
        used(|step| matches!(step, Step::Beacon(Names::Nobody)));
        used(|step| matches!(step, Step::Beacon(Names::Client(_))));
        used(|step| matches!(step, Step::Beacon(Names::Everyone)));
        used(|step| {
            matches!(
                step,
                Step::Gives {
                    first: EVERYONE,
                    ..
                }
            )
        });
    }
}
