//! What the beacons say waits for a client that sleeps, and for the group, and what goes behind them.

use std::net::Ipv4Addr;
use std::time::Duration;

use oer_hil_host_air::{Sleep, Waits, joining};
use oer_hil_host_harness::{Cause, Cx, Failure, check};
use oer_hil_services_access_point::Security;
use oer_hil_services_link::{MoveDatagrams, Way};
use oer_lab_records::station::{StationPower, StationSecurity};
use oer_protocols_ieee802_wire::Eui48;
use serde_json::json;

use crate::network::{KEPT, Network, heard, the_laptop_s, the_router_listens};
use crate::others::{pulses, rate_of, unread};
use crate::{DUT, awaits, ends, halts, none_lost, refused, stands, the_one};

/// An address of the network that nobody has: the access point asks everybody for it, again and again.
const NOBODY: Ipv4Addr = Ipv4Addr::new(10, 234, 0, 200);
const ASKS: Duration = Duration::from_secs(20);

/// The laptop asleep: a datagram each half second, and then questions to everybody. The router keeps whole beacons.
pub fn for_the_laptop(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, _) = Network::named(cx, Security::Wpa2)?;
    network.serves(cx)?;
    let listens = the_router_listens(cx, "joins.pcap", KEPT)?;
    let laptop =
        network.joined_by_the_laptop(cx, "asleep", (StationSecurity::Wpa2, StationPower::Saves))?;
    let client = the_one(&awaits(cx, |now| now.iter().count() == 1)?)?;
    let radio = Eui48::new(client.address);
    let association = identifier(&heard(listens)?, radio)?;
    let own = the_laptop_s()?;

    let listens = the_router_listens(cx, "pulses.pcap", KEPT)?;
    let came = pulses(cx, own, &mut ())?;
    let to_it = Air::of(cx, &heard(listens)?, (radio, association))?;
    cx.measure(
        "to-it",
        json!({ "came": came.told(), "sleep": to_it.slept, "waits": to_it.waits }),
    );

    let listens = the_router_listens(cx, "asks.pcap", KEPT)?;
    let posted = cx.device(DUT)?.post(MoveDatagrams {
        way: Way::ToTheHost {
            address: NOBODY.octets(),
            port: 9,
        },
        octets: 100,
        ms: u32::try_from(ASKS.as_millis()).unwrap_or(u32::MAX),
        kbit_per_s: rate_of(100, Duration::from_millis(500)),
    })?;
    std::thread::sleep(ASKS);
    let _sent = cx.device(DUT)?.wait(posted, ASKS)?;
    let to_the_group = Air::of(cx, &heard(listens)?, (radio, association))?;
    cx.measure(
        "to-the-group",
        json!({ "sleep": to_the_group.slept, "waits": to_the_group.waits }),
    );

    none_lost(&refused(cx)?)?;
    let (_, left) = laptop.leaves()?;
    halts(cx)?;
    ends(cx)?;
    check(left.joins == 1, format!("it joined {} times", left.joins))?;
    to_it.slept("the laptop")?;
    to_the_group.slept("the laptop")?;
    to_it.to_it_as_said(came.kept())?;
    to_the_group.to_the_group_as_said()
}

/// The identifier that the access point gave `radio`, as the router heard it.
pub fn identifier(joins: &[u8], radio: Eui48) -> Result<u16, Failure> {
    joining(joins, radio)
        .map_err(unread)?
        .association
        .ok_or_else(|| {
            Failure::NotJudged(
                Cause::Evidence,
                "the router heard no response that took the client".to_owned(),
            )
        })
}

/// What the router heard of a client's sleep, and of what waited for it.
pub struct Air {
    pub slept: Sleep,
    pub waits: Waits,
}

impl Air {
    pub fn of(cx: &mut Cx<'_>, file: &[u8], client: (Eui48, u16)) -> Result<Self, Failure> {
        let own = Eui48::new(stands(cx)?.own);
        Ok(Self {
            slept: Sleep::of(file, client.0).map_err(unread)?,
            waits: Waits::of(file, own, client).map_err(|untold| {
                Failure::NotJudged(Cause::Evidence, format!("the capture: {untold}"))
            })?,
        })
    }

    /// It slept for a quarter of the time at the least, by its own word: each frame wakes it for a while. Of one that did not
    /// nothing is shown.
    pub fn slept(&self, who: &str) -> Result<(), Failure> {
        if self.slept.asleep.saturating_mul(4) >= self.slept.heard {
            return Ok(());
        }
        Err(Failure::NotJudged(
            Cause::Stand,
            format!(
                "{who} slept for {:?} of {:?}",
                self.slept.asleep, self.slept.heard
            ),
        ))
    }

    /// Nine of ten of the frames that waited, `kept` of them by when they came, went behind a beacon that had the client's bit,
    /// and the bit stood for no longer than a second with nothing behind it.
    pub fn to_it_as_said(&self, kept: usize) -> Result<(), Failure> {
        let went = self.waits.to_it;
        check(
            kept > 0 && most(went.behind_its_bit, kept),
            format!("{kept} datagrams waited, and there went: {went:?}"),
        )?;
        check(
            most(
                went.behind_its_bit,
                sum(went.behind_its_bit, went.to_one_asleep_unsaid),
            ),
            format!("frames to one that sleeps without a word: {went:?}"),
        )?;
        check(
            self.waits.longest_until_a_frame <= 10,
            format!(
                "{} beacons had the bit and no frame went",
                self.waits.longest_until_a_frame
            ),
        )
    }

    /// The same of the group's, whose bit a DTIM beacon alone has.
    fn to_the_group_as_said(&self) -> Result<(), Failure> {
        let went = self.waits.to_the_group;
        check(
            went.behind_its_bit > 0
                && most(
                    went.behind_its_bit,
                    sum(went.behind_its_bit, went.to_one_asleep_unsaid),
                ),
            format!("frames to everybody while one sleeps: {went:?}"),
        )
    }
}

fn sum(one: u32, other: u32) -> usize {
    usize::try_from(one.saturating_add(other)).unwrap_or(usize::MAX)
}

/// Whether `part` is nine tenths of `whole`, or more.
fn most(part: u32, whole: usize) -> bool {
    sum(part, 0).saturating_mul(10) >= whole.saturating_mul(9)
}
