//! The stand's phone, a person's: it joins as people's phones do, and sleeps.

use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use oer_hil_host_air::{Sleep, Station, behind_the_beat, block_acks, joining, judge};
use oer_hil_host_echo::link::{Beside, LASTS, OCTETS, moved};
use oer_hil_host_harness::{Case, Cause, Cx, Failure, Group, Main, check};
use oer_hil_services_access_point::{Akm, Protection, Security};
use oer_hil_services_link::{MoveDatagrams, Way};
use oer_lab_records::phone::{PhoneSecurity, PhoneWifi};
use oer_lab_records::station::{ACCESS_POINT_OVER_THE_ROUTER, StationPower, StationSecurity};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use serde_json::{Value, json};

use crate::network::{
    ACCESS_POINT, KEPT, KEPT_OF_A_STREAM, NEEDS_OF_ALL, Network, heard, pings_of_the_phone,
    the_laptop_s, the_phone_is, the_router_listens,
};
use crate::others::{KEPT_A_WHILE, Streams, came, messages_of_a_tid, rate_of, unread};
use crate::restart;
use crate::waits::{Air, identifier};
use crate::{
    DUT, awaits, awaits_within, clients, ends, halts, none_lost, refused, runs, stands, the_one,
};

const CASES: [Case; 6] = [
    Case {
        name: "joins",
        within: Duration::from_secs(1_200),
        run: joins,
    },
    Case {
        name: "sleeps",
        within: Duration::from_secs(900),
        run: sleeps,
    },
    Case {
        name: "a-stream-to-a-sleeper",
        within: Duration::from_secs(900),
        run: a_stream,
    },
    Case {
        name: "a-halt-while-it-sleeps",
        within: Duration::from_secs(900),
        run: a_halt,
    },
    Case {
        name: "another-start",
        within: Duration::from_secs(900),
        run: restart::under_the_phone,
    },
    Case {
        name: "beside-two-others",
        within: Duration::from_secs(900),
        run: beside_two_others,
    },
];

/// The program of the scenario `name`, which puts `image` through the phone's cases.
pub fn main(name: &'static str, image: &'static str) -> Main {
    runs(
        name,
        image,
        &[Group::built(&[("dut", &[])], &CASES).leasing(&NEEDS_OF_ALL)],
    )
}

/// How long the phone is left alone until it sleeps.
pub const LEFT_ALONE: Duration = Duration::from_secs(20);
/// How long it may take to come back by itself.
const COMES_BACK: Duration = Duration::from_secs(60);
/// How long a client that forgets the network may stay on it.
const GOES: Duration = Duration::from_secs(30);

/// By WPA2, by WPA3, by a network of both in one RSN element, and by one whose SAE overrides it: by which way the phone joined,
/// and what its handshake's frames were.
fn joins(cx: &mut Cx<'_>) -> Result<(), Failure> {
    for security in [
        Security::Wpa2,
        Security::Wpa3,
        Security::Wpa2AndWpa3,
        Security::Wpa3Overriding,
    ] {
        let name = format!("{security:?}");
        let (network, _) = Network::named(cx, security)?;
        network.serves(cx)?;
        let listens = the_router_listens(cx, &format!("{name}.pcap"), KEPT)?;
        let joined = network.joined_by_the_phone(cx, &format!("{name}-joins"))?;
        let client = the_one(&awaits(cx, |now| now.iter().count() == 1)?)?;
        let answered = pings_of_the_phone(cx, &format!("{name}-pings"))?;
        let lost = refused(cx)?;
        network.forgotten_by_the_phone(cx, &format!("{name}-forgets"))?;
        awaits_within(cx, GOES, |now| now.iter().count() == 0)?;
        let file = heard(listens)?;
        let (own, phone) = (Eui48::new(stands(cx)?.own), Eui48::new(client.address));
        let joining = joining(&file, phone).map_err(unread)?;
        cx.measure(
            &name,
            json!({
                "protection": format!("{:?}", client.protection),
                "the_phone_says": joined.link.security,
                "took_ms": joined.took_ms,
                "pings": answered,
                "joining": joining,
                "answered_by_the_phone": block_acks(&file, phone).map_err(unread)?,
                "answered_by_the_access_point": block_acks(&file, own).map_err(unread)?,
            }),
        );
        let Protection::Rsn { akm, .. } = client.protection else {
            return Err(Failure::Fail("the phone's link is open".to_owned()));
        };
        let by_sae = akm == Akm::Sae;
        check(
            by_sae == (joined.link.security == PhoneSecurity::Wpa3)
                && match security {
                    Security::Wpa2 => !by_sae,
                    Security::Wpa3 => by_sae,
                    Security::Wpa2AndWpa3 | Security::Wpa3Overriding => true,
                },
            format!("{akm:?} here, and {:?} there", joined.link.security),
        )?;
        check(
            answered.len() >= 9,
            format!("{} of 10 pings came back", answered.len()),
        )?;
        messages_of_a_tid(&joining)?;
        none_lost(&lost)?;
        halts(cx)?;
    }
    ends(cx)
}

/// How often the device sends to the phone, for how long, and a datagram's octets.
const EACH: Duration = Duration::from_millis(500);
const PULSES_LAST: Duration = Duration::from_secs(120);
const PULSE: u16 = 500;
/// The MPDU of such a datagram: its text, UDP's and IPv4's headers, LLC and SNAP, the MAC header with QoS Control, CCMP's two
/// parts, the FCS.
const PULSE_MPDU: u32 = PULSE as u32 + 28 + 8 + 26 + 16 + 4;

/// The phone on a network.
pub struct Phone {
    address: Ipv4Addr,
    /// Its own address on the air.
    pub radio: Eui48,
    /// What the router heard as it joined.
    joins: Vec<u8>,
}

/// A network of WPA2, and the phone on it.
pub fn on_the_network(cx: &mut Cx<'_>) -> Result<(Network, Phone), Failure> {
    let (network, _) = Network::named(cx, Security::Wpa2)?;
    network.serves(cx)?;
    // Where it does not join, the run keeps what it asked and what it was answered.
    let listens = the_router_listens(cx, "joins.pcap", KEPT)?;
    let joined = network.joined_by_the_phone(cx, "joins")?;
    let joins = heard(listens)?;
    let address = joined
        .link
        .address
        .ok_or_else(|| Failure::NotJudged(Cause::Stand, "the phone has no address".to_owned()))?;
    let client = the_one(&awaits(cx, |now| now.iter().count() == 1)?)?;
    let radio = Eui48::new(client.address);
    Ok((
        network,
        Phone {
            address,
            radio,
            joins,
        },
    ))
}

/// A datagram each half second for two minutes to a phone that nobody touches: each is acknowledged on the air, and how long
/// each waited is told. Then the phone's own pings.
fn sleeps(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, phone) = on_the_network(cx)?;
    let before = clients(cx)?;
    std::thread::sleep(LEFT_ALONE);
    // Whole beacons: what waits is said in them.
    let association = identifier(&phone.joins, phone.radio)?;
    let listens = the_router_listens(cx, "pulses.pcap", KEPT)?;
    let sent = sends(
        cx,
        MoveDatagrams {
            kbit_per_s: rate_of(PULSE, EACH),
            octets: PULSE,
            ..to_the_phone(phone.address, PULSES_LAST)
        },
        &mut (),
    )?;
    let file = heard(listens)?;
    let (slept, told) = on_the_air(cx, &file, phone.radio)?;
    let pulses = slept
        .came
        .iter()
        .filter(|(_, octets)| *octets == PULSE_MPDU)
        .map(|(at, _)| *at)
        .collect::<Vec<_>>();
    let mut waited = behind_the_beat(&pulses, EACH)
        .into_iter()
        .map(|late| u64::try_from(late.as_micros()).unwrap_or(u64::MAX))
        .collect::<Vec<_>>();
    waited.sort_unstable();
    let now = clients(cx)?;
    let air = Air::of(cx, &file, (phone.radio, association))?;
    let pinged = pings_of_the_phone(cx, "pings-behind")?;
    cx.measure(
        "pulses",
        json!({
            "sent": sent.datagrams,
            "heard": pulses.len(),
            "waited_us": {
                "median": waited.get(waited.len() / 2),
                "most": waited.last(),
                "over_105_ms": waited.iter().filter(|late| **late > 105_000).count(),
                "over_210_ms": waited.iter().filter(|late| **late > 210_000).count(),
            },
            "on_the_air": told,
            "waits": air.waits,
            "pings_behind": pinged,
        }),
    );
    stays(&before, &now)?;
    check(
        pinged.len() >= 9,
        format!("{} of 10 pings came back", pinged.len()),
    )?;
    none_lost(&refused(cx)?)?;
    leaves(cx, &network)?;
    air.slept("the phone")?;
    // A frame that came soon waited for nobody's sleep.
    air.to_it_as_said(waited.iter().filter(|late| **late > KEPT_A_WHILE).count())
}

/// Three times a full stream for ten seconds to a phone that was left alone before, its own pings beside the last one.
fn a_stream(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, phone) = on_the_network(cx)?;
    let before = clients(cx)?;
    let mut slept_before = true;
    for time in 0..3 {
        std::thread::sleep(LEFT_ALONE);
        let listens = the_router_listens(cx, &format!("stream-{time}.pcap"), KEPT_OF_A_STREAM)?;
        std::thread::sleep(Duration::from_secs(5));
        let all = to_the_phone(phone.address, LASTS);
        let sent = if time < 2 {
            sends(cx, all, &mut ())?
        } else {
            sends(cx, all, &mut PhonePings)?
        };
        std::thread::sleep(Duration::from_secs(5));
        let file = heard(listens)?;
        let (slept, told) = on_the_air(cx, &file, phone.radio)?;
        cx.measure(
            format!("stream-{time}"),
            json!({
                "sent": sent.datagrams,
                "mbit_per_s": f64::from(sent.octets) * 8.0 / f64::from(sent.us),
                "refused": format!("{:?}", sent.refused),
                "on_the_air": told,
            }),
        );
        slept_before &= slept.naps > 0;
        stays(&before, &clients(cx)?)?;
    }
    let pinged = pings_of_the_phone(cx, "pings-behind")?;
    check(
        pinged.len() >= 9,
        format!("{} of 10 pings came back", pinged.len()),
    )?;
    leaves(cx, &network)?;
    check_slept(slept_before)
}

/// The network ends while the phone sleeps, and comes again, three times: the phone comes back by itself. Sooner or later it
/// prefers another that it knows, a person's own: that is told, and is the case's end.
fn a_halt(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, _) = on_the_network(cx)?;
    let mut back = Vec::new();
    let mut went = PhoneWifi::Nowhere;
    for time in 0..3 {
        std::thread::sleep(LEFT_ALONE);
        // What the phone asks behind the halt, and what it is answered, is the run's to keep.
        let listens = the_router_listens(cx, &format!("halt-{time}.pcap"), KEPT)?;
        halts(cx)?;
        network.serves(cx)?;
        let begun = Instant::now();
        let is_back = loop {
            if clients(cx)?.iter().count() == 1 {
                break true;
            }
            if begun.elapsed() > COMES_BACK {
                break false;
            }
            std::thread::sleep(Duration::from_secs(1));
        };
        drop(heard(listens)?);
        if !is_back {
            went = the_phone_is(cx, "went")?;
            break;
        }
        back.push(begun.elapsed().as_millis());
        // The access point has it before its DHCP is done.
        has_an_address(cx, time)?;
        let pinged = pings_of_the_phone(cx, &format!("pings-{time}"))?;
        check(
            pinged.len() >= 8,
            format!("{} of 10 pings came back", pinged.len()),
        )?;
    }
    let elsewhere = went == PhoneWifi::Another;
    cx.measure(
        "came-back",
        json!({ "behind_ms": back, "went_to_another_network": elsewhere }),
    );
    check(
        !back.is_empty() && (back.len() == 3 || elsewhere),
        format!(
            "the phone came back {} times, and then is there: {went:?}",
            back.len()
        ),
    )?;
    leaves(cx, &network)
}

/// The phone says that it has an address there.
pub fn has_an_address(cx: &mut Cx<'_>, time: u32) -> Result<(), Failure> {
    for look in 0..20 {
        let wifi = the_phone_is(cx, &format!("state-{time}-{look}"))?;
        if matches!(wifi, PhoneWifi::Ours(link) if link.address.is_some()) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    Err(Failure::Fail(
        "the phone joined again and had no address".to_owned(),
    ))
}

/// The router, the laptop, which sleeps too, and the phone at once: a full stream to the phone beside the streams of the two
/// others, each in its turn.
fn beside_two_others(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, phone) = on_the_network(cx)?;
    let router = network.joined_by_the_router_there(cx, "router")?;
    let laptop =
        network.joined_by_the_laptop(cx, "laptop", (StationSecurity::Wpa2, StationPower::Saves))?;
    let before = awaits(cx, |now| now.iter().count() == 3)?;
    let own = the_laptop_s()?;
    std::thread::sleep(LEFT_ALONE);
    for (name, mut streams) in [
        (
            "beside-the-router",
            Streams::new(Ipv4Addr::UNSPECIFIED, ACCESS_POINT_OVER_THE_ROUTER),
        ),
        ("beside-the-laptop", Streams::new(own, ACCESS_POINT)),
    ] {
        let sent = sends(cx, to_the_phone(phone.address, LASTS), &mut streams)?;
        cx.measure(
            name,
            json!({
                "mbit_per_s": f64::from(sent.octets) * 8.0 / f64::from(sent.us),
                "streams": streams.told(),
            }),
        );
        streams.went()?;
    }
    let pinged = pings_of_the_phone(cx, "pings-of-the-phone")?;
    let lost = refused(cx)?;
    let now = clients(cx)?;
    laptop.leaves()?;
    router.leaves()?;
    cx.measure("pings", json!(pinged));
    check(
        pinged.len() >= 9,
        format!("{} of 10 pings came back", pinged.len()),
    )?;
    stays(&before, &now)?;
    none_lost(&lost)?;
    leaves(cx, &network)
}

/// The phone's pings beside a stream, as long as they take.
struct PhonePings;

impl Beside for PhonePings {
    fn while_it_goes<T: Send>(
        &mut self,
        cx: &mut Cx<'_>,
        work: impl FnOnce() -> T + Send,
    ) -> Result<T, Failure> {
        let pinged = pings_of_the_phone(cx, "pings-beside")?;
        cx.measure("pings-beside", json!(pinged));
        Ok(work())
    }
}

/// The device's datagrams to a port of the phone's that nobody has, as fast as they go for `lasts`.
fn to_the_phone(address: Ipv4Addr, lasts: Duration) -> MoveDatagrams {
    /// Discard (RFC 863).
    const PORT: u16 = 9;
    MoveDatagrams {
        way: Way::ToTheHost {
            address: address.octets(),
            port: PORT,
        },
        octets: OCTETS,
        ms: u32::try_from(lasts.as_millis()).unwrap_or(u32::MAX),
        kbit_per_s: None,
    }
}

/// The device sends so while `beside` goes.
fn sends(
    cx: &mut Cx<'_>,
    asked: MoveDatagrams,
    beside: &mut impl Beside,
) -> Result<oer_hil_services_link::Moved, Failure> {
    let lasts = Duration::from_millis(asked.ms.into());
    let posted = cx.device(DUT)?.post(asked)?;
    beside.while_it_goes(cx, || std::thread::sleep(lasts))?;
    moved(cx.device(DUT)?.wait(posted, LASTS.saturating_add(LASTS))?)
}

/// What the router heard of the phone: its sleep, and the access point's frames to it.
fn on_the_air(cx: &mut Cx<'_>, file: &[u8], phone: Eui48) -> Result<(Sleep, Value), Failure> {
    let own = stands(cx)?.own;
    let slept = Sleep::of(file, phone).map_err(unread)?;
    let address = IndividualAddress::new(Eui48::new(own))
        .ok_or_else(|| Failure::Defect("the access point's address is a group's".to_owned()))?;
    let stations = [Station {
        name: "own".to_owned(),
        address,
    }];
    let table = judge(file, &stations).map_err(unread)?;
    let row = table.station("own").cloned().unwrap_or_default();
    let told = json!({
        "sleep": slept,
        "frames": row.frames,
        "acknowledged": row.acknowledged,
        "retries": row.retries,
        "unheard": row.unheard,
        "aggregates": row.aggregates,
        "longest": row.longest,
        "rates": row.rates,
        "damaged": table.damaged,
    });
    Ok((slept, told))
}

/// Nobody fell off and came again.
fn stays(
    before: &oer_hil_services_access_point::Clients,
    now: &oer_hil_services_access_point::Clients,
) -> Result<(), Failure> {
    check(
        came(before, now) == 0 && now.iter().count() == before.iter().count(),
        "a client fell off",
    )
}

pub fn it_slept(slept: &Sleep) -> Result<(), Failure> {
    check_slept(slept.naps > 0)
}

fn check_slept(slept: bool) -> Result<(), Failure> {
    if slept {
        return Ok(());
    }
    Err(Failure::NotJudged(
        Cause::Stand,
        "the phone was not heard to go to sleep".to_owned(),
    ))
}

/// The phone forgets the network, and all is taken down.
pub fn leaves(cx: &mut Cx<'_>, network: &Network) -> Result<(), Failure> {
    network.forgotten_by_the_phone(cx, "forgets")?;
    awaits_within(cx, GOES, |now| now.iter().count() == 0)?;
    halts(cx)?;
    ends(cx)
}

/// MEASURE (tasks/766, 13).
pub const GAIN: [Case; 1] = [Case {
    name: "phone-gain",
    within: Duration::from_secs(1_800),
    run: gain,
}];

fn gain(cx: &mut Cx<'_>) -> Result<(), Failure> {
    for (turn, mode) in ["H", "E", "H", "E", "H"].into_iter().enumerate() {
        let name = format!("oer-hil-{}-{turn}{mode}", std::process::id());
        let (network, _) = Network::called(cx, name, Security::Wpa3)?;
        network.serves(cx)?;
        let listens = the_router_listens(cx, &format!("join-{turn}-{mode}.pcap"), KEPT)?;
        let joined = network.joined_by_the_phone(cx, &format!("joins-{turn}"))?;
        drop(heard(listens)?);
        awaits(cx, |now| now.iter().count() == 1)?;
        let address = joined
            .link
            .address
            .ok_or_else(|| Failure::NotJudged(Cause::Stand, "no address".to_owned()))?;
        // Its screen on, so that it does not sleep.
        on_the_phone("input keyevent KEYCODE_WAKEUP")?;
        let listens = the_router_listens(cx, &format!("air-{turn}-{mode}.pcap"), KEPT_OF_A_STREAM)?;
        let sent = sends(cx, to_the_phone(address, LASTS), &mut ())?;
        cx.measure(
            format!("{turn}-{mode}-to-the-phone"),
            json!({
                "datagrams": sent.datagrams,
                "mbit_per_s": f64::from(sent.octets) * 8.0 / f64::from(sent.us),
            }),
        );
        let given = oer_hil_host_echo::link::streams(
            cx,
            ACCESS_POINT,
            oer_hil_services_link::StreamWay::FromTheHost,
            |there| {
                let begun = Instant::now();
                on_the_phone(&format!(
                    "curl -s -m 11 -H Expect: -T - http://{there}:7/ < /dev/zero"
                ))?;
                Ok((0, begun.elapsed()))
            },
        )?;
        cx.measure(format!("{turn}-{mode}-of-the-phone-by-tcp"), given.told);
        drop(heard(listens)?);
        network.forgotten_by_the_phone(cx, &format!("forgets-{turn}"))?;
        awaits_within(cx, GOES, |now| now.iter().count() == 0)?;
        halts(cx)?;
        ends(cx)?;
    }
    Ok(())
}

fn on_the_phone(what: &str) -> Result<(), Failure> {
    let serial = std::env::var("OER_MEASURE_PHONE")
        .map_err(|_| Failure::Defect("the phone's serial".to_owned()))?;
    let _ended = std::process::Command::new("adb")
        .args(["-s", &serial, "shell", "-T", what])
        .stdin(std::process::Stdio::null())
        .status()
        .map_err(|error| Failure::NotJudged(Cause::Stand, format!("adb: {error}")))?;
    Ok(())
}
