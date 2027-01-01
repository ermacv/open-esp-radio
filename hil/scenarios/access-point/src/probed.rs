//! An access point that others ask for by its name while it serves a client.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use oer_hil_host_echo::link::{Beside, Goes, from_the_device_at, to_the_device};
use oer_hil_host_harness::{Case, Cx, Failure, Group, Main, Role, Scenario, check};
use oer_hil_services_access_point::Security;
use oer_hil_services_wifi_port::{
    BringUp, BroughtUp, Probe, Probed, Request as Port, SSID, Take, Taken,
};
use oer_protocols_host_link_wire::Service as _;
use oer_protocols_ieee802_wire::Eui48;
use serde_json::json;

use crate::loads::{BY_WPA2, Late, MORE_THAN_IT_CARRIES, Over};
use crate::network::{KEPT_OF_A_STREAM, NEEDS_OF_BOTH, Network, heard, the_router_listens};
use crate::others::came;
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
const CASES: [Case; 1] = [Case {
    name: "asked-fifty-times-a-second",
    within: Duration::from_secs(420),
    run: asked,
}];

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
                let probed = cx.device(ASKS)?.call(Probe { frames: FRAMES }, STEP)?;
                let Probed::Sent(sent) = probed else {
                    return Err(Failure::Fail(format!("{ASKS}: {probed:?}")));
                };
                *times = times.saturating_add(sent.into());
                match ends.recv_timeout(EACH.saturating_sub(begun.elapsed())) {
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            works
                .join()
                .map_err(|_| Failure::Defect("a measurement's thread panicked".to_owned()))
        })
    }
}
