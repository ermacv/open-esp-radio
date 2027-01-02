//! A program of the station's asks for names, and the stand's router is the server of its lease.

use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use oer_hil_host_echo::found;
use oer_hil_host_harness::{Case, Cx, Failure, Group, Main, Role, Scenario, check};
use oer_hil_services_names::{
    End, FindHost, FindOther, FoundHost, FoundOther, Label, Left, ListOthers, LookUp, LookedUp,
    Other, Others, OwnNames, OwnStands, ReadOwnNames, TakeLeave, Why,
};
use oer_hil_services_names::{TEXT, TEXTS};
use oer_hil_services_station::{Connect, Connected, Security};
use oer_lab_records::laptop::SERVED_ADDRESS;
use oer_lab_records::router::{RouterSecurity, STATION_NAME, STATION_NAME_HOLDS_SECONDS};
use serde_json::json;

use crate::network::{NEEDS, Names, Network};
use crate::station::{ANSWER, DUT, joins, joins_at, leases, leases_in, leases_of, names, names_to};
use crate::{KEYS, LINK, leaves, leaves_at};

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
    let found = finds_this_computer(cx, address).and_then(|()| while_it_is_there(cx, address));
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

fn label(text: &str) -> Result<Label, Failure> {
    Label::from_slice(text.as_bytes()).map_err(|_| Failure::Defect(format!("{text} is no name")))
}

/// A question of four seconds, and one more for a service's host, have their end within this.
const FINDS: Duration = Duration::from_secs(20);

/// The board of `role` finds the echo `name`, and it alone, on `host` at `address`.
fn finds(cx: &mut Cx<'_>, role: &str, name: &str, wanted: &Other) -> Result<(), Failure> {
    let found: FoundHost = cx.device(role)?.call(
        FindHost {
            host: wanted.host.clone(),
        },
        FINDS,
    )?;
    let others: Others = cx.device(role)?.call(ListOthers, FINDS)?;
    let at: FoundOther = cx
        .device(role)?
        .call(FindOther { name: label(name)? }, FINDS)?;
    cx.measure(
        format!("{role}-finds"),
        json!({
            "host": format!("{:?}", found.end), "host_us": found.us,
            "listed": others.count, "listed_us": others.us,
            "service": format!("{:?}", at.end), "service_us": at.us,
        }),
    );
    let address = wanted.address.unwrap_or_default();
    check(
        found.end.as_deref() == Ok(&[address]),
        format!("the host is at {:?}", found.end),
    )?;
    check(
        others.names[..] == [label(name)?] && !others.more,
        format!("the list is {others:?}"),
    )?;
    check(
        at.end.as_ref() == Ok(wanted),
        format!("the service is {:?}, and not {wanted:?}", at.end),
    )
}

fn texts(all: &[&str]) -> heapless::Vec<heapless::Vec<u8, TEXT>, TEXTS> {
    all.iter().map(|text| text.bytes().collect()).collect()
}

/// This computer's resolver tells a service, and the station finds it. A host that nobody has is silent, and its own name is
/// its own.
fn finds_this_computer(cx: &mut Cx<'_>, own: Ipv4Addr) -> Result<(), Failure> {
    let tells = found::a_desk(SERVED_ADDRESS)?;
    let desk = Other {
        host: label(found::DESK.host)?,
        address: Some(SERVED_ADDRESS.octets()),
        port: found::DESK.port,
        texts: texts(found::DESK.texts),
    };
    finds(cx, DUT, found::DESK.name, &desk)?;
    drop(tells);
    stands_by(cx, DUT)?;
    for (host, end) in [
        ("oer-nobody", Err(Why::Silent)),
        (found::HOST, Ok(own.octets())),
    ] {
        let found: FoundHost = cx
            .device(DUT)?
            .call(FindHost { host: label(host)? }, FINDS)?;
        let end = end.map(|address| [address].into_iter().collect());
        check(found.end == end, format!("{host}: {found:?}"))?;
    }
    Ok(())
}

/// The names that the board of `role` has, once they are its own.
fn stands_by(cx: &mut Cx<'_>, role: &str) -> Result<OwnNames, Failure> {
    let begun = Instant::now();
    loop {
        let own = cx.device(role)?.call(ReadOwnNames, ANSWER)?;
        if own.host.stands == OwnStands::Ours && own.service.stands == OwnStands::Ours {
            return Ok(own);
        }
        check(
            begun.elapsed() < Duration::from_secs(60),
            format!("its names are not its own: {own:?}"),
        )?;
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The second board.
const OTHER: &str = "other";
const IMAGE: &str = "hil-station";
const ROLES: &[Role] = &[Role::new(DUT, IMAGE, &KEYS), Role::new(OTHER, IMAGE, &KEYS)];

const TWO: [Case; 2] = [
    Case {
        name: "a-name-that-is-taken",
        within: Duration::from_secs(300),
        run: taken,
    },
    Case {
        name: "one-name-at-once",
        within: Duration::from_secs(300),
        run: at_once,
    },
];

/// Two boards of one image, which want one name.
pub fn two() -> Main {
    oer_hil_host_harness::main(
        &Scenario::with_roles("station-names-two", ROLES).using_air_exclusively(),
        &[Group::built(&[(DUT, &["names"]), (OTHER, &["names"])], &TWO).leasing(&NEEDS)],
    )
}

fn taken(cx: &mut Cx<'_>) -> Result<(), Failure> {
    of_two(cx, |cx, network| {
        let first = in_it(cx, DUT, network)?;
        stands_by(cx, DUT)?;
        // It was told twice by then, and is known to who listens.
        std::thread::sleep(Duration::from_secs(5));
        let second = in_it(cx, OTHER, network)?;
        let (one, two) = (stands_by(cx, DUT)?, stands_by(cx, OTHER)?);
        let names = [&one.host, &one.service, &two.host, &two.service]
            .map(|name| String::from_utf8_lossy(&name.octets).into_owned());
        check(
            names == ["oer-echo", "An echo", "oer-echo-2", "An echo (2)"],
            format!("their names are {names:?}"),
        )?;
        Ok([(one, first), (two, second)])
    })
}

fn at_once(cx: &mut Cx<'_>) -> Result<(), Failure> {
    of_two(cx, |cx, network| {
        for role in [DUT, OTHER] {
            names_to(cx, role, network, Security::Wpa3, network.passphrase())?;
        }
        let asked = cx.device(DUT)?.post(Connect)?;
        joins_at(cx, OTHER, LINK)?;
        let linked = cx.device(DUT)?.wait(asked, LINK)?;
        check(
            matches!(linked, Connected::Linked(_)),
            format!("the station did not join: {linked:?}"),
        )?;
        let first = leases_of(cx, DUT, LINK, SERVED_ADDRESS)?;
        let second = leases_of(cx, OTHER, LINK, SERVED_ADDRESS)?;
        // A name may be lost yet for some seconds, where the two asked at one time.
        stands_by(cx, DUT)?;
        stands_by(cx, OTHER)?;
        std::thread::sleep(Duration::from_secs(10));
        Ok([
            (stands_by(cx, DUT)?, first),
            (stands_by(cx, OTHER)?, second),
        ])
    })
}

fn joined(cx: &mut Cx<'_>, role: &str, network: &Network) -> Result<(), Failure> {
    names_to(cx, role, network, Security::Wpa3, network.passphrase())?;
    joins_at(cx, role, LINK).map(drop)
}

fn in_it(cx: &mut Cx<'_>, role: &str, network: &Network) -> Result<Ipv4Addr, Failure> {
    joined(cx, role, network)?;
    leases_of(cx, role, LINK, SERVED_ADDRESS)
}

type Stood = [(OwnNames, Ipv4Addr); 2];

/// Both in the laptop's network, as `join` has them come there; then each finds the other, and this computer both.
fn of_two(
    cx: &mut Cx<'_>,
    join: impl FnOnce(&mut Cx<'_>, &Network) -> Result<Stood, Failure>,
) -> Result<(), Failure> {
    // Each asks for the name that its image has, whatever the case before left it.
    for role in [DUT, OTHER] {
        cx.device(role)?.reset()?;
    }
    let (network, serves) = Network::of_the_laptop(cx)?;
    let found = join(cx, &network).and_then(|stood| they_find_each_other(cx, &stood));
    leaves_at(cx, DUT)?;
    leaves_at(cx, OTHER)?;
    serves.end(ANSWER)?;
    found
}

fn they_find_each_other(cx: &mut Cx<'_>, stood: &Stood) -> Result<(), Failure> {
    let [(one, _), (two, _)] = stood;
    cx.measure(
        "their-names",
        json!([format!("{one:?}"), format!("{two:?}")]),
    );
    check(
        one.host.octets != two.host.octets && one.service.octets != two.service.octets,
        "two have one name".to_owned(),
    )?;
    let [first, second] = stood;
    for (role, (names, address)) in [(OTHER, first), (DUT, second)] {
        let text = |octets: &Label| String::from_utf8_lossy(octets).into_owned();
        let service = text(&names.service.octets);
        let wanted = Other {
            host: names.host.octets.clone(),
            address: Some(address.octets()),
            port: 7,
            texts: texts(&["rfc=862"]),
        };
        finds(cx, role, &service, &wanted)?;
        found::by_this_computer(
            SERVED_ADDRESS,
            (&text(&names.host.octets), &service),
            *address,
        )?;
    }
    Ok(())
}
