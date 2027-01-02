//! Clients beside the router: the laptop, which is this host, alone and with the router, with a wrong password, and
//! asleep.

use std::net::{Ipv4Addr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use oer_hil_host_air::{
    Farewell, Joining, Receiver, Refusal, block_acks, farewells, farewells_again, joining,
    receivers,
};
use oer_hil_host_echo::link::{
    Beside, Goes, LASTS, from_the_device, from_the_device_at, moved, socket_from, socket_to,
};
use oer_hil_host_echo::traffic::{datagrams_from, stream_from};
use oer_hil_host_harness::{Case, Cause, Cx, Failure, check};
use oer_hil_services_access_point::{
    Akm, Client, Clients, Management, Protection, Remove, Removed, Security,
};
use oer_hil_services_link::{MoveDatagrams, Way};
use oer_lab_records::station::{ACCESS_POINT_OVER_THE_ROUTER, StationPower, StationSecurity};
use oer_protocols_ieee802_wire::Eui48;
use serde_json::{Value, json};

use crate::network::{
    ACCESS_POINT, KEPT, Network, ROUTER_THERE, heard, pings, pings_of_the_laptop, the_laptop_s,
    the_router_listens,
};
use crate::{
    ANSWER, DUT, STREAM, awaits, clients, ends, halts, none_lost, refused, stands, the_one,
};
use crate::{group_key, restart, waits};

pub const CASES: [Case; 12] = [
    Case {
        name: "echoed",
        within: Duration::from_secs(240),
        run: echoed,
    },
    Case {
        name: "the-laptop",
        within: Duration::from_secs(600),
        run: the_laptop,
    },
    Case {
        name: "two-ways",
        within: Duration::from_secs(600),
        run: two_ways,
    },
    Case {
        name: "the-key-of-the-group-s-management",
        within: Duration::from_secs(300),
        run: the_group_s_management_key,
    },
    Case {
        name: "a-wrong-password",
        within: Duration::from_secs(420),
        run: a_wrong_password,
    },
    Case {
        name: "two-clients",
        within: Duration::from_secs(420),
        run: two_clients,
    },
    Case {
        name: "another-start",
        within: Duration::from_secs(420),
        run: restart::under_the_laptop,
    },
    Case {
        name: "a-sleeper",
        within: Duration::from_secs(600),
        run: a_sleeper,
    },
    Case {
        name: "what-waits",
        within: Duration::from_secs(300),
        run: waits::for_the_laptop,
    },
    Case {
        name: "a-farewell",
        within: Duration::from_secs(300),
        run: a_farewell,
    },
    Case {
        name: "a-farewell-to-a-sleeper",
        within: Duration::from_secs(300),
        run: a_farewell_to_a_sleeper,
    },
    Case {
        name: "the-group-s-key-behind-a-leave",
        within: Duration::from_secs(300),
        run: group_key::behind_a_leave,
    },
];

/// Of an image whose echo hears groups of hosts.
pub const GROUPS: [Case; 1] = [Case {
    name: "groups",
    within: Duration::from_secs(240),
    run: groups,
}];

/// The laptop is a client, and this host sends to groups by its radio; what the device sends to one comes there.
fn groups(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, _) = Network::named(cx, Security::Wpa2AndWpa3)?;
    network.serves(cx)?;
    let laptop =
        network.joined_by_the_laptop(cx, "laptop", (StationSecurity::Wpa3, StationPower::Awake))?;
    awaits(cx, |now| now.iter().count() == 1)?;
    let heard = oer_hil_host_echo::groups::both_ways(cx, the_laptop_s()?, ACCESS_POINT);
    laptop.leaves()?;
    halts(cx)?;
    ends(cx)?;
    heard
}

/// Of an image that is found by its name.
pub const FOUND: [Case; 1] = [Case {
    name: "found-by-its-name",
    within: Duration::from_secs(240),
    run: found,
}];

/// The laptop is a client, and this host asks by its radio for the device by its name, as does its own resolver.
fn found(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, _) = Network::named(cx, Security::Wpa2AndWpa3)?;
    network.serves(cx)?;
    let laptop =
        network.joined_by_the_laptop(cx, "laptop", (StationSecurity::Wpa3, StationPower::Awake))?;
    awaits(cx, |now| now.iter().count() == 1)?;
    let found = oer_hil_host_echo::found::by_its_name(cx, the_laptop_s()?, ACCESS_POINT);
    laptop.leaves()?;
    halts(cx)?;
    ends(cx)?;
    found
}

/// What the network echoes to the laptop, by the measures that the image of both roles has too. Told.
fn echoed(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, _) = Network::named(cx, Security::Wpa2AndWpa3)?;
    network.serves(cx)?;
    let laptop =
        network.joined_by_the_laptop(cx, "laptop", (StationSecurity::Wpa3, StationPower::Awake))?;
    awaits(cx, |now| now.iter().count() == 1)?;
    let told = oer_hil_host_echo::link::echoes(the_laptop_s()?, ACCESS_POINT)?;
    cx.measure("echoed", told);
    laptop.leaves()?;
    halts(cx)?;
    ends(cx)
}

/// The laptop joins by WPA2 and by WPA3, and the router listens: what its handshake's frames were, and by which TIDs each side
/// has an agreement.
fn the_laptop(cx: &mut Cx<'_>) -> Result<(), Failure> {
    for (by, security) in [
        (StationSecurity::Wpa2, Security::Wpa2),
        (StationSecurity::Wpa3, Security::Wpa3),
    ] {
        let (network, _) = Network::named(cx, security)?;
        network.serves(cx)?;
        let listens = the_router_listens(cx, &format!("{by:?}.pcap"), KEPT)?;
        let client = joins_and_leaves(cx, &network, by)?;
        let file = heard(listens)?;
        let (own, laptop) = (Eui48::new(stands(cx)?.own), Eui48::new(client.address));
        let joined = joining(&file, laptop).map_err(unread)?;
        cx.measure(
            format!("{by:?}-on-the-air"),
            json!({
                "joining": joined,
                "answered_by_the_laptop": block_acks(&file, laptop).map_err(unread)?,
                "answered_by_the_access_point": block_acks(&file, own).map_err(unread)?,
            }),
        );
        messages_of_a_tid(&joined)?;
        halts(cx)?;
    }
    ends(cx)
}

/// The capture is none.
pub fn unread(refusal: Refusal) -> Failure {
    Failure::NotJudged(Cause::Evidence, format!("the capture: {refusal}"))
}

/// Each message of the access point to a client with QoS that was heard is QoS Data (IEEE Std 802.11-2024, 10.2.3.2).
pub fn messages_of_a_tid(joined: &Joining) -> Result<(), Failure> {
    let (of_all, of_a_tid) = (joined.eapol.to_station, joined.eapol_of_a_tid.to_station);
    if of_all == 0 {
        return Err(Failure::NotJudged(
            Cause::Evidence,
            "the router heard no message of the handshake".to_owned(),
        ));
    }
    check(
        of_all == of_a_tid,
        format!("{of_a_tid} of {of_all} messages to the client were QoS Data"),
    )
}

/// A network of both ways, in one RSN element and with the elements that override it: the laptop joins by each.
fn two_ways(cx: &mut Cx<'_>) -> Result<(), Failure> {
    for (security, ways) in [
        (
            Security::Wpa2AndWpa3,
            [StationSecurity::Wpa2, StationSecurity::Wpa3],
        ),
        (
            Security::Wpa3Overriding,
            [StationSecurity::Wpa2, StationSecurity::Wpa3Overriding],
        ),
    ] {
        let (network, _) = Network::named(cx, security)?;
        network.serves(cx)?;
        for by in ways {
            joins_and_leaves(cx, &network, by)?;
        }
        halts(cx)?;
    }
    ends(cx)
}

/// The laptop joins by `by`, is protected so, is answered, and leaves: what the access point said of it.
fn joins_and_leaves(
    cx: &mut Cx<'_>,
    network: &Network,
    by: StationSecurity,
) -> Result<Client, Failure> {
    let name = format!("{:?}-by-{by:?}", network.security);
    let joined = network.joined_by_the_laptop(cx, &name, (by, StationPower::Awake))?;
    let client = the_one(&awaits(cx, |now| now.iter().count() == 1)?)?;
    // Of a network that overrides its RSN element, that element has the pre-shared key and no management frame protection
    // (Wi-Fi Alliance, WPA3 Specification 4.0, 2.4).
    let management = match (network.security, by) {
        (Security::Wpa3Overriding, StationSecurity::Wpa2)
        | (_, StationSecurity::Wpa2Unprotected) => Management::Unprotected,
        _ => Management::Protected,
    };
    is_by(&client, by, management)?;
    let own = the_laptop_s()?;
    let answered = pings_of_the_laptop(cx, &format!("{name}-pings"))?;
    let came = datagrams_from(own, ACCESS_POINT)?;
    let took = stream_from(own, ACCESS_POINT, STREAM)?;
    let lost = refused(cx)?;
    let (said, left) = joined.leaves()?;
    awaits(cx, |now| now.iter().count() == 0)?;
    cx.measure(
        &name,
        json!({
            "protection": format!("{:?}", client.protection),
            "pings": answered,
            "datagrams": came,
            "stream": { "octets": STREAM, "ms": took.as_millis() },
            "said": said,
            "left": left,
        }),
    );
    check(
        answered.len() >= 9 && came >= 9,
        format!(
            "{} of 10 pings and {came} of 10 datagrams came back",
            answered.len()
        ),
    )?;
    check(left.joins == 1, format!("it joined {} times", left.joins))?;
    check(
        said.management_protected == (management == Management::Protected),
        "the laptop says otherwise of its management frames",
    )?;
    none_lost(&lost)?;
    Ok(client)
}

/// A network of WPA2 that offers the protection of management frames without asking for it: of two clients the one that is able
/// to has the key of the group's, and the other has none (IEEE Std 802.11-2024, 12.6.3, 12.7.6.4).
fn the_group_s_management_key(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, _) = Network::named(cx, Security::Wpa2)?;
    network.serves(cx)?;
    let mut told = Vec::new();
    for (by, management) in [
        (StationSecurity::Wpa2, Management::Protected),
        (StationSecurity::Wpa2Unprotected, Management::Unprotected),
    ] {
        let name = format!("{management:?}");
        let joined = network.joined_by_the_laptop_that_tells_its_keys(cx, &name, by)?;
        let client = the_one(&awaits(cx, |now| now.iter().count() == 1)?)?;
        is_by(&client, by, management)?;
        let (_, left) = joined.leaves()?;
        awaits(cx, |now| now.iter().count() == 0)?;
        cx.measure(&name, json!({ "igtk": left.igtk, "joins": left.joins }));
        told.push((management, left.igtk));
    }
    halts(cx)?;
    ends(cx)?;
    for (management, igtk) in told {
        // An IGTK has one of two Key IDs (IEEE Std 802.11-2024, 9.4.2.53).
        let fits = match management {
            Management::Protected => matches!(igtk, Some(4 | 5)),
            Management::Unprotected => igtk.is_none(),
        };
        check(
            fits,
            format!(
                "a client whose management frames are {management:?} was given the IGTK {igtk:?}"
            ),
        )?;
    }
    Ok(())
}

/// The access point says of `client` what `by` is, and that its management frames are so.
pub fn is_by(client: &Client, by: StationSecurity, expected: Management) -> Result<(), Failure> {
    let Protection::Rsn { akm, management } = client.protection else {
        return Err(Failure::Fail(format!(
            "the client is protected so: {:?}",
            client.protection
        )));
    };
    let fits = match by {
        StationSecurity::Wpa2 | StationSecurity::Wpa2Unprotected => {
            matches!(akm, Akm::Psk | Akm::PskSha256)
        }
        StationSecurity::Wpa3 | StationSecurity::Wpa3Overriding => akm == Akm::Sae,
    };
    check(
        fits && management == expected,
        format!("a client by {by:?} has keys of {akm:?}, its management frames {management:?}"),
    )
}

/// The application sends the laptop away while it sleeps, three times, its management frames in the open: it hears that by its
/// waking, so the frame goes once, right behind the frame that says that it listens. It comes back by itself.
fn a_farewell_to_a_sleeper(cx: &mut Cx<'_>) -> Result<(), Failure> {
    const TIMES: usize = 3;
    /// Until a laptop that may sleep does.
    const QUIET: Duration = Duration::from_secs(25);
    /// A farewell later than this behind a waking was not what that one was for.
    const AT_ONCE: Duration = Duration::from_millis(100);
    let (network, _) = Network::named(cx, Security::Wpa3Overriding)?;
    network.serves(cx)?;
    let by = (StationSecurity::Wpa2, StationPower::Saves);
    let joined = network.joined_by_the_laptop(cx, "asleep", by)?;
    let client = the_one(&awaits(cx, |now| now.iter().count() == 1)?)?;
    let own = stands(cx)?.own;
    let listens = the_router_listens(cx, "asleep.pcap", KEPT)?;
    for _ in 0..TIMES {
        let before = awaits(cx, |now| now.iter().count() == 1)?;
        std::thread::sleep(QUIET);
        let removes = Remove {
            client: client.address,
        };
        let removed = cx.device(DUT)?.call(removes, ANSWER)?;
        check(
            removed == Removed::Leaves,
            format!("the laptop was not sent away: {removed:?}"),
        )?;
        awaits(cx, |now| came(&before, now) == 1)?;
    }
    let file = heard(listens)?;
    let (_, left) = joined.leaves()?;
    let (own, laptop) = (Eui48::new(own), Eui48::new(client.address));
    let told = farewells(&file, own, laptop).map_err(unread)?;
    let again = farewells_again(&file, own, laptop).map_err(unread)?;
    let were = receivers(&file, own, laptop).map_err(unread)?;
    cx.measure(
        "asleep",
        json!({
            "told": told,
            "again": again,
            "receiver": were,
            "joins": left.joins,
        }),
    );
    halts(cx)?;
    ends(cx)?;
    // IEEE Std 802.11-2024, Table 9-79: the previous authentication is no longer valid.
    check(
        told == [Farewell::Deauthentication(2); TIMES],
        format!("the laptop was told {told:?}"),
    )?;
    // One that goes into a sleep goes again six times.
    check(
        again <= TIMES,
        format!("the farewells went again {again} times"),
    )?;
    let slept = were
        .iter()
        .any(|was| matches!(was, Receiver::Woke(behind) if *behind <= AT_ONCE));
    if slept {
        return Ok(());
    }
    Err(Failure::NotJudged(
        Cause::Stand,
        format!("the laptop slept at none of them: {were:?}"),
    ))
}

/// The network ends with the laptop on it, awake and then asleep, its management frames in the open: it is told that the
/// access point leaves, by each of the two frames in its own reason.
fn a_farewell(cx: &mut Cx<'_>) -> Result<(), Failure> {
    /// Until a laptop that may sleep does.
    const QUIET: Duration = Duration::from_secs(25);
    for (name, power) in [
        ("awake", StationPower::Awake),
        ("asleep", StationPower::Saves),
    ] {
        let (network, _) = Network::named(cx, Security::Wpa3Overriding)?;
        network.serves(cx)?;
        let joined = network.joined_by_the_laptop(cx, name, (StationSecurity::Wpa2, power))?;
        let client = the_one(&awaits(cx, |now| now.iter().count() == 1)?)?;
        let own = stands(cx)?.own;
        let listens = the_router_listens(cx, &format!("{name}.pcap"), KEPT)?;
        std::thread::sleep(QUIET);
        halts(cx)?;
        std::thread::sleep(Duration::from_secs(1));
        let file = heard(listens)?;
        let _left = joined.leaves()?;
        let (own, laptop) = (Eui48::new(own), Eui48::new(client.address));
        let told = farewells(&file, own, laptop).map_err(unread)?;
        let were = receivers(&file, own, laptop).map_err(unread)?;
        cx.measure(
            format!("told-{name}"),
            json!({ "told": told, "receiver": were }),
        );
        // IEEE Std 802.11-2024, Table 9-79: each of them has a reason for a station that leaves its BSS.
        check(
            told == [Farewell::Disassociation(8), Farewell::Deauthentication(3)],
            format!("the laptop, {name}, was told {told:?}"),
        )?;
        // The stop of a network waits for nobody, so they go into its sleep.
        let slept = were.first() == Some(&Receiver::Slept);
        if power == StationPower::Saves && !slept {
            return Err(Failure::NotJudged(
                Cause::Stand,
                format!("the laptop did not sleep as the network ended: {were:?}"),
            ));
        }
    }
    ends(cx)
}

/// Who has another password is no client, by either way, and who has the network's is one behind it.
fn a_wrong_password(cx: &mut Cx<'_>) -> Result<(), Failure> {
    for (by, security) in [
        (StationSecurity::Wpa2, Security::Wpa2),
        (StationSecurity::Wpa3, Security::Wpa3),
    ] {
        let (network, _) = Network::named(cx, security)?;
        network.serves(cx)?;
        let before = clients(cx)?;
        let tried = network.tried_with_another_password(cx, &format!("tries-{by:?}"), by)?;
        let behind = clients(cx)?;
        cx.measure(
            format!("{by:?}-refused"),
            json!({ "tried": tried, "came": came(&before, &behind) }),
        );
        check(
            tried.joins == 0 && came(&before, &behind) == 0 && behind.iter().count() == 0,
            format!("a wrong password joined: {tried:?}"),
        )?;
        check(
            !tried.refusals.is_empty(),
            "nothing says that it was refused",
        )?;
        joins_and_leaves(cx, &network, by)?;
        halts(cx)?;
    }
    ends(cx)
}

/// How many came between two readings.
pub fn came(before: &Clients, behind: &Clients) -> u32 {
    behind.joined.wrapping_sub(before.joined)
}

/// The router and the laptop at once: the device sends to one as fast as it can, and the other's streams go there and back
/// meanwhile; then the other way about.
fn two_clients(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, _) = Network::named(cx, Security::Wpa2AndWpa3)?;
    network.serves(cx)?;
    let router = network.joined_by_the_router_there(cx, "router")?;
    let laptop =
        network.joined_by_the_laptop(cx, "laptop", (StationSecurity::Wpa2, StationPower::Awake))?;
    let there = awaits(cx, |now| now.iter().count() == 2)?;
    let own = the_laptop_s()?;
    let both = (
        pings(cx, "pings-of-the-router")?,
        pings_of_the_laptop(cx, "pings-of-the-laptop")?,
    );
    let mut by_the_laptop = Streams::new(own, ACCESS_POINT);
    let socket = socket_to(ACCESS_POINT_OVER_THE_ROUTER)?;
    let (to_the_router, _) =
        from_the_device_at(cx, &socket, ROUTER_THERE, Goes::One, &mut by_the_laptop)?;
    let mut by_the_router = Streams::new(Ipv4Addr::UNSPECIFIED, ACCESS_POINT_OVER_THE_ROUTER);
    let socket = socket_from(own, ACCESS_POINT)?;
    let (to_the_laptop, _) = from_the_device(cx, &socket, Goes::One, &mut by_the_router)?;
    let lost = refused(cx)?;
    let now = clients(cx)?;
    let (_, of_the_laptop) = laptop.leaves()?;
    let (_, of_the_router) = router.leaves()?;
    awaits(cx, |now| now.iter().count() == 0)?;
    cx.measure(
        "at-once",
        json!({
            "pings_of_the_router": both.0,
            "pings_of_the_laptop": both.1,
            "to_the_router": to_the_router,
            "streams_of_the_laptop_meanwhile": by_the_laptop.told(),
            "to_the_laptop": to_the_laptop,
            "streams_of_the_router_meanwhile": by_the_router.told(),
            "refused": format!("{lost:?}"),
            "left": { "laptop": of_the_laptop, "router": of_the_router },
        }),
    );
    check(
        both.0.len() >= 9 && both.1.len() >= 9,
        format!(
            "{} and {} of 10 pings came back",
            both.0.len(),
            both.1.len()
        ),
    )?;
    check(
        came(&there, &now) == 0 && of_the_laptop.joins == 1 && of_the_router.joins == 1,
        "a client fell off and came again",
    )?;
    by_the_laptop.went()?;
    by_the_router.went()?;
    none_lost(&lost)?;
    halts(cx)?;
    ends(cx)
}

/// Streams of [`STREAM`] octets there and back from `own`, one behind the other, as long as something else goes.
pub struct Streams {
    own: Ipv4Addr,
    address: Ipv4Addr,
    took: Vec<u64>,
    fault: Option<Failure>,
}

impl Streams {
    pub const fn new(own: Ipv4Addr, address: Ipv4Addr) -> Self {
        Self {
            own,
            address,
            took: Vec::new(),
            fault: None,
        }
    }

    /// The thousands of bits a second that went each way in the first [`LASTS`]: what the other client had goes no longer,
    /// and behind it the streams have the air for themselves.
    fn kbit_per_s(&self) -> Option<u64> {
        let whole = u64::try_from(LASTS.as_millis()).unwrap_or(u64::MAX);
        let (count, ms) = self
            .took
            .iter()
            .scan((0_u64, 0_u64), |(count, ms), took| {
                (*count, *ms) = (count.saturating_add(1), ms.saturating_add(*took));
                (*ms <= whole).then_some((*count, *ms))
            })
            .last()?;
        let bits = u64::try_from(STREAM).unwrap_or(u64::MAX).saturating_mul(8);
        count.saturating_mul(bits).checked_div(ms)
    }

    pub fn told(&self) -> Value {
        let mut took = self.took.clone();
        took.sort_unstable();
        json!({
            "octets": STREAM,
            "count": took.len(),
            "kbit_per_s_each_way": self.kbit_per_s(),
            "median_ms": took.get(took.len() / 2),
            "longest_ms": took.last(),
        })
    }

    /// One went at the least, and none broke.
    pub fn went(self) -> Result<(), Failure> {
        match self.fault {
            Some(fault) => Err(fault),
            None => check(
                !self.took.is_empty(),
                "no stream went beside the other client",
            ),
        }
    }
}

impl Beside for Streams {
    fn while_it_goes<T: Send>(
        &mut self,
        _: &mut Cx<'_>,
        work: impl FnOnce() -> T + Send,
    ) -> Result<T, Failure> {
        let over = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let streams = scope.spawn(|| {
                while !over.load(Ordering::SeqCst) {
                    match stream_from(self.own, self.address, STREAM) {
                        Ok(took) => self
                            .took
                            .push(u64::try_from(took.as_millis()).unwrap_or(u64::MAX)),
                        Err(fault) => {
                            self.fault = Some(fault);
                            return;
                        }
                    }
                }
            });
            let done = work();
            over.store(true, Ordering::SeqCst);
            streams
                .join()
                .map_err(|_| Failure::Defect("the streams' thread panicked".to_owned()))?;
            Ok(done)
        })
    }
}

/// How often the device sends to a client that may sleep, for how long, and a datagram's octets.
const EACH: Duration = Duration::from_millis(500);
const WHOLE: Duration = Duration::from_secs(30);
const PULSE: u16 = 500;
/// A datagram later than this behind the others' time was kept for a client that slept: awake, the air takes one within a
/// few milliseconds.
pub const KEPT_A_WHILE: u64 = 20_000;

/// The laptop awake, asleep between its frames, and asleep while the router's streams go: the device sends it a datagram
/// each half second, and each comes.
fn a_sleeper(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, _) = Network::named(cx, Security::Wpa2)?;
    network.serves(cx)?;
    let router = network.joined_by_the_router_there(cx, "router")?;
    let mut slept = 0;
    for (name, power) in [
        ("awake", StationPower::Awake),
        ("asleep", StationPower::Saves),
    ] {
        let laptop = network.joined_by_the_laptop(cx, name, (StationSecurity::Wpa2, power))?;
        awaits(cx, |now| now.iter().count() == 2)?;
        let own = the_laptop_s()?;
        let alone = pulses(cx, own, &mut ())?;
        let mut streams = Streams::new(Ipv4Addr::UNSPECIFIED, ACCESS_POINT_OVER_THE_ROUTER);
        let beside = pulses(cx, own, &mut streams)?;
        let took = stream_from(own, ACCESS_POINT, STREAM)?;
        let (_, left) = laptop.leaves()?;
        awaits(cx, |now| now.iter().count() == 1)?;
        cx.measure(
            name,
            json!({
                "alone": alone.told(),
                "beside_the_router": beside.told(),
                "streams_of_the_router_meanwhile": streams.told(),
                "its_own_stream_ms": took.as_millis(),
                "left": left,
            }),
        );
        for pulses in [&alone, &beside] {
            check(
                pulses.late.len().saturating_add(1) >= pulses.sent,
                format!(
                    "{} of {} datagrams came {name}",
                    pulses.late.len(),
                    pulses.sent
                ),
            )?;
        }
        check(left.joins == 1, format!("it joined {} times", left.joins))?;
        streams.went()?;
        if power == StationPower::Saves {
            slept = alone.kept();
        }
    }
    none_lost(&refused(cx)?)?;
    router.leaves()?;
    halts(cx)?;
    ends(cx)?;
    if slept == 0 {
        return Err(Failure::NotJudged(
            Cause::Stand,
            "the laptop did not sleep: no datagram waited for it".to_owned(),
        ));
    }
    Ok(())
}

/// The datagrams of a series that came: how late each was behind the quickest of them, in microseconds.
pub struct Pulses {
    pub sent: usize,
    pub late: Vec<u64>,
}

impl Pulses {
    /// How many waited for the client.
    pub fn kept(&self) -> usize {
        self.late
            .iter()
            .filter(|late| **late > KEPT_A_WHILE)
            .count()
    }

    pub fn told(&self) -> Value {
        json!({ "sent": self.sent, "came": self.late.len(), "kept": self.kept(), "late_us": self.late })
    }
}

/// The thousands of bits a second of texts of `octets`, one each `period`.
pub fn rate_of(octets: u16, period: Duration) -> Option<u32> {
    let ms = u32::try_from(period.as_millis()).ok()?;
    u32::from(octets).saturating_mul(8).checked_div(ms)
}

/// The device sends to the laptop at `own` while `beside` goes.
pub fn pulses(cx: &mut Cx<'_>, own: Ipv4Addr, beside: &mut impl Beside) -> Result<Pulses, Failure> {
    let socket = socket_from(own, ACCESS_POINT)?;
    let to = oer_hil_host_echo::link::opens(&socket)?;
    let posted = cx.device(DUT)?.post(MoveDatagrams {
        way: Way::ToTheHost {
            address: to.ip().octets(),
            port: to.port(),
        },
        octets: PULSE,
        ms: u32::try_from(WHOLE.as_millis()).unwrap_or(u32::MAX),
        kbit_per_s: rate_of(PULSE, EACH),
    })?;
    let came = beside.while_it_goes(cx, || numbered(&socket))?;
    let moved = moved(cx.device(DUT)?.wait(posted, WHOLE)?)?;
    let each = u64::try_from(EACH.as_micros()).unwrap_or(u64::MAX);
    // Each as far behind its own time as it came, and the quickest at nought.
    let behind = came
        .into_iter()
        .map(|(number, at)| {
            i128::from(at).saturating_sub(i128::from(u64::from(number).saturating_mul(each)))
        })
        .collect::<Vec<_>>();
    let quickest = behind.iter().copied().min().unwrap_or(0);
    Ok(Pulses {
        sent: usize::try_from(moved.datagrams).unwrap_or(usize::MAX),
        late: behind
            .into_iter()
            .map(|at| u64::try_from(at.saturating_sub(quickest)).unwrap_or(u64::MAX))
            .collect(),
    })
}

/// The datagrams that come until none does for two seconds: the number of each, once, and when it came, in microseconds.
pub fn numbered(socket: &UdpSocket) -> std::collections::BTreeMap<u32, u64> {
    let begun = Instant::now();
    let mut came = std::collections::BTreeMap::new();
    let mut text = [0; 2_048];
    while let Ok(length) = socket.recv(&mut text) {
        let at = u64::try_from(begun.elapsed().as_micros()).unwrap_or(u64::MAX);
        if let Some(number) = text.get(..length).and_then(<[u8]>::first_chunk) {
            came.entry(u32::from_be_bytes(*number)).or_insert(at);
        }
    }
    came
}
