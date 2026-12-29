//! The ESP32-S31's Wi-Fi port under the data engine, on three boards of one image: an access point
//! and its two stations. Frames each way, open and sealed, each chain counted by how its end was
//! found, keys renewed under traffic, and a second start. See the README.
#![forbid(unsafe_code)]

use std::time::Duration;

use oer_hil_host_harness::{Case, Cx, Failure, Group, Role, Scenario, check};
use oer_hil_services_wifi_port::{
    Agree, Agreed, AskLines, AskStart, BEACON_MICROS, Beacons, BringUp, BroughtUp, BssStarted,
    Category, ChannelWatched, End, EndInterface, EndRelay, Ending, FromPeer, Gather, Gathered,
    GroupHeard, GroupSent, HearGroup, Hears, Interface, InterfaceEnded, Join, Joined, Key, Leave,
    Left, Lines, LinesTaken, Listen, Listening, Move, MoveUnder, Moved, MovedUnder, Pace, Ping,
    Pinged, Probe, Probed, Protection, Queues, Rate, RateSet, Received, Refusal, Reinstall,
    Reinstalled, Relay, Relayed, Relays, Renew, Renewed, Request, Send, SendGroup, Sent, SetRate,
    Settled, Sizes, StartBss, Started, Stay, Stop, Stopped, Stream, Streamed, Take, Taken,
    TakenBack, Traffic, WatchChannel, Watched, Way as Ends, Weaken, Weakened, Window,
};
use oer_protocols_hil_protocol::{self as evidence, BootEvidence, GetBootStatus};
use oer_protocols_host_link_wire::{Level, Service as _, base::SetLevels};

const AP: &str = "ap";
/// The stations, in the order of their numbers at the access point.
const STATIONS: [&str; 2] = ["b", "c"];
const IMAGE: &str = "esp32s31-port";
const ROLES: &[Role] = &[
    Role::new(AP, IMAGE, &[Request::KEYS]),
    Role::new("b", IMAGE, &[Request::KEYS]),
    Role::new("c", IMAGE, &[Request::KEYS]),
];
const SCENARIO: Scenario = Scenario::with_roles("wifi-port", ROLES).using_air_exclusively();

/// A measure: of an access point whose buffers hold half a frame.
const HALVES: [Case; 1] = [Case {
    name: "other-causes-halves",
    run: other_causes_halves,
}];

const CASES: [Case; 27] = [
    Case {
        name: "other-causes-lost",
        run: other_causes_lost,
    },
    Case {
        name: "other-causes",
        run: other_causes,
    },
    Case {
        name: "sixteen",
        run: sixteen,
    },
    Case {
        name: "unanswered",
        run: unanswered,
    },
    Case {
        name: "he",
        run: he_row,
    },
    Case {
        name: "halves",
        run: halves,
    },
    Case {
        name: "ends",
        run: ends,
    },
    Case {
        name: "sizes",
        run: sizes,
    },
    Case {
        name: "gathers",
        run: gathers,
    },
    Case {
        name: "bring-up",
        run: bring_up,
    },
    Case {
        name: "each-way",
        run: each_way,
    },
    Case {
        name: "sealed",
        run: sealed,
    },
    Case {
        name: "key-change",
        run: key_change,
    },
    Case {
        name: "open-behind-sealed",
        run: open_behind_sealed,
    },
    Case {
        name: "beacons",
        run: beacons,
    },
    Case {
        name: "beacons-under-load",
        run: beacons_under_load,
    },
    Case {
        name: "first-chains",
        run: first_chains,
    },
    Case {
        name: "relay",
        run: relay,
    },
    Case {
        name: "moves",
        run: moves,
    },
    Case {
        name: "move-under-a-stream",
        run: move_under_a_stream,
    },
    Case {
        name: "two-queues",
        run: two_queues,
    },
    Case {
        name: "aggregates",
        run: aggregates,
    },
    Case {
        name: "move-on-a-busy-channel",
        run: move_on_a_busy_channel,
    },
    Case {
        name: "lines",
        run: lines,
    },
    Case {
        name: "ends-under-a-stream",
        run: ends_under_a_stream,
    },
    // The last two: they end the runs of all three.
    Case {
        name: "second-start",
        run: second_start,
    },
    Case {
        name: "second-installation",
        run: second_installation,
    },
];

/// The cases of `b` built as both, a station of `ap`'s network and the access point of `c`'s: the
/// cases above run with that build of it too, its station alone in use.
const BOTH: [Case; 5] = [
    Case {
        name: "both-roles",
        run: both_roles,
    },
    Case {
        name: "probe-requests",
        run: probe_requests,
    },
    Case {
        name: "scans",
        run: scans,
    },
    Case {
        name: "one-key-id",
        run: one_key_id,
    },
    Case {
        name: "one-interface-ends",
        run: one_interface_ends,
    },
];

/// The frames of one way of a case.
const FRAMES: u16 = 200;
/// The frames to a group of a row, and the Probe Requests of the case of them.
const GROUP_FRAMES: u16 = 50;
/// The renewals under each stream.
const RENEWALS: u16 = 10;
/// The streams.
const STREAMS: u16 = 6;
/// The times that each station sends [`FRAMES`] frames through the access point.
const RELAYS: u16 = 5;
/// The pace of each. The access point sends as often as both together, and has one chain on the air:
/// two stations that leave no pause take most of the air from it.
const RELAY_PACE: Pace = Pace::Every { micros: 2_000 };
/// The most that others may use of the channel before a relay, in percent of the time. A calm one was
/// busy for 3 to 8 in 34 looks; under one station that sends a frame in 2 ms 11, in 1 ms 16 and in
/// 0.5 ms 28. A relay takes 24 to 32 itself. A pause of 17 ms alone is not seen so: the frames that
/// may wait are for it.
const BUSY_PERCENT: u32 = 20;
/// The number of a station's first frame there: no frame of one has a number of the other's.
const RELAYED_FROM: [u16; 2] = [0, 10_000];
/// The frames under which a link ends.
const LEAVE_UNDER: u16 = 40;
/// The times that each interface of a radio that is both ends and begins again.
const TURNS: u16 = 5;
/// The frames that such a radio sends to a peer of its other interface meanwhile.
const BESIDE: u16 = 40;
/// The pace of that peer's own frames, [`FRAMES`] of them in 0.8 s: they last over an end and a new
/// beginning.
const BESIDE_PACE: Pace = Pace::Every { micros: 4_000 };
/// The times that the access point ends in each way under a stream.
const ENDS: u16 = 3;
/// The frames that come before each end. Both stations send at [`RELAY_PACE`], 400 frames in 0.4 s,
/// so the stream lasts over the next start's bootstrap.
const ENDS_BEHIND: u16 = 60;
/// What the software's reset of the harts' system reads as, and `mcause`'s exception code of an
/// illegal instruction, its lower twelve bits under the CLIC (RISC-V Privileged ISA, `mcause`).
const SOFTWARE: u8 = 0x03;
const CAUSE: u32 = 0xfff;
const ILLEGAL_INSTRUCTION: u32 = 2;
/// A start: the PHY's registration is most of it.
const BRING_UP: Duration = Duration::from_secs(20);
/// Any other command, the longest a [`Send`] whose every frame meets its lifetime.
const STEP: Duration = Duration::from_secs(20);
/// The rate of a beacon, in kb/s: that of the network's own frames, which the probe's leaves at OFDM's
/// slowest.
const BEACON_KBPS: u32 = 6_000;
/// The signal over the noise of a board on the same table, in dB: a beacon is received at more than
/// nothing, and no board sends more than 20 dBm over a floor that is no lower than -100.
const OVER_NOISE: std::ops::RangeInclusive<i8> = 1..=120;
/// How long a BSS beacons before a frame of data goes: some three beacons.
const FIRST_BEACONS: Duration = Duration::from_millis(300);
/// How long a BSS beacons for the case of its beacons: some fourteen of them.
const BEACONING: Duration = Duration::from_millis(1_500);
/// How many of them a station hears at the least.
const BEACONS_HEARD: u16 = 8;
/// How long each load of an access point lasts, some forty beacons, and how many fall due in it at the
/// least.
const LOADED: Duration = Duration::from_secs(4);
const LOADED_DUE: u64 = 35;
/// How much later a beacon may go in the mean than one of an access point that sends nothing, in
/// microseconds: a frame of voice of some 2.2 ms at 1 Mb/s, an aggregate of the window's sixteen frames
/// of some 0.31 ms each at HT MCS 0, each with its answer. The probe lends buffers for five of them,
/// so the second is loose. The latest of each row is a measure alone: the stand's neighbours use the
/// channel too.
const LATER_BY_VOICE: u32 = 2_700;
const LATER_BY_AGGREGATES: u32 = 5_500;
/// A pause behind a stop, far above the time that the probe's RF stays open with nobody needing it,
/// five milliseconds: the PHY lets the modem's clocks go in it.
const RF_CLOSED: Duration = Duration::from_millis(500);

fn main() -> oer_hil_host_harness::Main {
    let [both, _] = STATIONS;
    oer_hil_host_harness::main(
        &SCENARIO,
        &[
            Group::for_role(AP, &["access-point"], &CASES),
            Group::for_role(both, &["both"], &BOTH),
            Group::for_role(AP, &["halves"], &HALVES),
        ],
    )
}

/// Keep `value` as the measure `name` of `role`.
fn keep(cx: &mut Cx<'_>, role: &str, name: &str, value: &impl serde::Serialize) {
    cx.measure(
        format!("{role}/{name}"),
        serde_json::to_value(value).unwrap_or_default(),
    );
}

/// The addresses of a board's two interfaces.
#[derive(Clone, Copy)]
struct Own {
    station: [u8; 6],
    access_point: [u8; 6],
}

/// Start `role`'s radio; its addresses.
fn start(cx: &mut Cx<'_>, role: &str) -> Result<Own, Failure> {
    match cx.device(role)?.call(BringUp {}, BRING_UP)? {
        BroughtUp::Up {
            station,
            access_point,
            port_octets,
            engine_octets,
            start_micros,
        } => {
            keep(cx, role, "port-octets", &port_octets);
            keep(cx, role, "engine-octets", &engine_octets);
            keep(cx, role, "start-micros", &start_micros);
            Ok(Own {
                station,
                access_point,
            })
        }
        other => Err(Failure::Fail(format!("{role}: bring-up: {other:?}"))),
    }
}

/// Every board.
fn boards() -> impl Iterator<Item = &'static str> {
    [AP].into_iter().chain(STATIONS)
}

/// The access point's number of each station, with the station.
fn numbered() -> impl Iterator<Item = (u8, &'static str)> {
    (0..).zip(STATIONS)
}

fn join(cx: &mut Cx<'_>, role: &str, asked: Join) -> Result<(), Failure> {
    match cx.device(role)?.call(asked, STEP)? {
        Joined::Joined => Ok(()),
        other @ Joined::Refused(_) => Err(Failure::Fail(format!("{role}: join: {other:?}"))),
    }
}

/// Start every board, and link each station with the access point, both sides alike.
fn meet(cx: &mut Cx<'_>, protection: Protection) -> Result<(), Failure> {
    meet_as(cx, protection, protection).map(|_| ())
}

/// The boards' addresses.
struct Addresses {
    ap: [u8; 6],
    stations: Vec<[u8; 6]>,
}

/// Start every board, and link each station with the access point, each side with its protection.
fn meet_as(cx: &mut Cx<'_>, ap: Protection, stations: Protection) -> Result<Addresses, Failure> {
    let access_point = start(cx, AP)?.access_point;
    let mut addresses = Addresses {
        ap: access_point,
        stations: Vec::new(),
    };
    for (at, station) in numbered() {
        let peer = start(cx, station)?.station;
        addresses.stations.push(peer);
        join(
            cx,
            AP,
            Join {
                at,
                peer,
                protection: ap,
                traffic: Traffic::Plain,
            },
        )?;
        join(
            cx,
            station,
            Join {
                at: 0,
                peer: access_point,
                protection: stations,
                traffic: Traffic::Plain,
            },
        )?;
    }
    Ok(addresses)
}

/// Every board afresh.
fn boot(cx: &mut Cx<'_>) -> Result<(), Failure> {
    for role in boards() {
        cx.device(role)?.reset()?;
    }
    Ok(())
}

/// Every board afresh, met.
fn afresh(cx: &mut Cx<'_>, protection: Protection) -> Result<(), Failure> {
    boot(cx)?;
    meet(cx, protection)
}

fn renew(cx: &mut Cx<'_>, role: &str, at: u8, key: Key) -> Result<(), Failure> {
    match cx.device(role)?.call(Renew { at, key }, STEP)? {
        Renewed::Renewed => Ok(()),
        other @ Renewed::Refused(_) => Err(Failure::Fail(format!("{role}: renew: {other:?}"))),
    }
}

fn take(cx: &mut Cx<'_>, role: &str) -> Result<Received, Failure> {
    match cx.device(role)?.call(Take {}, STEP)? {
        Taken::Taken(received) => Ok(received),
        other @ Taken::Refused(_) => Err(Failure::Fail(format!("{role}: take: {other:?}"))),
    }
}

/// The settled chains of `sent`, or how it failed.
fn settled(role: &str, sent: Sent) -> Result<Settled, Failure> {
    match sent {
        Sent::Sent(settled) => Ok(settled),
        other => Err(Failure::Fail(format!("{role}: send: {other:?}"))),
    }
}

/// Every chain settled behind an end that the handler had counted.
const fn by_their_interrupts(settled: &Settled) -> bool {
    settled.by_interrupt == FRAMES && settled.otherwise == 0
}

/// The first frame that came is the first that was sent, `first`, where each of `frames` was acknowledged:
/// with one lost, `settled` does not tell which.
fn begins(settled: &Settled, frames: u16, of: &FromPeer, first: u16) -> bool {
    settled.acknowledged < frames || of.first == Some(first)
}

/// A way: the sender and its number for the receiver, the receiver and its number for the sender.
type Way<'a> = ((&'a str, u8), (&'a str, u8));

/// `FRAMES` frames of one board to another, numbered from `first`: every chain settled at its own
/// interrupt, every acknowledged frame given whole to the network of the right peer.
fn one_way(
    cx: &mut Cx<'_>,
    ((from, to_number), (to, from_number)): Way<'_>,
    first: u16,
    name: &str,
) -> Result<(), Failure> {
    take(cx, to)?;
    let sent = cx.device(from)?.call(
        Send {
            to: to_number,
            first,
            frames: FRAMES,
            pace: Pace::AtOnce,
            category: Category::BestEffort,
        },
        STEP,
    )?;
    let received = take(cx, to)?;
    keep(cx, from, &format!("{name}/sent-to-{to}"), &sent);
    keep(cx, to, &format!("{name}/received-from-{from}"), &received);
    let settled = settled(from, sent)?;
    let at = usize::from(from_number);
    let of = received.from.get(at).copied().unwrap_or_default();
    let elsewhere = received
        .from
        .iter()
        .enumerate()
        .any(|(peer, counts)| peer != at && *counts != FromPeer::default());
    check(
        by_their_interrupts(&settled)
            // A frame whose acknowledgement was lost was received too.
            && (settled.acknowledged..=FRAMES)
                .contains(&of.whole)
            // The air loses some, a deaf board all.
            && settled.acknowledged >= const { FRAMES / 2 }
            && begins(&settled, FRAMES, &of, first)
            && of.mismatched == 0
            && !elsewhere
            && received.earlier_key == 0
            && !received.needs_stop,
        format!("{name}: {from} sent {settled:?}, {to} received {received:?}"),
    )
}

/// The two stations send to each other at once through the access point, each under its own key, at
/// either rate. The access point's network copies each into a buffer that the engine lent for it.
fn relay(cx: &mut Cx<'_>) -> Result<(), Failure> {
    relayed(cx, Traffic::Plain)?;
    for (rate, name) in [(Rate::Ofdm24M, "ofdm-24m"), (Rate::HtMcs7, "ht-mcs7")] {
        relay_at(cx, rate, name, Beside::Nothing)?;
    }
    // Each side has as many buffers as it had, whichever they are.
    all_stop(cx)
}

/// The boards for a relay, afresh.
fn relayed(cx: &mut Cx<'_>, traffic: Traffic) -> Result<(), Failure> {
    boot(cx)?;
    link_up(cx, traffic)
}

/// Every board started, each station linked with the access point under a key of its own.
fn link_up(cx: &mut Cx<'_>, traffic: Traffic) -> Result<(), Failure> {
    let access_point = start(cx, AP)?.access_point;
    for ((at, station), key) in numbered().zip([Key::First, Key::Second]) {
        let protection = Protection::Sealed(key);
        let peer = start(cx, station)?.station;
        join(
            cx,
            AP,
            Join {
                at,
                peer,
                protection,
                traffic,
            },
        )?;
        let peer = access_point;
        join(
            cx,
            station,
            Join {
                at: 0,
                peer,
                protection,
                traffic,
            },
        )?;
    }
    Ok(())
}

/// What is beside the frames of a relay.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Beside {
    Nothing,
    /// In each round the access point's radio goes to another channel and comes back.
    Moves,
    /// The two ways go by two queues of the access point's.
    TwoQueues,
}

/// How busy the access point's channel is before it sends anything, in 0.8 s: a case that waits for the
/// channel is not begun where others hold it.
fn channel_is_clear(cx: &mut Cx<'_>, name: &str) -> Result<(), Failure> {
    let watched = cx.device(AP)?.call(WatchChannel { micros: 50_000 }, STEP)?;
    keep(cx, AP, &format!("{name}/channel"), &watched);
    let ChannelWatched::Watched(windows) = watched else {
        return Err(Failure::Fail(format!("{name}: {AP}: {watched:?}")));
    };
    let sum = |of: fn(&Window) -> u32| windows.iter().map(of).fold(0_u32, u32::saturating_add);
    let (busy, lasted) = (sum(|window| window.busy), sum(|window| window.lasted));
    let percent = busy.saturating_mul(100).checked_div(lasted).unwrap_or(100);
    if percent > BUSY_PERCENT {
        return Err(Failure::Incomplete(format!(
            "{name}: channel {HOME} is busy for {percent} % of the time before the case sends, above \
             {BUSY_PERCENT}: others use it, and the case was not begun"
        )));
    }
    Ok(())
}

/// [`relay`] at one rate.
fn relay_at(cx: &mut Cx<'_>, rate: Rate, name: &str, beside: Beside) -> Result<(), Failure> {
    for role in boards() {
        let set = cx.device(role)?.call(SetRate { rate }, STEP)?;
        check(set == RateSet::Set, format!("relay: {role}: {set:?}"))?;
        take(cx, role)?;
    }
    channel_is_clear(cx, &format!("relay/{name}"))?;
    let over = match beside {
        Beside::TwoQueues => Queues::Two,
        Beside::Nothing | Beside::Moves => Queues::One,
    };
    let relays = cx.device(AP)?.call(Relay { over }, STEP)?;
    check(relays == Relays::Relays, format!("relay: {AP}: {relays:?}"))?;
    // Of each station's frames, those that the access point acknowledged and those lost to the air.
    let mut ended = [(0_u16, 0_u16); 2];
    for round in 0..RELAYS {
        let mut posted = Vec::new();
        for (station, from) in STATIONS.into_iter().zip(RELAYED_FROM) {
            let send = Send {
                to: 0,
                first: from.saturating_add(round.saturating_mul(FRAMES)),
                frames: FRAMES,
                pace: RELAY_PACE,
                category: Category::BestEffort,
            };
            posted.push(cx.device(station)?.post(send)?);
        }
        if beside == Beside::Moves {
            // In the middle of the round's 0.4 s.
            std::thread::sleep(Duration::from_millis(100));
            move_to(cx, AP, AWAY, Stay::Away)?;
            move_to(cx, AP, HOME, Stay::Back)?;
        }
        for ((station, posted), (acknowledged, lost)) in
            STATIONS.into_iter().zip(posted).zip(&mut ended)
        {
            let sent = cx.device(station)?.wait(posted, STEP)?;
            let settled = settled(station, sent)?;
            *acknowledged = acknowledged.saturating_add(settled.acknowledged);
            *lost = lost.saturating_add(settled.lost);
            if beside == Beside::Moves {
                keep(
                    cx,
                    station,
                    &format!("relay/{name}/round-{round}"),
                    &settled,
                );
            }
        }
    }
    let relayed = cx.device(AP)?.call(EndRelay {}, STEP)?;
    keep(cx, AP, &format!("relay/{name}/relayed"), &relayed);
    let received = take(cx, AP)?;
    keep(cx, AP, &format!("relay/{name}/received"), &received);
    let Relayed::Ended { of, settled } = relayed else {
        return Err(Failure::Fail(format!("relay: {name}: {AP}: {relayed:?}")));
    };
    let copied = of
        .iter()
        .fold(0_u16, |sum, way| sum.saturating_add(way.copied));
    let chains = settled.by_interrupt.saturating_add(settled.otherwise);
    // Of the frames that a sender was given the air may lose one of ten: with more, the case says little
    // of the relay. While the access point is on another channel nobody hears the stations, so what they
    // lose under a move is no measure of the air.
    let within = |lost: u16, of: u16| lost <= of / 10;
    let went = match beside {
        // Each went once, and its chain ended.
        Beside::Nothing | Beside::Moves => chains == copied && settled.collided == 0,
        // Each has a last chain, and each other of its chains was unanswered or lost its slot.
        Beside::TwoQueues => settled.collided > 0,
    };
    check(
        went && settled.acknowledged.saturating_add(settled.lost) == copied
            && within(settled.lost, copied)
            && !received.needs_stop,
        format!("relay: {name}: {AP} sent {settled:?} of {of:?}, received {received:?}"),
    )?;
    let mut whole = 0_u16;
    let [b, c] = STATIONS;
    // Whose frames they are, what became of them, and who gets them.
    for (((from, station), way), (first, (acknowledged, lost))) in [(b, c), (c, b)]
        .into_iter()
        .zip(of)
        .zip(RELAYED_FROM.into_iter().zip(ended))
    {
        let received = take(cx, station)?;
        keep(cx, station, &format!("relay/{name}/received"), &received);
        let of_peer = received.from.first().copied().unwrap_or_default();
        whole = whole.saturating_add(of_peer.whole);
        check(
            (acknowledged..=const { RELAYS * FRAMES }).contains(&way.came)
                // The air alone loses a frame, and each is told.
                && acknowledged.saturating_add(lost) == const { RELAYS * FRAMES }
                && (beside == Beside::Moves || within(lost, const { RELAYS * FRAMES }))
                // What was acknowledged goes on.
                && way.dropped == 0
                && way.came == way.copied
                // Each octet as the other station wrote it, in the order of its numbers.
                && of_peer.whole <= way.copied
                && of_peer.mismatched == 0
                && of_peer.behind == 0
                && of_peer.last.is_some_and(|last| {
                    last.checked_sub(first).is_some_and(|at| at < const { RELAYS * FRAMES })
                })
                && !received.needs_stop,
            format!(
                "relay: {name}: of {acknowledged} acknowledged and {lost} lost frames of {from} {way:?}, {station} received {received:?}"
            ),
        )?;
    }
    // A frame whose acknowledgement was lost was received too.
    check(
        settled.acknowledged <= whole && whole <= copied,
        format!("relay: {name}: {whole} frames came of {settled:?}"),
    )
}

/// Each station's frames to the access point, and the access point's to each.
fn every_way(cx: &mut Cx<'_>, first: u16, name: &str) -> Result<(), Failure> {
    for (at, station) in numbered() {
        one_way(cx, ((station, 0), (AP, at)), first, name)?;
        one_way(cx, ((AP, at), (station, 0)), first, name)?;
    }
    Ok(())
}

fn bring_up(cx: &mut Cx<'_>) -> Result<(), Failure> {
    afresh(cx, Protection::Open)
}

fn each_way(cx: &mut Cx<'_>) -> Result<(), Failure> {
    afresh(cx, Protection::Open)?;
    every_way(cx, 0, "open")
}

/// The channel of a start, and the one that the boards move to: nothing of the one is heard on the
/// other.
const HOME: u8 = 13;
const AWAY: u8 = 9;

/// Move `role`'s radio.
fn move_to(cx: &mut Cx<'_>, role: &str, to: u8, stay: Stay) -> Result<(), Failure> {
    let moved = cx.device(role)?.call(Move { to, stay }, STEP)?;
    keep(cx, role, &format!("moved-to-{to}"), &moved);
    check(
        matches!(moved, Moved::Moved { .. }),
        format!("{role}: to {to}: {moved:?}"),
    )
}

/// Every board goes to another channel and comes back, each time with its links, its keys and its
/// counts. A station that moved is silent until it hears its access point there (IEEE Std 802.11-2024,
/// 11.8.8.2): on an empty channel nothing of it goes, and what it was given waits for the access point's
/// first frame.
fn moves(cx: &mut Cx<'_>) -> Result<(), Failure> {
    afresh(cx, Protection::Sealed(Key::First))?;
    every_way(cx, 0, "at-home")?;
    let forbidden = Move {
        to: 14,
        stay: Stay::Home,
    };
    let answer = cx.device(AP)?.call(forbidden, STEP)?;
    let refused = Moved::Refused(Refusal::Channel);
    check(answer == refused, format!("{AP}: to 14: {answer:?}"))?;
    for role in STATIONS {
        move_to(cx, role, AWAY, Stay::Home)?;
    }
    take(cx, AP)?;
    // Nobody else is there: no chain of a station's ends within the bound of a send, for none began.
    for (station, sent) in given(cx, (FRAMES, "silent"), |_| Ok(()))? {
        check(
            sent == Sent::Hung(Settled::default()),
            format!("{station}: on a channel without its access point: {sent:?}"),
        )?;
    }
    hears_nobody(cx, "silent")?;
    // Asked again, they wait. The access point comes, and is still told nothing.
    let first = const { FRAMES + APART };
    let sent = given(cx, (first, "given"), |cx| {
        move_to(cx, AP, AWAY, Stay::Home)?;
        std::thread::sleep(UNHEARD);
        hears_nobody(cx, "unheard")?;
        speaks(cx, const { 2 * FRAMES }, "away")
    })?;
    let received = take(cx, AP)?;
    keep(cx, AP, "given/received", &received);
    for ((station, sent), of) in sent.into_iter().zip(received.from) {
        let settled = settled(station, sent)?;
        check(
            // Each ended once, by its own interrupt, and came once at the most.
            settled.by_interrupt == APART
                && settled.otherwise == 0
                && settled.withdrawn == 0
                && (settled.acknowledged..=APART).contains(&of.whole)
                && settled.acknowledged >= const { APART / 2 }
                && begins(&settled, APART, &of, first)
                && (of.mismatched, of.behind) == (0, 0),
            format!("given: {station} sent {settled:?}, {AP} received {of:?}"),
        )?;
    }
    every_way(cx, const { 3 * FRAMES }, "away")?;
    for role in boards() {
        move_to(cx, role, HOME, Stay::Home)?;
    }
    speaks(cx, const { 4 * FRAMES }, "at-home-again")?;
    every_way(cx, const { 5 * FRAMES }, "at-home-again")?;
    all_stop(cx)
}

/// How long the access point stands on a channel before it says anything there.
const UNHEARD: Duration = Duration::from_millis(100);

/// [`APART`] frames of each station to its access point, from the number `first` on, with what goes on
/// `meanwhile`: what each station answered.
fn given(
    cx: &mut Cx<'_>,
    (first, name): (u16, &str),
    meanwhile: impl FnOnce(&mut Cx<'_>) -> Result<(), Failure>,
) -> Result<Vec<(&'static str, Sent)>, Failure> {
    let mut posted = Vec::new();
    for station in STATIONS {
        let send = Send {
            to: 0,
            first,
            frames: APART,
            pace: Pace::AtOnce,
            category: Category::BestEffort,
        };
        posted.push((station, cx.device(station)?.post(send)?));
    }
    meanwhile(cx)?;
    let mut answers = Vec::new();
    for (station, posted) in posted {
        let sent = cx.device(station)?.wait(posted, STEP)?;
        keep(cx, station, &format!("{name}/sent"), &sent);
        answers.push((station, sent));
    }
    Ok(answers)
}

/// The access point heard no frame of a station's.
fn hears_nobody(cx: &mut Cx<'_>, name: &str) -> Result<(), Failure> {
    let received = take(cx, AP)?;
    keep(cx, AP, &format!("{name}/received"), &received);
    check(
        received.from.iter().all(|of| *of == FromPeer::default()),
        format!("{name}: {AP} heard a silent station: {received:?}"),
    )
}

/// The access point's first frames on a channel, a few to each station: one of them ends its silence.
fn speaks(cx: &mut Cx<'_>, first: u16, name: &str) -> Result<(), Failure> {
    for (to, station) in numbered() {
        let send = Send {
            to,
            first,
            frames: SPEAKS,
            pace: Pace::AtOnce,
            category: Category::BestEffort,
        };
        let sent = cx.device(AP)?.call(send, STEP)?;
        keep(cx, AP, &format!("{name}/speaks-to-{station}"), &sent);
        let settled = settled(AP, sent)?;
        check(
            settled.acknowledged > 0,
            format!("{name}: {station} heard nothing of {AP}: {settled:?}"),
        )?;
    }
    Ok(())
}

/// The frames of [`speaks`] to a station: more than one, for the air loses some.
const SPEAKS: u16 = 3;

/// The frames of a station that has not heard its access point on a new channel.
const APART: u16 = 20;

/// The access point leaves its channel for a moment while it relays: what it was acknowledged goes
/// on behind its return, and the stations lose what they sent meanwhile.
fn move_under_a_stream(cx: &mut Cx<'_>) -> Result<(), Failure> {
    relayed(cx, Traffic::Plain)?;
    relay_at(cx, Rate::Ofdm24M, "moved", Beside::Moves)?;
    all_stop(cx)
}

/// The first chain of each hardware queue that the port uses goes, behind the boot and behind a stop:
/// the access point's beacon, then a frame of each category alone, from it and from its station.
fn first_chains(cx: &mut Cx<'_>) -> Result<(), Failure> {
    use Category::{Background, BestEffort, Video, Voice};
    let [station, _] = STATIONS;
    boot(cx)?;
    for run in ["first", "second"] {
        link_up(cx, Traffic::Qos)?;
        start_bss(cx, AP, Protection::Sealed(Key::Third))?;
        std::thread::sleep(FIRST_BEACONS);
        for (from, to) in [(AP, station), (station, AP)] {
            take(cx, to)?;
            // Before a frame of data: of the access point the beacons alone.
            let before = take(cx, from)?;
            let mut settled_each = Vec::new();
            for (first, category) in (0..).zip([Background, BestEffort, Video, Voice]) {
                let send = Send {
                    to: 0,
                    first,
                    frames: 1,
                    pace: Pace::AtOnce,
                    category,
                };
                let sent = cx.device(from)?.call(send, STEP)?;
                settled_each.push(settled(from, sent)?);
            }
            let behind = take(cx, from)?;
            let received = take(cx, to)?;
            let name = format!("first-chains/{run}-run");
            keep(cx, to, &format!("{name}/received"), &received);
            keep(cx, from, &format!("{name}/before"), &before);
            keep(cx, from, &format!("{name}/settled"), &settled_each);
            keep(cx, from, &format!("{name}/behind"), &behind);
            check(
                before.taken_back == TakenBack::default()
                    && behind.taken_back == TakenBack::default()
                    && settled_each
                        .iter()
                        .all(|settled| settled.by_interrupt == 1 && settled.withdrawn == 0)
                    && came_of_each(&settled_each, &received)
                    && !behind.needs_stop,
                format!(
                    "first-chains: the {run} run: {from}: {before:?}, then {settled_each:?} and {behind:?}, {to} received {received:?}"
                ),
            )?;
        }
        all_stop(cx)?;
    }
    Ok(())
}

/// Of the frames sent one by one, numbered from zero, as many came whole to the first peer as were
/// acknowledged, and the first of them where each was.
fn came_of_each(settled: &[Settled], received: &Received) -> bool {
    let [of, ..] = received.from;
    let acknowledged = settled.iter().fold(0_u16, |sum, settled| {
        sum.saturating_add(settled.acknowledged)
    });
    of.mismatched == 0
        && of.whole >= acknowledged
        && (usize::from(acknowledged) < settled.len() || of.first == Some(0))
}

/// The access point sends to one station by voice's queue and to the other by video's, at once: a
/// chain that loses its slot to the other queue's has its end, goes again, and its queue goes on.
fn two_queues(cx: &mut Cx<'_>) -> Result<(), Failure> {
    relayed(cx, Traffic::Qos)?;
    relay_at(cx, Rate::Ofdm24M, "two-queues", Beside::TwoQueues)?;
    all_stop(cx)
}

/// The rounds of [`move_on_a_busy_channel`], and the frames of each.
const BUSY_ROUNDS: u8 = 10;
const BUSY_FRAMES: u16 = 12;
/// The longest that a gate may take to shut there, in microseconds. What waits is taken back in some
/// 20 us, and what is on the air is one frame of the station's at 24 Mb/s with its answer, 0.2 ms;
/// the frame of the other station that it would have waited for takes 2.1 ms.
const SHUTS_WITHIN: u32 = 1_000;

/// One station fills the channel with slow frames while the other leaves it again and again with its
/// own frames waiting: each gate shuts at once, and every frame goes behind the return.
fn move_on_a_busy_channel(cx: &mut Cx<'_>) -> Result<(), Failure> {
    relayed(cx, Traffic::Plain)?;
    let [mover, busy] = STATIONS;
    let slow = SetRate { rate: Rate::Dsss1M };
    let set = cx.device(busy)?.call(slow, STEP)?;
    check(set == RateSet::Set, format!("busy: {busy}: {set:?}"))?;
    let fills = Send {
        to: 0,
        first: 0,
        frames: FRAMES,
        pace: Pace::AtOnce,
        category: Category::BestEffort,
    };
    let filled = cx.device(busy)?.post(fills)?;
    let moves = MoveUnder {
        to: 0,
        first: FRAMES,
        frames: BUSY_FRAMES,
        rounds: BUSY_ROUNDS,
        away: AWAY,
        home: HOME,
    };
    let moved = cx.device(mover)?.call(moves, STEP)?;
    keep(cx, mover, "busy/moved", &moved);
    let sent = cx.device(busy)?.wait(filled, STEP)?;
    keep(cx, busy, "busy/sent", &sent);
    let MovedUnder::Moved {
        settled,
        shut_micros,
        taken_back,
    } = moved
    else {
        return Err(Failure::Fail(format!("busy: {mover}: {moved:?}")));
    };
    let frames = BUSY_FRAMES.saturating_mul(u16::from(BUSY_ROUNDS));
    check(
        settled.by_interrupt.saturating_add(settled.otherwise) == frames
            && settled.acknowledged >= frames / 2
            && taken_back.gate_closed > 0
            && u32::from(settled.withdrawn) >= taken_back.gate_closed
            && shut_micros <= SHUTS_WITHIN,
        format!("busy: {mover}: {settled:?}, {taken_back:?}, shut within {shut_micros} us"),
    )?;
    all_stop(cx)
}

/// What a line of the log costs its writer: the radio's task says two at each pass with work while
/// the frames of [`each_way`] go. A lane that nobody asked says nothing.
fn lines(cx: &mut Cx<'_>) -> Result<(), Failure> {
    afresh(cx, Protection::Open)?;
    let boards = || std::iter::once(AP).chain(STATIONS);
    let told = |cx: &mut Cx<'_>, least, name: &str| {
        for board in boards() {
            let set = cx
                .device(board)?
                .call(SetLevels { lanes: 1, least }, STEP)?;
            check(set.lanes == 1, format!("{board} has no lane: {set:?}"))?;
            ask_lines(cx, board)?;
        }
        every_way(cx, 0, name)?;
        boards()
            .map(|board| {
                let lines = ask_lines(cx, board)?;
                keep(cx, board, &format!("{name}/cost"), &lines);
                Ok((board, lines))
            })
            .collect::<Result<Vec<_>, Failure>>()
    };
    let off = told(cx, None, "lines-off")?;
    let on = told(cx, Some(Level::Info), "lines-on")?;
    told(cx, None, "lines-off-again")?;
    for (board, lines) in off {
        check(
            lines.bare.times == 0 && lines.lost.times == 0 && lines.not_asked.times > 0,
            format!("{board} said what nobody asked: {lines:?}"),
        )?;
    }
    for (board, lines) in on {
        check(
            lines.number.times > 0 && lines.word.times > 0,
            format!("{board} said nothing: {lines:?}"),
        )?;
    }
    Ok(())
}

fn ask_lines(cx: &mut Cx<'_>, role: &str) -> Result<Lines, Failure> {
    match cx.device(role)?.call(AskLines {}, STEP)? {
        LinesTaken::Taken(lines) => Ok(lines),
        other @ LinesTaken::Refused(_) => Err(Failure::Fail(format!("{role}: lines: {other:?}"))),
    }
}

fn sealed(cx: &mut Cx<'_>) -> Result<(), Failure> {
    afresh(cx, Protection::Sealed(Key::First))?;
    every_way(cx, 0, "first-key")?;
    for (at, station) in numbered() {
        renew(cx, AP, at, Key::Second)?;
        renew(cx, station, 0, Key::Second)?;
    }
    every_way(cx, FRAMES, "second-key")?;
    every_way(cx, const { 2 * FRAMES }, "second-key-settled")
}

/// A station sends under the first key while the access point's is renewed to the second and back.
/// A frame opened by the key that is gone never reaches the network, and it alone is refused. Behind
/// the renewals the frames
/// are whole again, and the other station's were never touched.
fn key_change(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [station, other] = STATIONS;
    afresh(cx, Protection::Sealed(Key::First))?;
    take(cx, AP)?;
    let mut first = 0_u16;
    let (mut sends, mut parts) = (Vec::new(), Vec::new());
    for _ in 0..STREAMS {
        let posted = cx.device(station)?.post(Send {
            to: 0,
            first,
            frames: FRAMES,
            pace: Pace::AtOnce,
            category: Category::BestEffort,
        })?;
        first = first.saturating_add(FRAMES);
        for key in [Key::Second, Key::First]
            .into_iter()
            .cycle()
            .take(usize::from(RENEWALS))
        {
            renew(cx, AP, 0, key)?;
        }
        sends.push(cx.device(station)?.wait(posted, STEP)?);
        parts.push(take(cx, AP)?);
    }
    keep(cx, station, "key-change/sent", &sends);
    keep(cx, AP, "key-change/received", &parts);
    for sent in sends {
        let settled = settled(station, sent)?;
        check(
            by_their_interrupts(&settled),
            format!("key-change: {station} sent {settled:?}"),
        )?;
    }
    let whole = parts
        .iter()
        .filter_map(|part| part.from.first())
        .map(|of| u32::from(of.whole))
        .sum::<u32>();
    let earlier = parts
        .iter()
        .map(|part| u32::from(part.earlier_key))
        .sum::<u32>();
    // How many ran as their key went is the air's to say: often a few, and none now and then.
    keep(cx, AP, "key-change/earlier-key", &earlier);
    check(
        whole > 0
            // A renewal finds the one on the air, and one that landed and was not read yet.
            && earlier <= const { 2 * RENEWALS as u32 * STREAMS as u32 }
            && parts
                .iter()
                .all(|part| !part.needs_stop && part.from.iter().all(|of| of.mismatched == 0)),
        format!("key-change: {AP} received {parts:?}"),
    )?;
    one_way(cx, ((other, 0), (AP, 1)), 0, "beside-the-renewals")?;
    one_way(cx, ((station, 0), (AP, 0)), first, "after-the-renewals")
}

/// A measure: what the two low octets of the MAC's receive control do to its causes.
fn sizes(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [station, _] = STATIONS;
    // The sizes, and whether the causes 5 and 24 are closed.
    let each = [
        ([1, 1], false),
        ([2, 1], false),
        ([4, 1], false),
        ([8, 1], false),
        ([1, 2], false),
        ([1, 4], false),
        ([1, 8], false),
        ([1, 1], true),
        ([4, 1], true),
        ([1, 4], true),
        ([1, 1], false),
    ];
    let still = |(sizes, closed)| (sizes, 0, [1, 1], closed);
    // An agreement of no frame is none.
    for window in [0_u8, 2, 3, 4, 8, 10, 16] {
        boot(cx)?;
        let ap = start(cx, AP)?.access_point;
        let peer = start(cx, station)?.station;
        start_bss(cx, AP, Protection::Sealed(Key::Third))?;
        for (role, peer) in [(AP, peer), (station, ap)] {
            let protection = Protection::Sealed(Key::First);
            let traffic = Traffic::Qos;
            join(
                cx,
                role,
                Join {
                    at: 0,
                    peer,
                    protection,
                    traffic,
                },
            )?;
        }
        let set = cx
            .device(station)?
            .call(SetRate { rate: Rate::HtMcs7 }, STEP)?;
        check(set == RateSet::Set, format!("sizes: {station}: {set:?}"))?;
        channel_is_clear(cx, &format!("sizes-{window}"))?;
        if window == 0 {
            // Nobody of ours sends: what is on the channel is others'.
            for _ in 0..4 {
                watched(cx, "nobody", still(([1, 1], false)), Loads::Nothing)?;
            }
            for sizes in each {
                let pace = Pace::Every { micros: 10_000 };
                watched(cx, "lone", still(sizes), Loads::Paced(3, pace))?;
                watched(cx, "one-behind-another", still(sizes), Loads::Stream(10))?;
                watched(cx, "three", still(sizes), Loads::Stream(3))?;
            }
            continue;
        }
        let agreed = cx.device(station)?.call(Agree { at: 0, window }, STEP)?;
        check(
            matches!(agreed, Agreed::Agreed { .. }),
            format!("sizes: {agreed:?}"),
        )?;
        let load = Loads::Stream(
            u16::from(window)
                .saturating_mul(2)
                .saturating_add(1)
                .min(24),
        );
        for sizes in each {
            watched(cx, &format!("window-{window}"), still(sizes), load)?;
        }
        if window == 10 {
            for (from, then) in [
                ([1, 1], [4, 1]),
                ([4, 1], [1, 1]),
                ([1, 1], [1, 4]),
                ([1, 4], [1, 1]),
            ] {
                for behind in [2, 3, 6] {
                    watched(cx, "changed", (from, behind, then, false), load)?;
                }
            }
        }
    }
    Ok(())
}

/// A measure: a rise at each sixteenth unit of a PPDU, and at none but its end, beside each eighth.
fn sixteen(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [station, _] = STATIONS;
    let each = [8_u8, 16, 255];
    let mcs7 = |cx: &mut Cx<'_>| {
        let set = cx
            .device(station)?
            .call(SetRate { rate: Rate::HtMcs7 }, STEP)?;
        check(set == RateSet::Set, format!("sixteen: {set:?}"))
    };
    // A frame alone, by the raw end of its PPDU and by its unit in the ring.
    aggregating(cx, 0)?;
    mcs7(cx)?;
    channel_is_clear(cx, "sixteen-lone")?;
    let pace = Pace::Every { micros: 10_000 };
    for _ in 0..8 {
        for size in each {
            let sizes = ([1, size], 0, [1, 1], true);
            watched(cx, "lone", sizes, Loads::Paced(6, pace))?;
        }
    }
    // Nothing is lost: aggregates of 16 and of 17.
    for window in [16, 17] {
        aggregating(cx, window)?;
        mcs7(cx)?;
        for _ in 0..4 {
            for size in each {
                let sizes = ([1, size], 0, [1, 1], true);
                watched(cx, &format!("window-{window}"), sizes, Loads::Stream(24))?;
            }
        }
    }
    // Some are, on the air.
    let sizes = [(8, true), (16, true), (255, true)];
    for window in [10, 16, 17] {
        ends_at(cx, Some(-44), (Rate::HtMcs7, window), &[0; 6], &sizes)?;
    }
    group_told(cx, &sizes, &[1, 10])
}

/// A measure: the causes 5 and 24 open and 14 closed, for whatever comes to a receiver.
fn other_causes(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [station, _] = STATIONS;
    let eight = [(8_u8, true)];
    let pace = Pace::Every { micros: 10_000 };
    for rate in [Rate::HtMcs7, Rate::HtMcs7Wide, Rate::Ofdm24M] {
        aggregating(cx, 0)?;
        let set = cx.device(station)?.call(SetRate { rate }, STEP)?;
        check(set == RateSet::Set, format!("other-causes: {set:?}"))?;
        for _ in 0..6 {
            let sizes = ([1, 8], 0, [1, 1], true);
            watched(cx, &format!("lone-{rate:?}"), sizes, Loads::Paced(6, pace))?;
        }
    }
    group_told(cx, &eight, &[0, 0, 0, 1, 1, 1, 1, 10, 10, 10])?;
    for rate in [Rate::HtMcs7, Rate::HtMcs7Wide] {
        ends_at(cx, None, (rate, 10), &[200; 8], &eight)?;
        for window in [2, 3, 10, 16] {
            ends_at(cx, None, (rate, window), &[0; 4], &eight)?;
        }
        ends_at(cx, Some(-44), (rate, 5), &[0; 24], &[(4, true)])?;
        for window in [9, 10, 16] {
            ends_at(cx, Some(-44), (rate, window), &[0; 20], &eight)?;
        }
    }
    Ok(())
}

/// The same under a sender that is hardly heard, in aggregates that the watch has room for.
fn other_causes_lost(cx: &mut Cx<'_>) -> Result<(), Failure> {
    // The wide one of this branch has the short guard interval.
    for rate in [Rate::HtMcs7Wide, Rate::HtMcs7] {
        ends_at(cx, None, (rate, 10), &[100; 4], &[(8, true)])?;
        for _ in 0..3 {
            ends_at(cx, Some(-44), (rate, 5), &[0; 40], &[(4, true)])?;
            ends_at(cx, Some(-44), (rate, 9), &[0; 40], &[(8, true)])?;
            ends_at(cx, Some(-44), (rate, 10), &[0; 40], &[(8, true)])?;
        }
    }
    Ok(())
}

/// The same for an access point of the feature `halves`: a full frame lies in two buffers.
fn other_causes_halves(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sizes = [(4_u8, true), (8, true)];
    for rate in [Rate::HtMcs7, Rate::HtMcs7Wide] {
        ends_at(cx, None, (rate, 10), &[200; 3], &sizes)?;
        for window in [2, 10] {
            ends_at(cx, None, (rate, window), &[0; 4], &sizes)?;
        }
        ends_at(cx, Some(-44), (rate, 9), &[0; 12], &sizes)?;
    }
    Ok(())
}

/// A measure: whether the end of a PPDU is told where members of its aggregate are lost.
fn ends(cx: &mut Cx<'_>) -> Result<(), Failure> {
    // First those that are lost for certain, then those of a sender that is hardly heard.
    ends_at(
        cx,
        None,
        (Rate::HtMcs7, 10),
        &[0, 100, 101, 1, 4, 5, 9],
        &SIZED,
    )?;
    for index in [-44_i8, -50, -55, -60, -65] {
        ends_at(cx, Some(index), (Rate::HtMcs7, 10), &[0; 6], &SIZED)?;
    }
    Ok(())
}

const SIZED: [(u8, bool); 4] = [(1, false), (4, false), (4, true), (8, true)];

fn ends_at(
    cx: &mut Cx<'_>,
    index: Option<i8>,
    (rate, window): (Rate, u8),
    spoils: &[u8],
    sizes: &[(u8, bool)],
) -> Result<(), Failure> {
    let [station, _] = STATIONS;
    boot(cx)?;
    let ap = start(cx, AP)?.access_point;
    let weakened = cx.device(station)?.call(Weaken { index }, STEP)?;
    check(
        weakened == Weakened::Weakened,
        format!("ends: {weakened:?}"),
    )?;
    let peer = start(cx, station)?.station;
    start_bss(cx, AP, Protection::Sealed(Key::Third))?;
    for (role, peer) in [(AP, peer), (station, ap)] {
        let protection = Protection::Sealed(Key::First);
        let traffic = Traffic::Qos;
        join(
            cx,
            role,
            Join {
                at: 0,
                peer,
                protection,
                traffic,
            },
        )?;
    }
    let agreed = cx.device(station)?.call(Agree { at: 0, window }, STEP)?;
    if !matches!(agreed, Agreed::Agreed { .. }) {
        keep(
            cx,
            station,
            &format!("ends/{rate:?}/{index:?}-{window}/agreed"),
            &agreed,
        );
        return Ok(());
    }
    let set = cx.device(station)?.call(SetRate { rate }, STEP)?;
    check(set == RateSet::Set, format!("ends: {station}: {set:?}"))?;
    for (at, &spoilt) in spoils.iter().enumerate() {
        for &(size, closed) in sizes {
            let row =
                format!("ends/{rate:?}/{index:?}-{window}/{at}-spoilt-{spoilt}/{size}-{closed}");
            take(cx, AP)?;
            let asked = Sizes {
                sizes: [1, size],
                closed,
                micros: 40_000,
                raw: true,
                behind: 0,
                then: [1, 1],
            };
            let watch = cx.device(AP)?.post(asked)?;
            std::thread::sleep(Duration::from_millis(5));
            let stream = Stream {
                to: 0,
                frames: match (spoilt, window) {
                    (200, _) => 8,
                    (_, ..=10) => 21,
                    _ => 24,
                },
                full: true,
                spoilt,
            };
            let streamed = cx.device(station)?.call(stream, STEP)?;
            let watched: Watched = cx.device(AP)?.wait(watch, STEP)?;
            keep(cx, AP, &format!("{row}/watched"), &watched);
            keep(cx, station, &format!("{row}/sent"), &streamed);
            let received = take(cx, AP)?;
            keep(cx, AP, &format!("{row}/received"), &received);
        }
    }
    Ok(())
}

/// A measure: what a station is told of PPDUs that nobody answers, beacons and the group's.
fn unanswered(cx: &mut Cx<'_>) -> Result<(), Failure> {
    group_told(
        cx,
        &[(1, false), (4, false), (1, true), (4, true), (8, true)],
        &[0, 1, 10],
    )
}

fn group_told(cx: &mut Cx<'_>, sizes: &[(u8, bool)], frames: &[u16]) -> Result<(), Failure> {
    let [station, _] = STATIONS;
    aggregating(cx, 0)?;
    hear_group(cx, station, Key::Third)?;
    for &(size, closed) in sizes {
        for &frames in frames {
            let row = format!("unanswered/{frames}/{size}-{closed}");
            take(cx, station)?;
            let sizes = [1, size];
            let asked = Sizes {
                sizes,
                closed,
                micros: 250_000,
                raw: false,
                behind: 0,
                then: [1, 1],
            };
            let watch = cx.device(station)?.post(asked)?;
            std::thread::sleep(Duration::from_millis(5));
            if frames > 0 {
                let sent = cx.device(AP)?.call(SendGroup { first: 0, frames }, STEP)?;
                keep(cx, AP, &format!("{row}/group"), &sent);
            }
            let watched: Watched = cx.device(station)?.wait(watch, STEP)?;
            keep(cx, station, &format!("{row}/watched"), &watched);
            keep(cx, station, &format!("{row}/sent"), &Settled::default());
            let received = take(cx, station)?;
            keep(cx, station, &format!("{row}/received"), &received);
        }
    }
    Ok(())
}

/// The boards for a stream of the first station's, in aggregates of `window` at the most; none at zero.
fn aggregating(cx: &mut Cx<'_>, window: u8) -> Result<(), Failure> {
    let [station, _] = STATIONS;
    boot(cx)?;
    let ap = start(cx, AP)?.access_point;
    let peer = start(cx, station)?.station;
    start_bss(cx, AP, Protection::Sealed(Key::Third))?;
    for (role, peer) in [(AP, peer), (station, ap)] {
        let protection = Protection::Sealed(Key::First);
        let traffic = Traffic::Qos;
        join(
            cx,
            role,
            Join {
                at: 0,
                peer,
                protection,
                traffic,
            },
        )?;
    }
    if window > 0 {
        let agreed = cx.device(station)?.call(Agree { at: 0, window }, STEP)?;
        check(
            matches!(agreed, Agreed::Agreed { .. }),
            format!("{agreed:?}"),
        )?;
    }
    Ok(())
}

fn looked_at(cx: &mut Cx<'_>, name: &str, rate: Rate) -> Result<(), Failure> {
    let [station, _] = STATIONS;
    aggregating(cx, 10)?;
    let set = cx.device(station)?.call(SetRate { rate }, STEP)?;
    check(set == RateSet::Set, format!("{name}: {station}: {set:?}"))?;
    for (size, closed) in [(1_u8, false), (4, false), (4, true), (8, true)] {
        let row = format!("{name}/21/{size}-{closed}");
        take(cx, AP)?;
        let sizes = [1, size];
        let asked = Sizes {
            sizes,
            closed,
            micros: 40_000,
            raw: true,
            behind: 0,
            then: [1, 1],
        };
        let watch = cx.device(AP)?.post(asked)?;
        std::thread::sleep(Duration::from_millis(5));
        let stream = Stream {
            to: 0,
            frames: 21,
            full: true,
            spoilt: 0,
        };
        let streamed = cx.device(station)?.call(stream, STEP)?;
        let watched: Watched = cx.device(AP)?.wait(watch, STEP)?;
        keep(cx, AP, &format!("{row}/watched"), &watched);
        keep(cx, station, &format!("{row}/sent"), &streamed);
        let received = take(cx, AP)?;
        keep(cx, AP, &format!("{row}/received"), &received);
    }
    Ok(())
}

/// A measure: the sizes under HE's aggregates.
fn he_row(cx: &mut Cx<'_>) -> Result<(), Failure> {
    looked_at(cx, "he", Rate::HeMcs7)
}

/// A measure: a full frame in two buffers of the ring, for an access point of the feature `halves`.
fn halves(cx: &mut Cx<'_>) -> Result<(), Failure> {
    looked_at(cx, "halves", Rate::HtMcs7)
}

/// What the station sends under a watch.
#[derive(Clone, Copy)]
enum Loads {
    Nothing,
    Paced(u16, Pace),
    Stream(u16),
}

fn watched(
    cx: &mut Cx<'_>,
    name: &str,
    (sizes, behind, then, closed): ([u8; 2], u8, [u8; 2], bool),
    load: Loads,
) -> Result<(), Failure> {
    let [station, _] = STATIONS;
    let micros = 80_000;
    let asked = Sizes {
        sizes,
        closed,
        micros,
        raw: true,
        behind,
        then,
    };
    let row = format!("sizes/{name}/{sizes:?}-{behind}-{then:?}-{closed}").replace(' ', "");
    take(cx, AP)?;
    let watch = cx.device(AP)?.post(asked)?;
    std::thread::sleep(Duration::from_millis(5));
    let settled = match load {
        Loads::Nothing => Settled::default(),
        Loads::Paced(frames, pace) => {
            let category = Category::BestEffort;
            let send = Send {
                to: 0,
                first: 0,
                frames,
                pace,
                category,
            };
            settled(station, cx.device(station)?.call(send, STEP)?)?
        }
        Loads::Stream(frames) => {
            let stream = Stream {
                to: 0,
                frames,
                full: true,
                spoilt: 0,
            };
            match cx.device(station)?.call(stream, STEP)? {
                Streamed::Sent(settled) => settled,
                other => return Err(Failure::Fail(format!("{row}: {other:?}"))),
            }
        }
    };
    let watched: Watched = cx.device(AP)?.wait(watch, STEP)?;
    keep(cx, AP, &format!("{row}/watched"), &watched);
    keep(cx, station, &format!("{row}/sent"), &settled);
    let received = take(cx, AP)?;
    keep(cx, AP, &format!("{row}/received"), &received);
    check(!received.needs_stop, format!("{row}: {received:?}"))
}

/// A measure: units that wait for others, by number and age, under a stream of the first station and
/// beside the second's lone frames.
fn gathers(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [station, other] = STATIONS;
    boot(cx)?;
    let ap = start(cx, AP)?.access_point;
    let peers = [start(cx, station)?.station, start(cx, other)?.station];
    start_bss(cx, AP, Protection::Sealed(Key::Third))?;
    let traffic = Traffic::Qos;
    for (at, role, peer, key) in [
        (0, station, peers[0], Key::First),
        (1, other, peers[1], Key::Second),
    ] {
        let protection = Protection::Sealed(key);
        join(
            cx,
            AP,
            Join {
                at,
                peer,
                protection,
                traffic,
            },
        )?;
        join(
            cx,
            role,
            Join {
                at: 0,
                peer: ap,
                protection,
                traffic,
            },
        )?;
    }
    let agreed = cx
        .device(station)?
        .call(Agree { at: 0, window: 16 }, STEP)?;
    check(
        matches!(agreed, Agreed::Agreed { .. }),
        format!("gathers: {agreed:?}"),
    )?;
    for role in [AP, other] {
        let set = cx
            .device(role)?
            .call(SetRate { rate: Rate::HtMcs7 }, STEP)?;
        check(set == RateSet::Set, format!("gathers: {role}: {set:?}"))?;
    }
    // Units, microseconds, whether a landing is answered in the wait, whether the cause is closed.
    let rows = [
        (0_u8, 0_u16, false, 1_u8),
        (4, 1_000, true, 1),
        (0, 0, false, 4),
        (0, 0, false, 8),
        (4, 1_000, true, 1),
        (0, 0, false, 4),
        (0, 0, false, 8),
        (0, 0, false, 1),
    ];
    for (name, rate, full, frames) in [
        ("ht40", Rate::HtMcs7Wide, true, 20_000),
        ("ht20", Rate::HtMcs7, true, 12_000),
        ("short", Rate::HtMcs7Wide, false, 60_000),
    ] {
        let set = cx.device(station)?.call(SetRate { rate }, STEP)?;
        check(set == RateSet::Set, format!("gathers: {station}: {set:?}"))?;
        channel_is_clear(cx, name)?;
        for (at, &(units, micros, cheap, size)) in rows.iter().enumerate() {
            let (lone, pause) = (true, false);
            let row = format!("{name}/{at}-{units}-{micros}-{cheap}-size{size}");
            take(cx, AP)?;
            let gather = Gather {
                units,
                micros,
                lone,
                cheap,
                size,
                pause,
            };
            let begun = cx.device(AP)?.call(gather, STEP)?;
            check(
                matches!(begun, Gathered::Gathered(_)),
                format!("{row}: {begun:?}"),
            )?;
            let ping = Ping {
                to: 0,
                frames: 200,
                micros: 10_000,
            };
            let pings = cx.device(other)?.post(ping)?;
            let sent = cx.device(station)?.call(
                Stream {
                    to: 0,
                    frames,
                    full,
                    spoilt: 0,
                },
                STEP,
            )?;
            let counts = cx.device(AP)?.call(gather, STEP)?;
            let pinged: Pinged = cx.device(other)?.wait(pings, STEP)?;
            let received = take(cx, AP)?;
            keep(cx, station, &format!("{row}/sent"), &sent);
            keep(cx, AP, &format!("{row}/counts"), &counts);
            keep(cx, other, &format!("{row}/pinged"), &pinged);
            keep(cx, AP, &format!("{row}/received"), &received);
            check(
                matches!(sent, Streamed::Sent(_)) && !received.needs_stop,
                format!("{row}: {sent:?}"),
            )?;
        }
    }
    Ok(())
}

/// A station and its access point agree on blocks of frames in both ways and send at HT MCS 7, sealed;
/// then again behind a new key at both, under the same agreements.
fn aggregates(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [station, _] = STATIONS;
    boot(cx)?;
    let ap = start(cx, AP)?.access_point;
    let peer = start(cx, station)?.station;
    // An access point's controller gives a frame to a BSS that runs. The BSS's protection is the
    // interface's: under an open one a sealed client opened none of its frames.
    start_bss(cx, AP, Protection::Sealed(Key::Third))?;
    for (role, peer) in [(AP, peer), (station, ap)] {
        let link = Join {
            at: 0,
            peer,
            protection: Protection::Sealed(Key::First),
            traffic: Traffic::Qos,
        };
        join(cx, role, link)?;
    }
    for role in [station, AP] {
        let agreed = cx.device(role)?.call(Agree { at: 0, window: 16 }, STEP)?;
        check(
            matches!(agreed, Agreed::Agreed { window } if window > 1),
            format!("aggregates: {role} asked: {agreed:?}"),
        )?;
        let rate = Rate::HtMcs7;
        let set = cx.device(role)?.call(SetRate { rate }, STEP)?;
        check(set == RateSet::Set, format!("aggregates: {role}: {set:?}"))?;
    }
    for (first, name) in [(0, "first-key"), (FRAMES, "second-key")] {
        if first > 0 {
            for role in [AP, station] {
                renew(cx, role, 0, Key::Second)?;
            }
        }
        for (from, to) in [(station, AP), (AP, station)] {
            aggregated(cx, (from, to), first, &format!("aggregates-{name}"))?;
        }
    }
    Ok(())
}

/// [`FRAMES`] frames of `from` to `to`, numbered from `first`, some of them in aggregates: each that a
/// BlockAck named came whole and in its order.
fn aggregated(
    cx: &mut Cx<'_>,
    (from, to): (&str, &str),
    first: u16,
    name: &str,
) -> Result<(), Failure> {
    take(cx, to)?;
    let send = Send {
        to: 0,
        first,
        frames: FRAMES,
        pace: Pace::AtOnce,
        category: Category::BestEffort,
    };
    let sent = cx.device(from)?.call(send, STEP)?;
    let received = take(cx, to)?;
    keep(cx, from, &format!("{name}/sent-to-{to}"), &sent);
    keep(cx, to, &format!("{name}/received-from-{from}"), &received);
    let settled = settled(from, sent)?;
    let [of, others @ ..] = received.from;
    check(
        settled.otherwise == 0
            && settled.aggregates > 0
            && settled.longest > 1
            && (settled.acknowledged..=FRAMES).contains(&of.whole)
            && settled.acknowledged >= const { FRAMES / 2 }
            && settled.acknowledged.saturating_add(settled.lost) >= FRAMES
            && begins(&settled, FRAMES, &of, first)
            && (of.mismatched, of.behind) == (0, 0)
            && others.iter().all(|of| *of == FromPeer::default())
            && (received.earlier_key, received.refused) == (0, 0)
            && !received.needs_stop,
        format!("{name}: {from} sent {settled:?}, {to} received {received:?}"),
    )
}

/// `from`'s sealed link to an open board ends with a chain on the air: nothing of the sealed frames
/// came in the clear, not the one that was on the air either.
fn leaves(
    cx: &mut Cx<'_>,
    ((from, to_number), (to, _)): Way<'_>,
    name: &str,
) -> Result<(), Failure> {
    take(cx, to)?;
    let left = cx.device(from)?.call(
        Leave {
            at: to_number,
            first: 0,
            frames: LEAVE_UNDER,
        },
        STEP,
    )?;
    let received = take(cx, to)?;
    keep(cx, from, &format!("{name}/left"), &left);
    keep(cx, to, &format!("{name}/received-from-{from}"), &received);
    let Left::Left {
        settled,
        on_the_air,
    } = left
    else {
        return Err(Failure::Fail(format!("{name}: {from} left: {left:?}")));
    };
    check(
        on_the_air == 1
            // They reached the other board, which cannot open them.
            && settled.acknowledged >= const { LEAVE_UNDER / 4 }
            && received.from.iter().all(|of| *of == FromPeer::default())
            && !received.needs_stop,
        format!("{name}: {from} left with {left:?}, {to} received {received:?}"),
    )
}

/// An interface whose sealed link ended goes on in the open without a start between: its sealed
/// frames stay sealed to the last, and the open ones behind them are whole. A station's, then the
/// access point's, whose reception ends with its last client.
fn open_behind_sealed(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sealed = Protection::Sealed(Key::First);
    boot(cx)?;
    let addresses = meet_as(cx, Protection::Open, sealed)?;
    for (at, station) in numbered() {
        leaves(cx, ((station, 0), (AP, at)), "station")?;
        join(
            cx,
            station,
            Join {
                at: 0,
                peer: addresses.ap,
                protection: Protection::Open,
                traffic: Traffic::Plain,
            },
        )?;
    }
    every_way(cx, 0, "station-open")?;

    boot(cx)?;
    let addresses = meet_as(cx, sealed, Protection::Open)?;
    for (at, station) in numbered() {
        leaves(cx, ((AP, at), (station, 0)), "access-point")?;
    }
    for (at, peer) in (0..).zip(addresses.stations) {
        join(
            cx,
            AP,
            Join {
                at,
                peer,
                protection: Protection::Open,
                traffic: Traffic::Plain,
            },
        )?;
    }
    every_way(cx, 0, "access-point-open")
}

/// Link the peers of two boards with each other: each side's name and its number for the other, and
/// the address that the other knows it by.
fn link(
    cx: &mut Cx<'_>,
    one: (&str, u8, [u8; 6]),
    other: (&str, u8, [u8; 6]),
    protection: Protection,
) -> Result<(), Failure> {
    for ((role, at, _), (.., peer)) in [(one, other), (other, one)] {
        join(
            cx,
            role,
            Join {
                at,
                peer,
                protection,
                traffic: Traffic::Plain,
            },
        )?;
    }
    Ok(())
}

/// One radio is a station of `ap`'s network and the access point of `c`'s: each link alone, then
/// both peers sending to it at once, open and then under two different keys. A frame of one
/// network never comes as the other's.
fn both_roles(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [both, client] = STATIONS;
    for (name, upper, lower) in [
        ("both-open", Protection::Open, Protection::Open),
        (
            "both-sealed",
            Protection::Sealed(Key::First),
            Protection::Sealed(Key::Second),
        ),
    ] {
        boot(cx)?;
        let ap = start(cx, AP)?;
        let own = start(cx, both)?;
        let station = start(cx, client)?;
        link(cx, (AP, 0, ap.access_point), (both, 0, own.station), upper)?;
        link(
            cx,
            (both, 1, own.access_point),
            (client, 0, station.station),
            lower,
        )?;
        for way in [
            ((AP, 0), (both, 0)),
            ((both, 0), (AP, 0)),
            ((client, 0), (both, 1)),
            ((both, 1), (client, 0)),
        ] {
            one_way(cx, way, 0, name)?;
        }
        at_once(cx, both, [AP, client], &format!("{name}-at-once"))?;
    }
    Ok(())
}

/// Each of `senders` sends to its peer zero, the board `to`, in one time: `to` gets the frames of
/// each whole, as the peer of the sender's place.
fn at_once(cx: &mut Cx<'_>, to: &str, senders: [&str; 2], name: &str) -> Result<(), Failure> {
    take(cx, to)?;
    let mut posted = Vec::new();
    for from in senders {
        posted.push(cx.device(from)?.post(Send {
            to: 0,
            first: 0,
            frames: FRAMES,
            pace: Pace::AtOnce,
            category: Category::BestEffort,
        })?);
    }
    let mut sent = Vec::new();
    for (from, posted) in senders.into_iter().zip(posted) {
        let answer = cx.device(from)?.wait(posted, STEP)?;
        keep(cx, from, &format!("{name}/sent-to-{to}"), &answer);
        sent.push(settled(from, answer)?);
    }
    let received = take(cx, to)?;
    keep(cx, to, &format!("{name}/received"), &received);
    check(
        sent.iter().zip(received.from).all(|(settled, of)| {
            by_their_interrupts(settled)
                && settled.acknowledged >= const { FRAMES / 2 }
                && (settled.acknowledged..=FRAMES).contains(&of.whole)
                && begins(settled, FRAMES, &of, 0)
                && of.mismatched == 0
        }) && received
            .from
            .iter()
            .skip(sent.len())
            .all(|of| *of == FromPeer::default())
            && received.earlier_key == 0
            && !received.needs_stop,
        format!("{name}: {senders:?} sent {sent:?}, {to} received {received:?}"),
    )
}

fn start_bss(cx: &mut Cx<'_>, role: &str, group: Protection) -> Result<(), Failure> {
    match cx.device(role)?.call(StartBss { group }, STEP)? {
        BssStarted::Started => Ok(()),
        other @ BssStarted::Refused(_) => Err(Failure::Fail(format!("{role}: BSS: {other:?}"))),
    }
}

fn hear_group(cx: &mut Cx<'_>, role: &str, key: Key) -> Result<(), Failure> {
    match cx.device(role)?.call(HearGroup { key }, STEP)? {
        GroupHeard::Installed => Ok(()),
        other => Err(Failure::Fail(format!("{role}: group key: {other:?}"))),
    }
}

/// An access point answers the Probe Requests of a station that it does not know, sent to everybody
/// for its network: an access point alone, and one beside a station.
fn probe_requests(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [both, station] = STATIONS;
    for role in [AP, both] {
        boot(cx)?;
        for role in boards() {
            start(cx, role)?;
        }
        start_bss(cx, role, Protection::Open)?;
        take(cx, station)?;
        let sent = cx.device(station)?.call(
            Probe {
                frames: GROUP_FRAMES,
            },
            STEP,
        )?;
        keep(
            cx,
            station,
            &format!("probe-requests/sent-to-{role}"),
            &sent,
        );
        let received = take(cx, station)?;
        keep(
            cx,
            station,
            &format!("probe-requests/received-of-{role}"),
            &received,
        );
        check(
            sent == Probed::Sent(GROUP_FRAMES)
                && (const { GROUP_FRAMES / 10 * 9 }..=GROUP_FRAMES)
                    .contains(&received.probe_responses)
                && !received.needs_stop,
            format!("probe-requests: {sent:?} to {role}, {station} received {received:?}"),
        )?;
    }
    Ok(())
}

/// `role` receives by the rule `to` from now on.
fn listen(cx: &mut Cx<'_>, role: &str, to: Hears) -> Result<(), Failure> {
    match cx.device(role)?.call(Listen { to }, STEP)? {
        Listening::Listens => Ok(()),
        other @ Listening::Refused(_) => Err(Failure::Fail(format!("{role}: {to:?}: {other:?}"))),
    }
}

/// A station scans: without a network, then as one of `ap`'s, away from it and beside it, `ap`'s frames
/// coming meanwhile. The network that answers is `b`'s. Behind each scan its own rule carries its frames.
fn scans(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [both, station] = STATIONS;
    boot(cx)?;
    let ap = start(cx, AP)?;
    start(cx, both)?;
    let own = start(cx, station)?;
    start_bss(cx, both, Protection::Open)?;
    listen(cx, station, Hears::Others)?;
    scan(cx, "alone", None)?;
    link(
        cx,
        (AP, 0, ap.access_point),
        (station, 0, own.station),
        Protection::Open,
    )?;
    for (name, hears) in [("away", Hears::Others), ("beside", Hears::Both)] {
        listen(cx, station, hears)?;
        scan(cx, name, (hears == Hears::Both).then_some(AP))?;
        listen(cx, station, Hears::Network)?;
        for way in [((AP, 0), (station, 0)), ((station, 0), (AP, 0))] {
            one_way(cx, way, 0, &format!("scans/behind-{name}"))?;
        }
    }
    Ok(())
}

/// The scan `name` of the station, `beside` sending to it meanwhile.
fn scan(cx: &mut Cx<'_>, name: &str, beside: Option<&str>) -> Result<(), Failure> {
    let [_, station] = STATIONS;
    take(cx, station)?;
    let mut posted = None;
    if let Some(role) = beside {
        let send = Send {
            to: 0,
            first: 0,
            frames: FRAMES,
            pace: BESIDE_PACE,
            category: Category::BestEffort,
        };
        posted = Some((role, cx.device(role)?.post(send)?));
    }
    let probe = Probe {
        frames: GROUP_FRAMES,
    };
    let probed = cx.device(station)?.call(probe, STEP)?;
    let mut acknowledged = 0;
    if let Some((role, posted)) = posted {
        let sent = cx.device(role)?.wait(posted, STEP)?;
        keep(cx, role, &format!("scans/{name}/sent"), &sent);
        acknowledged = settled(role, sent)?.acknowledged;
        check(
            acknowledged >= const { FRAMES / 2 },
            format!("scans: {name}: {role} was acknowledged {acknowledged} frames"),
        )?;
    }
    let received = take(cx, station)?;
    keep(cx, station, &format!("scans/{name}/received"), &received);
    let [of, ..] = received.from;
    check(
        probed == Probed::Sent(GROUP_FRAMES)
            && (const { GROUP_FRAMES / 10 * 9 }..=GROUP_FRAMES).contains(&received.probe_responses)
            && (acknowledged..=FRAMES).contains(&of.whole)
            && of.mismatched == 0
            && !received.needs_stop,
        format!("scans: {name}: {probed:?}, {station} received {received:?}"),
    )
}

/// An access point's beacons as a station of no network hears them, in a run and in the run behind its
/// stop. Between the two RF closes, so the second start finds the modem as nobody left it.
fn beacons(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [_, station] = STATIONS;
    boot(cx)?;
    start(cx, station)?;
    // A station that asks hears what comes from outside a network.
    let asked = cx.device(station)?.call(Probe { frames: 1 }, STEP)?;
    check(
        asked == Probed::Sent(1),
        format!("beacons: {station} asked: {asked:?}"),
    )?;
    for run in ["first", "second"] {
        start(cx, AP)?;
        take(cx, station)?;
        start_bss(cx, AP, Protection::Open)?;
        std::thread::sleep(BEACONING);
        let received = take(cx, station)?;
        let stopped = cx.device(AP)?.call(Stop {}, STEP)?;
        keep(cx, station, &format!("beacons/{run}-run"), &received);
        let Beacons {
            heard,
            risen,
            stamps,
            over_noise,
            kbps,
            untold,
            // The neighbours of the channel say how late: `beacons_under_load` compares it.
            late: _,
            late_sum: _,
            late_by: _,
        } = received.beacons;
        check(
            matches!(stopped, Stopped::Stopped { home: true, .. })
                && heard >= BEACONS_HEARD
                && risen.saturating_add(1) == heard
                // The TSF counts from this BSS's start.
                && stamps.is_some_and(|(first, last)| {
                    first < last && u128::from(last) <= BEACONING.as_micros().saturating_mul(2)
                })
                && over_noise.is_some_and(|(least, most)| OVER_NOISE.contains(&least) && OVER_NOISE.contains(&most))
                && kbps == Some((BEACON_KBPS, BEACON_KBPS))
                && untold == 0
                && !received.needs_stop,
            format!("beacons: the {run} run: {station} heard {received:?}, {AP} {stopped:?}"),
        )?;
        std::thread::sleep(RF_CLOSED);
    }
    Ok(())
}

/// What an access point sends while its beacons fall due.
#[derive(Clone, Copy)]
enum Load {
    Nothing,
    /// Voice alone, a frame a chain, at the slowest rate: the category that contends as a beacon does.
    Voice,
    /// Aggregates of best effort at the slowest rate of theirs.
    Aggregates,
}

/// An access point's beacons all go, and in the mean no later than by the chain on the air, whatever
/// it sends. A station of no network hears them, and reads of
/// each Timestamp how late it was.
fn beacons_under_load(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [client, listener] = STATIONS;
    boot(cx)?;
    let ap = start(cx, AP)?.access_point;
    let peer = start(cx, client)?.station;
    start(cx, listener)?;
    let asked = cx.device(listener)?.call(Probe { frames: 1 }, STEP)?;
    check(
        asked == Probed::Sent(1),
        format!("beacons-under-load: {listener} asked: {asked:?}"),
    )?;
    start_bss(cx, AP, Protection::Open)?;
    for (role, peer) in [(AP, peer), (client, ap)] {
        let link = Join {
            at: 0,
            peer,
            protection: Protection::Open,
            traffic: Traffic::Qos,
        };
        join(cx, role, link)?;
    }
    let agreed = cx.device(AP)?.call(Agree { at: 0, window: 16 }, STEP)?;
    check(
        matches!(agreed, Agreed::Agreed { window } if window > 1),
        format!("beacons-under-load: {AP} asked: {agreed:?}"),
    )?;
    let mut alone = None;
    for (load, name) in [
        (Load::Nothing, "nothing"),
        (Load::Voice, "voice"),
        (Load::Aggregates, "aggregates"),
        (Load::Nothing, "nothing-again"),
    ] {
        let (rate, category, later) = match load {
            Load::Nothing => (Rate::Ofdm24M, Category::BestEffort, 0),
            Load::Voice => (Rate::Dsss1M, Category::Voice, LATER_BY_VOICE),
            Load::Aggregates => (Rate::HtMcs0, Category::BestEffort, LATER_BY_AGGREGATES),
        };
        let set = cx.device(AP)?.call(SetRate { rate }, STEP)?;
        check(
            set == RateSet::Set,
            format!("beacons-under-load: {AP}: {set:?}"),
        )?;
        for role in [client, listener] {
            take(cx, role)?;
        }
        let began = std::time::Instant::now();
        let mut sends = Vec::new();
        while began.elapsed() < LOADED {
            if let Load::Nothing = load {
                std::thread::sleep(LOADED);
                break;
            }
            let send = Send {
                to: 0,
                first: 0,
                frames: FRAMES,
                pace: Pace::AtOnce,
                category,
            };
            sends.push(settled(AP, cx.device(AP)?.call(send, STEP)?)?);
        }
        let received = take(cx, listener)?;
        keep(cx, AP, &format!("beacons-under-load/{name}/sent"), &sends);
        keep(
            cx,
            listener,
            &format!("beacons-under-load/{name}/received"),
            &received,
        );
        let Beacons {
            heard,
            stamps,
            late_sum,
            ..
        } = received.beacons;
        // As many as fell due between the first heard and the last, both counted.
        let number = |stamp: u64| stamp.div_euclid(u64::from(BEACON_MICROS));
        let due = stamps.map_or(0, |(first, last)| {
            number(last).saturating_sub(number(first)).saturating_add(1)
        });
        let mean = late_sum.checked_div(u32::from(heard)).unwrap_or(u32::MAX);
        // The first row's, which the last one tells for the air's own.
        let alone = *alone.get_or_insert(mean);
        keep(
            cx,
            listener,
            &format!("beacons-under-load/{name}/mean-late"),
            &mean,
        );
        check(
            due >= LOADED_DUE
                && u64::from(heard).saturating_mul(10) >= due.saturating_mul(9)
                && match load {
                    Load::Nothing => true,
                    Load::Voice | Load::Aggregates => mean <= alone.saturating_add(later),
                }
                && sends.iter().all(|sent| sent.otherwise == 0)
                && match load {
                    Load::Nothing => true,
                    Load::Voice => sends.iter().all(|sent| sent.aggregates == 0),
                    Load::Aggregates => sends.iter().all(|sent| sent.longest > 1),
                }
                && !received.needs_stop,
            format!(
                "beacons-under-load: {name}: {due} fell due, {mean} us late in the mean, {alone} alone, {listener} heard {received:?}; {AP} sent {sends:?}"
            ),
        )?;
    }
    Ok(())
}

/// `from`'s frames to its group come whole to the station `to`: nobody repeats one, so the air may
/// lose some.
fn to_the_group(cx: &mut Cx<'_>, from: &str, to: &str, name: &str) -> Result<(), Failure> {
    take(cx, to)?;
    let sent = cx.device(from)?.call(
        SendGroup {
            first: 0,
            frames: GROUP_FRAMES,
        },
        STEP,
    )?;
    let received = take(cx, to)?;
    keep(cx, from, &format!("{name}/group-sent"), &sent);
    keep(cx, to, &format!("{name}/group-received"), &received);
    check(
        matches!(sent, GroupSent::Sent { .. })
            && received.group.whole >= const { GROUP_FRAMES / 10 * 9 }
            && received.group.whole <= GROUP_FRAMES
            && received.group.mismatched == 0
            && !received.needs_stop,
        format!("{name}: {from} sent {sent:?} to its group, {to} received {received:?}"),
    )
}

/// Which of the two group keys of a radio that is both is written first.
#[derive(Clone, Copy)]
enum First {
    /// Its station's alone, and its access point has no BSS.
    StationsAlone,
    Stations,
    AccessPoints,
}

/// A radio that is both holds two group keys of one Key ID: that of `ap`'s network, under which it
/// receives, and that of its own, under which it sends. The first opens the frames of `ap`'s group,
/// whatever the order in which the two were written.
fn one_key_id(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [both, client] = STATIONS;
    let (theirs, ours) = (Key::Third, Key::Fourth);
    let mut failed = Vec::new();
    for (name, first) in [
        ("stations-alone", First::StationsAlone),
        ("stations-first", First::Stations),
        ("access-points-first", First::AccessPoints),
    ] {
        boot(cx)?;
        let ap = start(cx, AP)?;
        let own = start(cx, both)?;
        let station = start(cx, client)?;
        start_bss(cx, AP, Protection::Sealed(theirs))?;
        if let First::AccessPoints = first {
            start_bss(cx, both, Protection::Sealed(ours))?;
        }
        link(
            cx,
            (AP, 0, ap.access_point),
            (both, 0, own.station),
            Protection::Sealed(Key::First),
        )?;
        hear_group(cx, both, theirs)?;
        if let First::Stations = first {
            start_bss(cx, both, Protection::Sealed(ours))?;
        }
        failed.extend(to_the_group(cx, AP, both, name).err());
        if let First::StationsAlone = first {
            continue;
        }
        link(
            cx,
            (both, 1, own.access_point),
            (client, 0, station.station),
            Protection::Sealed(Key::Second),
        )?;
        hear_group(cx, client, ours)?;
        failed.extend(to_the_group(cx, both, client, &format!("{name}-own")).err());
        for way in [((both, 1), (client, 0)), ((client, 0), (both, 1))] {
            one_way(cx, way, 0, name)?;
        }
    }
    failed.into_iter().next().map_or(Ok(()), Err)
}

/// The other interface of a radio that is both.
const fn other(of: Interface) -> Interface {
    match of {
        Interface::Station => Interface::AccessPoint,
        Interface::AccessPoint => Interface::Station,
    }
}

/// One interface of a radio that is both ends whole and begins again under a new key, over a stream of
/// the other's in both ways: that stream loses nothing that was acknowledged, and behind it both
/// interfaces carry frames both ways. Each interface in its turn.
fn one_interface_ends(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [both, client] = STATIONS;
    boot(cx)?;
    let ap = start(cx, AP)?;
    let own = start(cx, both)?;
    let station = start(cx, client)?;
    // Of each interface: its number for its peer, the address that the peer knows, the peer.
    let side = |of| match of {
        Interface::Station => (0, own.station, AP, ap.access_point),
        Interface::AccessPoint => (1, own.access_point, client, station.station),
    };
    let begins = |cx: &mut Cx<'_>, of, key| {
        if let Interface::AccessPoint = of {
            start_bss(cx, both, Protection::Sealed(Key::Fourth))?;
        }
        let (at, _, _, peer) = side(of);
        join(
            cx,
            both,
            Join {
                at,
                peer,
                protection: Protection::Sealed(key),
                traffic: Traffic::Plain,
            },
        )
    };
    for of in [Interface::Station, Interface::AccessPoint] {
        let (_, address, role, _) = side(of);
        begins(cx, of, Key::First)?;
        join(
            cx,
            role,
            Join {
                at: 0,
                peer: address,
                protection: Protection::Sealed(Key::First),
                traffic: Traffic::Plain,
            },
        )?;
    }
    for of in [Interface::Station, Interface::AccessPoint] {
        let (_, _, ended_peer, _) = side(of);
        let (beside, _, streams, _) = side(other(of));
        for (turn, key) in (0..TURNS).zip([Key::Second, Key::First].into_iter().cycle()) {
            let name = format!("{of:?}-ends-{turn}");
            for role in [both, streams] {
                take(cx, role)?;
            }
            let stream = cx.device(streams)?.post(Send {
                to: 0,
                first: 0,
                frames: FRAMES,
                pace: BESIDE_PACE,
                category: Category::BestEffort,
            })?;
            let ended = cx.device(both)?.call(
                EndInterface {
                    of,
                    beside,
                    first: 0,
                    frames: BESIDE,
                },
                STEP,
            )?;
            begins(cx, of, key)?;
            let meanwhile = take(cx, both)?;
            let sent = cx.device(streams)?.wait(stream, STEP)?;
            let behind = take(cx, both)?;
            let received = take(cx, streams)?;
            keep(cx, both, &format!("{name}/ended"), &ended);
            keep(cx, both, &format!("{name}/received-meanwhile"), &meanwhile);
            keep(cx, both, &format!("{name}/received-behind"), &behind);
            keep(cx, streams, &format!("{name}/sent"), &sent);
            keep(cx, streams, &format!("{name}/received"), &received);
            unbroken(
                &name,
                usize::from(beside),
                (&ended, &settled(streams, sent)?),
                (&meanwhile, &behind, &received),
            )?;
            // The peer of the interface that ended learns of its new link as a controller tells it.
            renew(cx, ended_peer, 0, key)?;
            for way in [
                ((AP, 0), (both, 0)),
                ((both, 0), (AP, 0)),
                ((client, 0), (both, 1)),
                ((both, 1), (client, 0)),
            ] {
                one_way(cx, way, 0, &name)?;
            }
        }
    }
    Ok(())
}

/// The stream of `beside` lasted over the end and the new beginning, and came whole both ways.
fn unbroken(
    name: &str,
    beside: usize,
    (ended, sent): (&InterfaceEnded, &Settled),
    (meanwhile, behind, received): (&Received, &Received, &Received),
) -> Result<(), Failure> {
    let InterfaceEnded::Ended { settled, .. } = ended else {
        return Err(Failure::Fail(format!("{name}: {ended:?}")));
    };
    let of = |counts: &Received| counts.from.get(beside).copied().unwrap_or_default();
    let (first, second) = (of(meanwhile), of(behind));
    let [to_peer, ..] = received.from;
    let came = first.whole.saturating_add(second.whole);
    check(
        // The new beginning lay in the middle of it.
        first.whole > 0
            && second.whole > 0
            && by_their_interrupts(sent)
            && sent.acknowledged >= const { FRAMES / 10 * 9 }
            && (sent.acknowledged..=FRAMES).contains(&came)
            && settled.by_interrupt == BESIDE
            && settled.acknowledged >= const { BESIDE / 10 * 9 }
            && (settled.acknowledged..=BESIDE).contains(&to_peer.whole)
            && [first, second, to_peer]
                .iter()
                .all(|of| (of.mismatched, of.behind) == (0, 0))
            && [meanwhile, behind]
                .iter()
                .all(|counts| (counts.earlier_key, counts.refused) == (0, 0) && !counts.needs_stop),
        format!(
            "{name}: {ended:?}, the other's peer sent {sent:?} and received {received:?}; \
             came {meanwhile:?}, then {behind:?}"
        ),
    )
}

/// The access point ends without a word to its radio while both stations send to it, and starts
/// again: the reset took the modem down with the harts, so nothing wrote into the memory of the
/// start that came, and its radio runs as the first did.
fn ends_under_a_stream(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut wrong = Vec::new();
    boot(cx)?;
    let stations = meet_as(cx, Protection::Open, Protection::Open)?.stations;
    let cold = cx.device(AP)?.call(AskStart {}, STEP)?;
    keep(cx, AP, "ends/cold", &cold);
    for (way, name) in [(Ends::Restart, "restart"), (Ends::Trapped, "trap")] {
        for round in 0..ENDS {
            let name = format!("ends/{name}-{round}");
            let (told, found) = end_once(cx, way, &name)?;
            wrong.extend(unlike(way, cold, &told, found).map(|unlike| format!("{name}: {unlike}")));
            meet_again(cx, &stations)?;
            for (at, station) in numbered() {
                one_way(cx, ((station, 0), (AP, at)), 0, &name)?;
            }
        }
    }
    check(wrong.is_empty(), wrong.join("; "))
}

/// End the access point `way` under the frames of both stations; what its next start is told, and
/// how it found the radio.
fn end_once(cx: &mut Cx<'_>, way: Ends, name: &str) -> Result<(BootEvidence, Started), Failure> {
    // Asked before the streams run, so that none ends while the host is late.
    let ending = cx.device(AP)?.post(End {
        way,
        behind: ENDS_BEHIND,
    })?;
    let mut posted = Vec::new();
    for station in STATIONS {
        posted.push(cx.device(station)?.post(Send {
            to: 0,
            first: 0,
            frames: FRAMES,
            pace: RELAY_PACE,
            category: Category::BestEffort,
        })?);
    }
    let ending = cx.device(AP)?.wait(ending, STEP);
    let ending = match ending {
        Ok(ending) => ending,
        Err(unanswered) => {
            // What the stations sent says whose the fault is.
            for (station, posted) in STATIONS.into_iter().zip(posted) {
                let sent = cx.device(station)?.wait(posted, STEP)?;
                keep(cx, station, &format!("{name}/sent"), &sent);
            }
            return Err(unanswered);
        }
    };
    check(ending == Ending::Ends, format!("{name}: {AP}: {ending:?}"))?;
    let ap = cx.device(AP)?;
    ap.leaves_its_boot(STEP)?;
    ap.follow_restart()?;
    let told = ap.call(GetBootStatus, STEP)?;
    let found = ap.call(AskStart {}, STEP)?;
    let mut lost = Vec::new();
    for (station, posted) in STATIONS.into_iter().zip(posted) {
        let sent = cx.device(station)?.wait(posted, STEP)?;
        lost.push(settled(station, sent)?);
    }
    cx.measure(
        format!("{AP}/{name}/next-start"),
        serde_json::json!({
            "cause": told.raw_reset_reason,
            "end": format!("{:?}", told.end),
            "starts": told.starts,
            "found": found,
            "streams": lost,
        }),
    );
    // The stream ran before the end and behind it: else the end was under none.
    check(
        lost.iter()
            .all(|settled| settled.acknowledged > 0 && settled.unanswered > 0),
        format!("{name}: the streams did not outlast the end: {lost:?}"),
    )?;
    Ok((told, found))
}

/// What of the start behind the end `way` is not as it should be. `cold` is how the first start
/// found the radio, behind the host's reset.
fn unlike(way: Ends, cold: Started, told: &BootEvidence, found: Started) -> Option<String> {
    let as_asked = match (&told.end, way) {
        (evidence::End::Restart, Ends::Restart) => true,
        (evidence::End::Exception(fault), Ends::Trapped) => {
            fault.trap.mcause & CAUSE == ILLEGAL_INSTRUCTION
        }
        _ => false,
    };
    // Each start answered the host before its end, and so was a well one: its end begins a row.
    let whole = as_asked && told.raw_reset_reason == SOFTWARE && told.starts == 1 && found == cold;
    (!whole).then(|| {
        format!(
            "after {way:?} the cause {:#x}, {:?}, {} starts; the radio {found:x?}, cold {cold:x?}",
            told.raw_reset_reason, told.end, told.starts
        )
    })
}

/// Start the access point again and link it with the stations, which run on and are linked still.
fn meet_again(cx: &mut Cx<'_>, stations: &[[u8; 6]]) -> Result<(), Failure> {
    start(cx, AP)?;
    for (at, &peer) in (0..).zip(stations) {
        join(
            cx,
            AP,
            Join {
                at,
                peer,
                protection: Protection::Open,
                traffic: Traffic::Plain,
            },
        )?;
    }
    Ok(())
}

/// A stop leaves every board as its first start found it, and the second run is as the first: in the
/// open, though keys were there.
fn second_start(cx: &mut Cx<'_>) -> Result<(), Failure> {
    afresh(cx, Protection::Sealed(Key::First))?;
    every_way(cx, 0, "first-run")?;
    all_stop(cx)?;
    meet(cx, Protection::Open)?;
    every_way(cx, 0, "second-run")
}

/// Every board's radio stopped, everything home.
fn all_stop(cx: &mut Cx<'_>) -> Result<(), Failure> {
    for role in boards() {
        let stopped = cx.device(role)?.call(Stop {}, STEP)?;
        keep(cx, role, "stopped", &stopped);
        check(
            matches!(
                stopped,
                Stopped::Stopped {
                    home: true,
                    anomaly: false,
                    ..
                }
            ),
            format!("{role}: stop: {stopped:?}"),
        )?;
    }
    Ok(())
}

/// The installations made anew in one boot, of a radio that ran.
const REINSTALLED: u32 = 3;

/// Each board stops, releases its installation and makes the next over the same memory, and every
/// frame goes as in the first; a running radio's installation is not released.
fn second_installation(cx: &mut Cx<'_>) -> Result<(), Failure> {
    afresh(cx, Protection::Sealed(Key::First))?;
    every_way(cx, 0, "installation-0")?;
    for role in boards() {
        let up = cx.device(role)?.call(Reinstall {}, STEP)?;
        let refused = Reinstalled::Refused(Refusal::AlreadyUp);
        check(up == refused, format!("{role}: of a running radio: {up:?}"))?;
    }
    for round in 1..=REINSTALLED {
        all_stop(cx)?;
        for role in boards() {
            let answer = cx.device(role)?.call(Reinstall {}, STEP)?;
            keep(cx, role, "reinstalled", &answer);
            let released = Reinstalled::Released { released: round };
            check(answer == released, format!("{role}: {answer:?}"))?;
        }
        let protection = match round % 2 {
            0 => Protection::Open,
            _ => Protection::Sealed(Key::First),
        };
        meet(cx, protection)?;
        every_way(cx, 0, &format!("installation-{round}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
