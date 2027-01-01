//! An access point that others ask for by its name while it serves a client.

use std::collections::BTreeMap;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use oer_hil_host_air::open_ends;
use oer_hil_host_echo::link::{Beside, Goes, from_the_device_at, to_the_device};
use oer_hil_host_harness::{Case, Cx, Failure, Group, Main, Role, Scenario, check};
use oer_hil_services_access_point::Security;
use oer_hil_services_wifi_port::{
    Body, BringUp, BroughtUp, Forge, Forged, Probe, Probed, Request as Port, SSID, Take, Taken,
    forged,
};
use oer_protocols_host_link_wire::Service as _;
use oer_protocols_ieee802_wire::Eui48;
use serde_json::json;

use crate::loads::{BY_WPA2, Late, MORE_THAN_IT_CARRIES, Over};
use crate::network::{KEPT_OF_A_STREAM, NEEDS_OF_BOTH, Network, heard, the_router_listens};
use crate::others::{came, unread};
use crate::{DUT, awaits, clients, ends, halts, stands};

/// The board that asks.
const ASKS: &str = "asks";
const ROLES: &[Role] = &[
    Role::new(
        DUT,
        "hil-access-point",
        &[
            oer_hil_services_link::Request::KEYS,
            oer_hil_services_access_point::Request::KEYS,
        ],
    ),
    Role::new(ASKS, "esp32s31-port", &[Port::KEYS]),
];
const CASES: [Case; 2] = [
    Case {
        name: "asked-fifty-times-a-second",
        within: Duration::from_secs(420),
        run: asked,
    },
    Case {
        name: "strangers-in-a-flood",
        within: Duration::from_secs(420),
        run: flooded,
    },
];

/// The program of the scenario `name`.
pub fn main(name: &'static str) -> Main {
    let scenario = Scenario::with_roles(name, ROLES).using_air_exclusively();
    oer_hil_host_harness::main(
        &scenario,
        &[Group::built(&[(DUT, &["speed"]), (ASKS, &[])], &CASES).leasing(&NEEDS_OF_BOTH)],
    )
}

const STEP: Duration = Duration::from_secs(20);

/// The laptop's link both ways, alone and while a board sends fifty Probe Requests a second for the network: what of the speed
/// goes, how many of them were answered, and that the beacons go on.
fn asked(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let up = cx.device(ASKS)?.call(BringUp {}, STEP)?;
    check(
        matches!(up, BroughtUp::Up { .. }),
        format!("{ASKS} did not come up: {up:?}"),
    )?;
    let name = String::from_utf8_lossy(SSID).into_owned();
    let (network, _) = Network::called(cx, name, Security::Wpa2)?;
    network.serves(cx)?;
    let laptop = network.joined_by_the_laptop(cx, "laptop", BY_WPA2)?;
    let before = awaits(cx, |now| now.iter().count() == 1)?;
    let over = Over::the_laptop()?;
    let own = Eui48::new(stands(cx)?.own);
    for (name, mut asks) in [("alone", Asks::Nobody), ("asked", Asks::Times(0))] {
        answers(cx)?;
        let listens = the_router_listens(cx, &format!("{name}.pcap"), KEPT_OF_A_STREAM)?;
        let (sent, _) = from_the_device_at(cx, &over.socket, over.there, Goes::One, &mut asks)?;
        let taken = to_the_device(cx, &over.socket, MORE_THAN_IT_CARRIES, &mut asks)?;
        let file = heard(listens)?;
        let answered = answers(cx)?;
        let late = Late::of(&file, own)?;
        cx.measure(
            name,
            json!({
                "from_the_device": sent,
                "to_the_device": taken.told,
                "asked": asks.times(),
                "answered": answered,
                "beacons": late.told(),
            }),
        );
        late.heard(name)?;
        check(
            u32::from(answered) >= asks.times() / 2,
            format!("{answered} of {} requests were answered", asks.times()),
        )?;
    }
    check(
        came(&before, &clients(cx)?) == 0,
        "the laptop fell off and came again",
    )?;
    laptop.leaves()?;
    halts(cx)?;
    ends(cx)
}

/// The laptop's link both ways, alone and while a board sends Data from one address after another that nobody has, open and then
/// sealed: what of the speed goes, how many were sent, and how many the access point told that they are nobody.
fn flooded(cx: &mut Cx<'_>) -> Result<(), Failure> {
    /// The access point tells so many strangers a second, and the capture's clock is another.
    const TOLD_A_SECOND: usize = 5;
    /// The reason of a frame that a station which is not authenticated may not send (IEEE Std 802.11-2024, 9.4.1.7).
    const NOT_AUTHENTICATED: u16 = 6;
    let up = cx.device(ASKS)?.call(BringUp {}, STEP)?;
    check(
        matches!(up, BroughtUp::Up { .. }),
        format!("{ASKS} did not come up: {up:?}"),
    )?;
    let (network, _) = Network::named(cx, Security::Wpa2)?;
    network.serves(cx)?;
    let laptop = network.joined_by_the_laptop(cx, "laptop", BY_WPA2)?;
    let before = awaits(cx, |now| now.iter().count() == 1)?;
    let over = Over::the_laptop()?;
    let to = stands(cx)?.own;
    let mut all = Vec::new();
    for (name, body) in [
        ("alone", None),
        ("open", Some(Body::Open)),
        ("sealed", Some(Body::Sealed)),
    ] {
        let mut floods = Floods { to, body, sent: 0 };
        let listens = the_router_listens(cx, &format!("{name}.pcap"), KEPT_OF_A_STREAM)?;
        let (sent, _) = from_the_device_at(cx, &over.socket, over.there, Goes::One, &mut floods)?;
        let taken = to_the_device(cx, &over.socket, MORE_THAN_IT_CARRIES, &mut floods)?;
        let file = heard(listens)?;
        let late = Late::of(&file, Eui48::new(to))?;
        let ends = open_ends(&file, Eui48::new(to)).map_err(unread)?;
        // Nobody acknowledges an answer to such a one, so each is sent again and again.
        let mut strangers = BTreeMap::new();
        for end in ends
            .iter()
            .filter(|end| end.to.octets().starts_with(&forged(0)[..4]))
        {
            strangers.entry(end.to.octets()).or_insert(end.at);
        }
        let most = strangers
            .values()
            .map(|first| {
                let second = *first..first.saturating_add(Duration::from_secs(1));
                strangers.values().filter(|at| second.contains(at)).count()
            })
            .max()
            .unwrap_or(0);
        cx.measure(
            name,
            json!({
                "from_the_device": sent,
                "to_the_device": taken.told,
                "forged": floods.sent,
                "strangers_told": strangers.len(),
                "most_a_second": most,
                "beacons": late.told(),
            }),
        );
        all.push((name, body, late, most, strangers.len(), ends));
    }
    for (name, body, late, most, strangers, ends) in all {
        late.heard(name)?;
        check(
            most <= TOLD_A_SECOND,
            format!("{name}: {most} strangers were told in a second"),
        )?;
        check(
            body.is_some() == (strangers > 0),
            format!("{name}: {strangers} strangers were told"),
        )?;
        check(
            ends.iter().all(|end| {
                end.reason == NOT_AUTHENTICATED && end.to.octets().starts_with(&forged(0)[..4])
            }),
            format!("{name}: others were told, or otherwise: {ends:?}"),
        )?;
    }
    check(
        came(&before, &clients(cx)?) == 0,
        "the laptop fell off and came again",
    )?;
    laptop.leaves()?;
    halts(cx)?;
    ends(cx)
}

/// The Probe Responses that the other board had since this was asked last.
fn answers(cx: &mut Cx<'_>) -> Result<u16, Failure> {
    match cx.device(ASKS)?.call(Take {}, STEP)? {
        Taken::Taken(received) => Ok(received.probe_responses),
        other @ Taken::Refused(_) => Err(Failure::Fail(format!("{ASKS}: {other:?}"))),
    }
}

/// Whether the other board asks beside a measurement, and how often it did.
enum Asks {
    Nobody,
    Times(u32),
}

impl Asks {
    const fn times(&self) -> u32 {
        match self {
            Self::Nobody => 0,
            Self::Times(times) => *times,
        }
    }
}

impl Beside for Asks {
    fn while_it_goes<T: Send>(
        &mut self,
        cx: &mut Cx<'_>,
        work: impl FnOnce() -> T + Send,
    ) -> Result<T, Failure> {
        /// So many at once, so often.
        const FRAMES: u16 = 10;
        const EACH: Duration = Duration::from_millis(200);
        let Self::Times(times) = self else {
            return Ok(work());
        };
        again_while(EACH, work, || {
            let probed = cx.device(ASKS)?.call(Probe { frames: FRAMES }, STEP)?;
            let Probed::Sent(sent) = probed else {
                return Err(Failure::Fail(format!("{ASKS}: {probed:?}")));
            };
            *times = times.saturating_add(sent.into());
            Ok(())
        })
    }
}

/// Another board's Data to `to` beside a measurement, `None` of it or as fast as the board sends, and what went.
struct Floods {
    to: [u8; 6],
    body: Option<Body>,
    sent: u32,
}

impl Beside for Floods {
    fn while_it_goes<T: Send>(
        &mut self,
        cx: &mut Cx<'_>,
        work: impl FnOnce() -> T + Send,
    ) -> Result<T, Failure> {
        const FRAMES: u16 = 100;
        let Some(body) = self.body else {
            return Ok(work());
        };
        again_while(Duration::ZERO, work, || {
            let asked = Forge {
                to: self.to,
                body,
                // Each address once in a while that is longer than the run.
                first: u16::try_from(self.sent % 0x1_0000).unwrap_or(0),
                frames: FRAMES,
            };
            let forged = cx.device(ASKS)?.call(asked, STEP)?;
            let Forged::Sent(frames) = forged else {
                return Err(Failure::Fail(format!("{ASKS}: {forged:?}")));
            };
            self.sent = self.sent.saturating_add(frames.into());
            Ok(())
        })
    }
}

/// Do `work`, and meanwhile `act` again and again, `each` behind the other at the least.
fn again_while<T: Send>(
    each: Duration,
    work: impl FnOnce() -> T + Send,
    mut act: impl FnMut() -> Result<(), Failure>,
) -> Result<T, Failure> {
    std::thread::scope(|scope| {
        let (over, ends) = mpsc::channel();
        let works = scope.spawn(move || {
            let done = work();
            // Nobody waits for it any more where the asking failed.
            let _gone = over.send(());
            done
        });
        loop {
            let begun = Instant::now();
            act()?;
            match ends.recv_timeout(each.saturating_sub(begun.elapsed())) {
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        works
            .join()
            .map_err(|_| Failure::Defect("a measurement's thread panicked".to_owned()))
    })
}
