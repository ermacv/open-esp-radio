//! A program of the station's asks for names, and the stand's router is the server of its lease.

use std::net::Ipv4Addr;
use std::time::Duration;

use oer_hil_host_echo::found;
use oer_hil_host_harness::{Case, Cx, Failure, check};
use oer_hil_services_names::{
    End, Left, LookUp, LookedUp, OwnStands, ReadOwnNames, TakeLeave, Why,
};
use oer_hil_services_station::Security;
use oer_lab_records::laptop::SERVED_ADDRESS;
use oer_lab_records::router::{RouterSecurity, STATION_NAME, STATION_NAME_HOLDS_SECONDS};
use serde_json::json;

use crate::network::{Names, Network};
use crate::station::{ANSWER, DUT, joins, leases, leases_in, names};
use crate::{LINK, leaves};

pub const CASES: [Case; 2] = [
    Case {
        name: "names",
        within: Duration::from_secs(300),
        run: looked_up,
    },
    Case {
        name: "found-by-its-name",
        within: Duration::from_secs(240),
        run: found,
    },
];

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

/// This host is the access point by the laptop's radio: it asks for the station by its name, and so does its own resolver,
/// which is another's work. Then the station takes its leave, and nobody has the name.
fn found(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, serves) = Network::of_the_laptop(cx)?;
    names(cx, &network, Security::Wpa3, network.passphrase())?;
    joins(cx, LINK)?;
    let address = leases_in(cx, LINK, SERVED_ADDRESS)?;
    let found = while_it_is_there(cx, address);
    leaves(cx)?;
    serves.end(ANSWER)?;
    found
}

fn while_it_is_there(cx: &mut Cx<'_>, address: Ipv4Addr) -> Result<(), Failure> {
    found::by_its_name(cx, SERVED_ADDRESS, address)?;
    let own = cx.device(DUT)?.call(ReadOwnNames, ANSWER)?;
    cx.measure("its-own-word", json!(format!("{own:?}")));
    check(
        own.address == Some(address.octets())
            && own.host.octets[..] == *found::HOST.as_bytes()
            && own.host.stands == OwnStands::Ours
            && own.service.stands == OwnStands::Ours,
        format!("it is found by {own:?}"),
    )?;
    let Left { us } = cx.device(DUT)?.call(TakeLeave, ANSWER)?;
    cx.measure("took-its-leave-us", json!(us));
    let after = found::asked(SERVED_ADDRESS, found::HOST, address)?;
    check(
        after.is_none(),
        "it left, and answers for its name".to_owned(),
    )?;
    found::is_gone(cx, SERVED_ADDRESS)
}
