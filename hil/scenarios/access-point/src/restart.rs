//! The board starts anew under its clients, and serves the same network.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use oer_hil_host_air::{Sleep, open_ends};
use oer_hil_host_harness::{Cause, Cx, Failure, check};
use oer_hil_services_access_point::{Management, Restart, Security};
use oer_lab_records::phone::PhoneWifi;
use oer_lab_records::station::{StationPower, StationSecurity};
use oer_protocols_ieee802_wire::Eui48;
use serde_json::json;

use crate::network::{
    ACCESS_POINT, KEPT, KEPT_OF_A_STREAM, Network, heard, pings_of_the_phone, the_laptop_s,
    the_phone_is, the_router_listens,
};
use crate::others::{is_by, unread};
use crate::phone;
use crate::{ANSWER, DUT, awaits, awaits_within, clients, ends, halts, stands, the_one};

/// How long a client may take to be back. One that nobody tells anything finds it out by itself behind half a minute and more.
const BACK: Duration = Duration::from_secs(120);

/// A restart under the laptop, which has joined `security` by `by`.
struct Under {
    name: &'static str,
    by: StationSecurity,
    security: Security,
    management: Management,
    power: StationPower,
}

const UNDER: [Under; 4] = [
    Under {
        name: "Wpa2",
        by: StationSecurity::Wpa2,
        security: Security::Wpa2,
        management: Management::Protected,
        power: StationPower::Awake,
    },
    Under {
        name: "Wpa3",
        by: StationSecurity::Wpa3,
        security: Security::Wpa3,
        management: Management::Protected,
        power: StationPower::Awake,
    },
    Under {
        name: "unprotected",
        by: StationSecurity::Wpa2Unprotected,
        security: Security::Wpa2,
        management: Management::Unprotected,
        power: StationPower::Awake,
    },
    Under {
        name: "asleep",
        by: StationSecurity::Wpa2,
        security: Security::Wpa2,
        management: Management::Protected,
        power: StationPower::Saves,
    },
];

/// The laptop is told that it has lost its association and joins again. Awake it sends on meanwhile; asleep it says nothing, and
/// sends from the new network on. How long it was without a link is told, and what of the access point's the router heard.
pub fn under_the_laptop(cx: &mut Cx<'_>) -> Result<(), Failure> {
    const TOLD_SOON: Duration = Duration::from_secs(10);
    let mut all = Vec::new();
    for under in &UNDER {
        all.push((under.name, restarts(cx, under)?));
        halts(cx)?;
        ends(cx)?;
    }
    for (name, under) in all {
        check(
            under.without < TOLD_SOON && under.joins == 2,
            format!(
                "{name}: {:?} without a link, and {} joins",
                under.without, under.joins
            ),
        )?;
        if under.slept == Some(false) {
            return Err(Failure::NotJudged(
                Cause::Stand,
                "the laptop did not sleep as the board started anew".to_owned(),
            ));
        }
    }
    Ok(())
}

struct Restarted {
    without: Duration,
    joins: u32,
    /// Of one that was to sleep.
    slept: Option<bool>,
}

fn restarts(cx: &mut Cx<'_>, under: &Under) -> Result<Restarted, Failure> {
    /// This host greets a network for some ten seconds by itself, and sleeps behind that.
    const LEFT_ALONE: Duration = Duration::from_secs(30);
    /// So long it was asleep at a stretch, which the restart ended.
    const SLEEPS: Duration = Duration::from_secs(5);
    let (network, _) = Network::named(cx, under.security)?;
    network.serves(cx)?;
    let joined = network.joined_by_the_laptop(cx, under.name, (under.by, under.power))?;
    let client = the_one(&awaits(cx, |now| now.iter().count() == 1)?)?;
    is_by(&client, under.by, under.management)?;
    let socket = oer_hil_host_echo::link::socket_from(the_laptop_s()?, ACCESS_POINT)?;
    let own = Eui48::new(stands(cx)?.own);
    let each = match under.power {
        StationPower::Awake => Duration::from_millis(50),
        StationPower::Saves => Duration::from_secs(1),
    };
    let sends = || {
        // Nobody is there to take it for a while.
        let _lost = socket.send(&[0; 64]);
    };
    let (talks, over) = (
        AtomicBool::new(under.power == StationPower::Awake),
        AtomicBool::new(false),
    );
    let (listens, without) = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !over.load(Ordering::Relaxed) {
                if talks.load(Ordering::Relaxed) {
                    sends();
                    std::thread::sleep(each);
                } else {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        });
        let ran = (|| {
            let listens =
                the_router_listens(cx, &format!("{}.pcap", under.name), KEPT_OF_A_STREAM)?;
            if under.power == StationPower::Saves {
                std::thread::sleep(LEFT_ALONE);
            }
            // At once, for a client that heard no beacon for some two seconds has left by itself.
            anew(cx, &network)?;
            talks.store(true, Ordering::Relaxed);
            let begun = Instant::now();
            awaits_within(cx, BACK, |now| now.iter().count() == 1)?;
            Ok::<_, Failure>((listens, begun.elapsed()))
        })();
        over.store(true, Ordering::Relaxed);
        ran
    })?;
    let file = heard(listens)?;
    let told = open_ends(&file, own).map_err(unread)?;
    let reasons = told.iter().map(|end| end.reason).collect::<Vec<_>>();
    let slept = Sleep::of(&file, Eui48::new(client.address)).map_err(unread)?;
    let (_, left) = joined.leaves()?;
    cx.measure(
        under.name,
        json!({
            "client": format!("{:?}", client.protection),
            "without_a_link_ms": without.as_millis(),
            "told_by_reasons": reasons,
            "joins": left.joins,
            "sleep": slept,
        }),
    );
    Ok(Restarted {
        without,
        joins: left.joins,
        slept: match under.power {
            StationPower::Awake => None,
            StationPower::Saves => Some(slept.longest > SLEEPS),
        },
    })
}

/// The board starts anew, and `network` is served again.
fn anew(cx: &mut Cx<'_>, network: &Network) -> Result<(), Failure> {
    cx.device(DUT)?.call(Restart, ANSWER)?;
    cx.device(DUT)?.follow_restart()?;
    network.names(cx)?;
    network.serves(cx)
}

/// The phone, left alone until it sleeps, comes back by itself. Where it goes to another network that it knows, nothing is
/// judged.
pub fn under_the_phone(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, phone) = phone::on_the_network(cx)?;
    let listens = the_router_listens(cx, "restart.pcap", KEPT)?;
    std::thread::sleep(phone::LEFT_ALONE);
    let own = Eui48::new(stands(cx)?.own);
    anew(cx, &network)?;
    let begun = Instant::now();
    let is_back = loop {
        if clients(cx)?.iter().count() == 1 {
            break true;
        }
        if begun.elapsed() > BACK {
            break false;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let without = begun.elapsed();
    let pinged = if is_back {
        // The access point has it before its DHCP is done.
        phone::has_an_address(cx, 0)?;
        pings_of_the_phone(cx, "pings-behind")?
    } else {
        Vec::new()
    };
    // Sooner or later it prefers another network that it knows, which has an Internet behind it.
    let now = clients(cx)?;
    let elsewhere = the_phone_is(cx, "behind")? == PhoneWifi::Another;
    let file = heard(listens)?;
    let slept = Sleep::of(&file, phone.radio).map_err(unread)?;
    let told = open_ends(&file, own).map_err(unread)?;
    let reasons = told.iter().map(|end| end.reason).collect::<Vec<_>>();
    cx.measure(
        "the-phone",
        json!({
            "came_back": is_back,
            "without_a_link_ms": without.as_millis(),
            "pings_behind": pinged,
            "came": now.joined,
            "left": now.left,
            "went_to_another_network": elsewhere,
            "told_by_reasons": reasons,
            "sleep": slept,
        }),
    );
    phone::leaves(cx, &network)?;
    if elsewhere {
        return Err(Failure::NotJudged(
            Cause::Stand,
            "the phone went to another network that it knows".to_owned(),
        ));
    }
    check(is_back, format!("the phone was not back within {BACK:?}"))?;
    check(
        pinged.len() >= 8 && now.joined == 1,
        format!(
            "{} of 10 pings came back, and it came {} times",
            pinged.len(),
            now.joined
        ),
    )?;
    phone::it_slept(&slept)
}
