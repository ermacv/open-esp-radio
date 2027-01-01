//! The first subject of the scenarios: a radio with its network, a station's or an access point's. Its words, and what each is for
//! the application in the interpreter, the other side and the air.

use crate::Result;
use crate::scenario::{Line, Scenario};

/// Whom a scenario is of, as it says it.
pub(crate) const BOTH: &str = "both";
const ACCESS_POINT: &str = "access point";
const STATION: &str = "station";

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
    InOrder,
    /// The first was lost, and comes behind the others.
    FirstLast,
}

/// A step: a line in the subject's own terms. A station is told by its place, from nought.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Step {
    Lands {
        from: u8,
        what: What,
        count: u32,
        octets: u32,
        turn: Turn,
        order: Order,
    },
    /// To `first`, and by turns among so many.
    Gives {
        count: u32,
        octets: u32,
        first: u8,
        among: u8,
    },
    Reads,
    AirEnds,
    /// The air had nothing to take.
    AirIsEmpty,
    Sleeps(u8),
    Wakes(u8),
    /// So many microseconds pass.
    Passes(u32),
    Nothing,
}

/// A scenario in the subject's terms, with the line of each step.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Play {
    pub(crate) file: String,
    /// The stations that are linked.
    pub(crate) linked: u8,
    pub(crate) before: Vec<(usize, Step)>,
    pub(crate) go: Vec<(usize, Step)>,
}

impl Play {
    /// What a go handles, by which its count is told: all that lands and all that the program gives, and one where there is
    /// neither.
    pub(crate) fn together(&self) -> u32 {
        let counts = self.go.iter().map(|(_, step)| match step {
            Step::Lands { count, .. } | Step::Gives { count, .. } => *count,
            _ => 0,
        });
        counts.sum::<u32>().max(1)
    }

    pub(crate) fn does_give(&self) -> bool {
        let steps = self.before.iter().chain(&self.go);
        let mut gives = steps.filter(|(_, step)| matches!(step, Step::Gives { .. }));
        gives.next().is_some()
    }
}

/// Whether `scenario` is of a program that `plays` this role.
pub(crate) fn is_of(scenario: &Scenario, plays: &str) -> bool {
    scenario.of == plays || scenario.of == BOTH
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
        ["air", "ends"] => return Ok(Step::AirEnds),
        ["expect", "the", "air", "is", "empty"] => return Ok(Step::AirIsEmpty),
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
        ["program", "sends", what @ ..] => {
            let is = what.get(1).copied();
            if !matches!(is, Some("datagram" | "datagrams")) {
                return Err(UNKNOWN);
            }
            let (count, octets, rest) = how_many(what, WHOLE).ok_or(UNKNOWN)?;
            let ["to", whom @ ..] = rest else {
                return Err("a program sends to somebody");
            };
            let (first, among) = match whom {
                ["each", "client", "by", "turns"] if plays == ACCESS_POINT => (0, linked),
                whom => match who(whom, plays)? {
                    Some((at, [])) => (of_them(at)?, 1),
                    _ => return Err(UNKNOWN),
                },
            };
            return Ok(Step::Gives {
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
        ["sends", what @ ..] => {
            let (what, whole) = match what.get(1).copied() {
                Some("datagram" | "datagrams") => (What::Datagram, WHOLE),
                Some("echo" | "echoes") => (What::Echo, ECHOED),
                _ => return Err(UNKNOWN),
            };
            let (count, octets, rest) =
                how_many(does.get(1..).unwrap_or_default(), whole).ok_or(UNKNOWN)?;
            let (mut turn, mut order) = (Turn::Each, Order::InOrder);
            for said in rest
                .split(|word| *word == ",")
                .filter(|said| !said.is_empty())
            {
                match said {
                    ["the", "first", "last"] => order = Order::FirstLast,
                    ["before", "the", "network", "has", "its", "turn"] => turn = Turn::BehindAll,
                    _ => return Err(UNKNOWN),
                }
            }
            Ok(Step::Lands {
                from,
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

/// `scenario`, with one number for each, for a program that plays `plays`.
///
/// # Errors
///
/// A line has a word that is none of the subject's, or one that the role has not: with the file, the line and why.
pub(crate) fn play(scenario: &Scenario, plays: &str) -> Result<Play> {
    debug_assert!([ACCESS_POINT, STATION].contains(&plays));
    let mut linked = 1;
    for line in &scenario.there {
        match line.words().as_slice() {
            ["clients", _] if plays != ACCESS_POINT => {
                return scenario.refuse(line.at, "a station has no clients");
            }
            ["clients", many] => match number(many) {
                Some(many) if many != 0 => linked = many,
                _ => return scenario.refuse(line.at, "there is a client at the least"),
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
    Ok(Play {
        file: scenario.file.clone(),
        linked,
        before: steps(&scenario.before)?,
        go: steps(&scenario.go)?,
    })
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
                    from: 0,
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
                    from: 2,
                    what: What::Echo,
                    count: 1,
                    octets: 1_400,
                    turn: Turn::Each,
                    order: Order::InOrder,
                },
            ),
            (
                ACCESS_POINT,
                "program sends 8 datagrams of 1460 octets to each client by turns",
                Step::Gives {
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

    /// The scenarios of the tree, which are the subject here.
    const TREE: [(&str, &str); 6] = [
        ("an-echo.pass", include_str!("../../scenarios/an-echo.pass")),
        ("echoes.pass", include_str!("../../scenarios/echoes.pass")),
        ("nothing.pass", include_str!("../../scenarios/nothing.pass")),
        (
            "received-behind-a-hole.pass",
            include_str!("../../scenarios/received-behind-a-hole.pass"),
        ),
        (
            "sent-by-turns.pass",
            include_str!("../../scenarios/sent-by-turns.pass"),
        ),
        (
            "sent-to-a-sleeper.pass",
            include_str!("../../scenarios/sent-to-a-sleeper.pass"),
        ),
    ];

    /// A word comes with the case that needs it: each step, and each way of it, stands in a scenario of the tree.
    #[test]
    fn no_word_is_without_a_scenario_that_uses_it() {
        let mut steps = Vec::new();
        for (file, text) in TREE {
            let scenario = Scenario::read(file, text).unwrap();
            for role in [STATION, ACCESS_POINT] {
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
        used(|step| matches!(step, Step::Reads));
        used(|step| matches!(step, Step::AirEnds));
        used(|step| matches!(step, Step::AirIsEmpty));
        used(|step| matches!(step, Step::Sleeps(_)));
        used(|step| matches!(step, Step::Wakes(_)));
        used(|step| matches!(step, Step::Passes(_)));
        used(|step| matches!(step, Step::Nothing));
    }
}
