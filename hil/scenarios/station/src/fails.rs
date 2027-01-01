//! A station whose radio fails, by the probe that makes it fail: it says why, and comes back.

use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use oer_hil_host_echo::link::{
    Goes, OCTETS, difference, first_echo, from_the_device, own_chains, own_stops, paced, socket_to,
    speed,
};
use oer_hil_host_harness::{Case, Cx, Failure, Group, Main, Scenario, check};
use oer_hil_services_link::{ChainEnd, HandlerCause, OwnStops, RingSaw, TransmitSaw};
use oer_hil_services_station::{Connect, Connected, LinkStands, Security, Why};
use oer_hil_services_station_fails::{Cause, Provoke, Provoked};
use oer_lab_records::router::{RouterChannelWidth, RouterFormat, RouterSecurity};
use oer_protocols_host_link_wire::Service as _;
use serde_json::json;

use crate::network::{self, Network};
use crate::station::{ANSWER, DUT, joins, leases, names, stands};
use crate::{LINK, leaves};

const CASES: [Case; 6] = [
    Case {
        name: "fatal",
        within: WITHIN,
        run: |cx| comes_back(cx, Cause::Fatal),
    },
    Case {
        name: "nothing",
        within: WITHIN,
        run: |cx| comes_back(cx, Cause::Nothing),
    },
    Case {
        name: "walker",
        within: WITHIN,
        run: |cx| comes_back(cx, Cause::Walker),
    },
    Case {
        name: "no-end",
        within: WITHIN,
        run: |cx| comes_back(cx, Cause::NoEnd),
    },
    Case {
        name: "completion",
        within: WITHIN,
        run: |cx| comes_back(cx, Cause::Completion),
    },
    Case {
        name: "five-in-a-row",
        within: Duration::from_secs(240),
        run: five_in_a_row,
    },
];
const WITHIN: Duration = Duration::from_secs(480);

/// How often each cause is made.
const TIMES: usize = 3;
/// How soon the station is linked again.
const SOON: Duration = Duration::from_secs(10);
/// A radio that is well for so long has failed for the first time again, by the image's policy.
const WELL: Duration = Duration::from_secs(61);
/// The policy's failures in a row behind which the radio stays off.
const IN_A_ROW: u32 = 5;
const LOOK: Duration = Duration::from_millis(20);

pub fn main() -> Main {
    let scenario = Scenario::new(
        "station-fails",
        "esp32s31-station-fails",
        &[
            oer_hil_services_station_fails::Request::KEYS,
            oer_hil_services_link::Request::KEYS,
            oer_hil_services_station::Request::KEYS,
        ],
    )
    .using_air_exclusively();
    oer_hil_host_harness::main(
        &scenario,
        &[Group::built(&[("dut", &["speed"])], &CASES).leasing(&network::WIDE_NEEDS)],
    )
}

/// The station in a network of 40 MHz, and its address there.
fn joined(cx: &mut Cx<'_>) -> Result<Ipv4Addr, Failure> {
    let format = RouterFormat::Ht(RouterChannelWidth::Mhz40Below);
    let network = Network::of(cx, RouterSecurity::Wpa3, format)?;
    names(cx, &network, Security::Wpa3, network.passphrase())?;
    joins(cx, LINK)?;
    leases(cx, LINK)
}

/// What the radio is to have seen of `cause`, and nothing of another's.
fn is_told(own: &OwnStops, cause: Cause) -> bool {
    let none = OwnStops {
        stops: own.stops,
        ..OwnStops::default()
    };
    match cause {
        Cause::Fatal | Cause::Nothing => {
            let (name, kept) = if cause == Cause::Fatal {
                (HandlerCause::Fatal, true)
            } else {
                (HandlerCause::Nothing, false)
            };
            own.handler.is_some_and(|saw| {
                saw.causes.iter().flatten().eq([&name]) && saw.raw.is_some() == kept
            }) && OwnStops {
                handler: None,
                ..*own
            } == none
        }
        Cause::Walker => {
            matches!(
                own.ring,
                Some(RingSaw::LastOutside { .. } | RingSaw::NextOutside { .. })
            ) && OwnStops { ring: None, ..*own } == none
        }
        Cause::Ends => false,
        Cause::NoEnd => {
            matches!(
                own.transmit,
                Some(TransmitSaw {
                    end: ChainEnd::None,
                    ..
                })
            ) && OwnStops {
                transmit: None,
                ..*own
            } == none
        }
        Cause::Completion => {
            matches!(
                own.transmit,
                Some(TransmitSaw {
                    end: ChainEnd::Status { status: 3, .. },
                    ..
                })
            ) && OwnStops {
                transmit: None,
                ..*own
            } == none
        }
    }
}

/// What the station said of a failure, and how long it took.
struct Failed {
    own: OwnStops,
    /// Every word of its link, from the cause on.
    said: Vec<LinkStands>,
    to_the_stop: Duration,
}

/// `cause` is made under data of `address` both ways, and the station is read until `is_over` of its link.
fn fails(
    cx: &mut Cx<'_>,
    address: Ipv4Addr,
    cause: Cause,
    (is_over, why): (impl Fn(LinkStands) -> bool, Why),
) -> Result<Failed, Failure> {
    let socket = socket_to(address)?;
    let before = own_stops(cx)?;
    let fell = stands(cx)?.interrupted;
    // The device's echo sends each back.
    let sender =
        std::thread::spawn(move || paced(&socket, (20_000_000, OCTETS), Duration::from_secs(3)));
    std::thread::sleep(Duration::from_secs(1));
    let begun = Instant::now();
    let provoked = cx.device(DUT)?.call(Provoke { cause }, ANSWER)?;
    cx.measure("provoked", json!(format!("{cause:?}: {provoked:x?}")));
    check(
        matches!(provoked, Provoked::Written { .. }),
        format!("{cause:?} was not made: {provoked:?}"),
    )?;
    let begun = if cause == Cause::NoEnd {
        on_the_air(cx, address, before.stops, begun)?
    } else {
        begun
    };
    let mut said = Vec::new();
    let mut stopped = None;
    let came = loop {
        let now = stands(cx)?;
        if stopped.is_none() && own_stops(cx)?.stops != before.stops {
            stopped = Some(begun.elapsed());
        }
        if said.last() != Some(&now.link) {
            said.push(now.link);
        }
        if let Some(to_the_stop) = stopped
            && (now.interrupted != fell || matches!(now.link, LinkStands::GivenUp(_)))
            && is_over(now.link)
        {
            break to_the_stop;
        }
        check(
            begun.elapsed() < SOON,
            format!("{cause:?}, and behind {SOON:?} the station said {said:?}"),
        )?;
        std::thread::sleep(LOOK);
    };
    let took = begun.elapsed();
    sender
        .join()
        .map_err(|_| Failure::Defect("the sender of this host ended".to_owned()))?;
    let own = own_stops(cx)?;
    cx.measure(
        "failed",
        json!({
            "own_stops": format!("{own:?}"),
            "said": format!("{said:?}"),
            "to_the_stop_ms": came.as_millis(),
            "whole_ms": took.as_millis(),
        }),
    );
    // An attempt of the way back may fail too, and is the last failure then.
    let last = stands(cx)?;
    cx.measure(
        "failures",
        json!({ "all": last.failures, "last": format!("{:?}", last.last_failure) }),
    );
    check(
        said.iter()
            .any(|link| *link == LinkStands::Interrupted(why) || *link == LinkStands::GivenUp(why)),
        format!("the station does not say that its link ended by {why:?}: {said:?}"),
    )?;
    check(
        own.stops == before.stops.wrapping_add(1),
        format!("{} stops behind {}", own.stops, before.stops),
    )?;
    Ok(Failed {
        own,
        said,
        to_the_stop: came,
    })
}

/// The stop for a chain without an end, which the word makes of one that is on the air alone. One that is not finds no free
/// channel: the port takes it back by its timeout's edge, as on a busy channel, and goes on. Then the word is written back,
/// the device answers as before, and the word is written again. Gives when the one that took was written.
fn on_the_air(
    cx: &mut Cx<'_>,
    address: Ipv4Addr,
    stops: u32,
    mut written: Instant,
) -> Result<Instant, Failure> {
    /// The port's bound of an exchange is some half a second.
    const BOUND: Duration = Duration::from_secs(2);
    const TRIES: usize = 10;
    for number in 0..TRIES {
        while written.elapsed() < BOUND {
            if own_stops(cx)?.stops != stops {
                return Ok(written);
            }
            std::thread::sleep(LOOK);
        }
        let held = own_chains(cx)?;
        // Chains are wanted, and none goes.
        let asked = socket_to(address)?;
        paced(&asked, (1_000_000, OCTETS), Duration::from_secs(1));
        let waited = own_chains(cx)?;
        let call = |cx: &mut Cx<'_>, cause| cx.device(DUT)?.call(Provoke { cause }, ANSWER);
        let back = call(cx, Cause::Ends)?;
        let to_the_echo = first_echo(address, SOON)?;
        let goes = own_chains(cx)?;
        cx.measure(
            "not-on-the-air",
            json!({
                "number": number,
                "written_back": format!("{back:x?}"),
                "chains_held": difference(&held, &waited),
                "chains_behind": difference(&waited, &goes),
                "to_the_echo_ms": to_the_echo.as_millis(),
            }),
        );
        let sender =
            std::thread::spawn(move || paced(&asked, (20_000_000, OCTETS), Duration::from_secs(1)));
        std::thread::sleep(Duration::from_millis(300));
        written = Instant::now();
        call(cx, Cause::NoEnd)?;
        sender
            .join()
            .map_err(|_| Failure::Defect("the sender of this host ended".to_owned()))?;
    }
    Err(Failure::NotJudged(
        oer_hil_host_harness::Cause::Evidence,
        "no chain was on the air as the word was written".to_owned(),
    ))
}

/// What the device sends in ten seconds, in Mbit/s.
fn sends(cx: &mut Cx<'_>, address: Ipv4Addr) -> Result<f64, Failure> {
    let (sent, _) = from_the_device(cx, &socket_to(address)?, Goes::One, &mut ())?;
    Ok(speed(&sent))
}

/// Three times: the radio stops by `cause` and says so, the station is linked again within ten seconds, and sends as
/// before.
fn comes_back(cx: &mut Cx<'_>, cause: Cause) -> Result<(), Failure> {
    let mut address = joined(cx)?;
    let before = sends(cx, address)?;
    cx.measure("sent-before", json!({ "mbit_per_s": before }));
    for time in 0..TIMES {
        let linked = |link| matches!(link, LinkStands::Linked(_));
        let failed = fails(cx, address, cause, (linked, Why::PortFailed))?;
        let well = Instant::now();
        address = leases(cx, LINK)?;
        let to_the_echo = first_echo(address, LINK)?;
        let behind = sends(cx, address)?;
        cx.measure(
            "came-back",
            json!({
                "time": time,
                "to_the_stop_ms": failed.to_the_stop.as_millis(),
                "to_the_echo_ms": to_the_echo.as_millis(),
                "mbit_per_s": behind,
            }),
        );
        check(
            is_told(&failed.own, cause),
            format!("{cause:?} is told so: {:?}", failed.own),
        )?;
        check(
            behind >= before * 0.9,
            format!("{behind} Mbit/s behind it, {before} before"),
        )?;
        std::thread::sleep(WELL.saturating_sub(well.elapsed()));
    }
    leaves(cx)
}

/// The fatal assertion each time that the link stands again: behind the fifth in a row the radio stays off, until the
/// host asks for the network anew.
fn five_in_a_row(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut address = joined(cx)?;
    for time in 1..=IN_A_ROW {
        let last = time == IN_A_ROW;
        let is_over = |link| match link {
            LinkStands::Linked(_) => !last,
            LinkStands::GivenUp(_) => last,
            LinkStands::None | LinkStands::Interrupted(_) => false,
        };
        // A radio that is off is the last failure's word: the record has the cause of both.
        let why = if last { Why::Radio } else { Why::PortFailed };
        let failed = fails(cx, address, Cause::Fatal, (is_over, why))?;
        check(
            is_told(&failed.own, Cause::Fatal),
            format!("the assertion is told so: {:?}", failed.own),
        )?;
        if last {
            check(
                failed.said.last() == Some(&LinkStands::GivenUp(Why::Radio)),
                format!("it gave up by {:?}", failed.said.last()),
            )?;
        } else {
            address = leases(cx, LINK)?;
        }
    }
    std::thread::sleep(SOON);
    let now = stands(cx)?.link;
    check(
        now == LinkStands::GivenUp(Why::Radio),
        format!("behind {SOON:?} the station says {now:?}"),
    )?;
    let begun = Instant::now();
    let asked = cx.device(DUT)?.call(Connect, LINK)?;
    cx.measure(
        "asked-again",
        json!({ "came_to": format!("{asked:?}"), "ms": begun.elapsed().as_millis() }),
    );
    check(
        matches!(asked, Connected::Linked(_)),
        format!("asked again, the station says {asked:?}"),
    )?;
    let address = leases(cx, LINK)?;
    let sent = sends(cx, address)?;
    cx.measure("sends-behind-it", json!({ "mbit_per_s": sent }));
    leaves(cx)
}
