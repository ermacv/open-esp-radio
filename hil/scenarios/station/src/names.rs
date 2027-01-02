//! A program of the station's asks for names, and the stand's router is the server of its lease.

use std::time::Duration;

use oer_hil_host_harness::{Case, Cx, Failure, check};
use oer_hil_services_names::{End, LookUp, LookedUp, Why};
use oer_hil_services_station::Security;
use oer_lab_records::router::{RouterSecurity, STATION_NAME, STATION_NAME_HOLDS_SECONDS};
use serde_json::json;

use crate::network::{Names, Network};
use crate::station::{DUT, joins, leases, names};
use crate::{LINK, leaves};

pub const CASES: [Case; 1] = [Case {
    name: "names",
    within: Duration::from_secs(300),
    run: looked_up,
}];

/// Longer than the device waits for a name.
const LOOKS: Duration = Duration::from_secs(70);
/// How often the router's name is asked for: each time it is a question anew.
const TIMES: usize = 20;
/// How long one server that says nothing has: two seconds, four and eight (`protocols/network/core`, `dns.rs`).
const SILENT: std::ops::Range<Duration> = Duration::from_secs(14)..Duration::from_millis(14_500);

fn looks_up(cx: &mut Cx<'_>, name: &str) -> Result<LookedUp, Failure> {
    let name = heapless::String::try_from(name)
        .map_err(|_| Failure::Defect("the name is too long".to_owned()))?;
    cx.device(DUT)?.call(LookUp { name }, LOOKS)
}

/// The router answers for a name of its own, says of another that there is none, and refuses a third. Then it answers no
/// question any more, and the program hears that nobody does.
fn looked_up(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let network = Network::served(cx, RouterSecurity::Wpa3)?;
    network.answers_for_names(cx, Names::Served)?;
    let answered = while_it_answers(cx, &network);
    // Whatever came of it, the router has nothing left of this.
    network.answers_for_names(cx, Names::TakenAway)?;
    answered?;
    let LookedUp { end, us } = looks_up(cx, STATION_NAME)?;
    cx.measure(
        "nobody-answers",
        json!({ "end": format!("{end:?}"), "us": us }),
    );
    leaves(cx)?;
    check(
        end == End::None(Why::Silent) && SILENT.contains(&Duration::from_micros(us.into())),
        format!("nobody answered, and it ended {end:?} after {us} us"),
    )
}

fn while_it_answers(cx: &mut Cx<'_>, network: &Network) -> Result<(), Failure> {
    names(cx, network, Security::Wpa3, network.passphrase())?;
    joins(cx, LINK)?;
    leases(cx, LINK)?;
    let mut took = Vec::new();
    for _ in 0..TIMES {
        let LookedUp { end, us } = looks_up(cx, STATION_NAME)?;
        let found = matches!(
            &end,
            End::Found { addresses, holds_seconds }
                if addresses[..] == [oer_lab_records::router::STATION_GATEWAY.octets()]
                    && *holds_seconds == STATION_NAME_HOLDS_SECONDS
        );
        check(found, format!("{STATION_NAME}: {end:?}"))?;
        took.push(us);
    }
    took.sort_unstable();
    cx.measure("a-name-took-us", json!(took));
    for (name, ends) in [
        ("oer-nobody.test", End::None(Why::NoSuchName)),
        ("www.example.com", End::None(Why::Failed)),
        ("printer.local", End::None(Why::Local)),
        ("10.231.0.1", End::Unfit),
    ] {
        let LookedUp { end, us } = looks_up(cx, name)?;
        cx.measure(
            name.to_owned(),
            json!({ "end": format!("{end:?}"), "us": us }),
        );
        check(end == ends, format!("{name}: {end:?}, and not {ends:?}"))?;
    }
    Ok(())
}
