//! A station that stands linked for longer than a word of microseconds lasts.

use oer_hil_host_harness::{Case, Cx, Failure, Group, Main, Scenario, check};
use oer_hil_services_station::{LinkStands, Request, Security};
use oer_protocols_host_link_wire::Service as _;
use serde_json::json;

use crate::station::{joins, leases, names, stands};
use crate::{LINK, STREAM, ends, in_a_network, leaves, network, refused, traffic};

const SCENARIO: Scenario =
    Scenario::new("station-by-night", "hil-station", &[Request::KEYS]).using_air_exclusively();

const CASES: [Case; 1] = [Case {
    name: "eighty-five-minutes",
    run: eighty_five_minutes,
}];

/// Parts of five minutes, of ten echoes a second.
const PARTS: u32 = 17;
const ECHOES: u32 = 3_000;
/// Of a part, how many may be missing.
const MISSING: usize = 30;

/// The program of the scenario `station-by-night`.
pub fn main() -> Main {
    let group = Group::any(&CASES).leasing(&network::NEEDS);
    oer_hil_host_harness::main(&SCENARIO, &[group])
}

fn eighty_five_minutes(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, first) = in_a_network(cx)?;
    let address = leases(cx, LINK)?;
    let before = stands(cx)?;
    for part in 1..=PARTS {
        let missing = traffic::steady(address, ECHOES)?;
        let now = stands(cx)?;
        let lost = refused(cx)?;
        cx.measure(
            format!("part-{part}"),
            json!({
                "missing": missing.len(),
                "linked_for_us": now.now_us.saturating_sub(before.linked_us),
                "leased_us": now.leased_us,
                "lost_for_want_of_room": lost.for_want_of_room(),
                "refused": format!("{lost:?}"),
            }),
        );
        check(
            now.interrupted == before.interrupted && matches!(now.link, LinkStands::Linked(_)),
            format!("part {part}: the link fell: {now:?}"),
        )?;
        check(
            now.address == before.address,
            format!("part {part}: the address changed: {now:?}"),
        )?;
        check(
            missing.len() <= MISSING,
            format!(
                "part {part}: {} of {ECHOES} echoes are missing",
                missing.len()
            ),
        )?;
    }
    let linked_for = stands(cx)?.now_us.saturating_sub(before.linked_us);
    check(
        linked_for > u64::from(u32::MAX),
        format!("{linked_for} us are less than a word"),
    )?;
    let took = traffic::stream(address, STREAM)?;
    cx.measure(
        "stream",
        json!({ "octets": STREAM, "ms": took.as_millis() }),
    );
    traffic::answers(cx, "at-the-end", address)?;
    // The radio is down once every buffer is home.
    ends(cx)?;
    names(cx, &network, Security::Wpa3, network.passphrase())?;
    let second = joins(cx, LINK)?;
    check(second == first, format!("{second:?} behind {first:?}"))?;
    let behind = leases(cx, LINK)?;
    traffic::answers(cx, "behind-the-radios-end", behind)?;
    leaves(cx)
}
