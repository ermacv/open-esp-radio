//! The group's next key while the network serves: behind a client that leaves, and by time.

use std::net::{Ipv4Addr, UdpSocket};
use std::time::Duration;

use oer_hil_host_air::{UnderAKey, group_keys};
use oer_hil_host_harness::{Case, Cause, Cx, Failure, check};
use oer_hil_services_access_point::Security;
use oer_hil_services_link::{DatagramsMoved, MoveDatagrams, Way};
use oer_lab_records::station::{StationPower, StationSecurity};
use oer_protocols_ieee802_wire::Eui48;
use serde_json::json;

use crate::network::{KEPT, Network, heard, the_laptop_s, the_router_listens};
use crate::others::{numbered, rate_of, unread};
use crate::{DUT, awaits, ends, halts, none_lost, refused, stands};

/// Everybody of the device's network.
const EVERYBODY: Ipv4Addr = Ipv4Addr::new(10, 234, 0, 255);
/// How often the device sends to everybody.
const EACH: Duration = Duration::from_millis(100);
const OCTETS: u16 = 100;

/// Of an image whose group's keys go for ten seconds.
pub const CASES: [Case; 1] = [Case {
    name: "the-group-s-key-by-time",
    within: Duration::from_secs(600),
    run: by_time,
}];
/// How long those go, and how many changes a stay of the laptop holds.
pub const LASTS: Duration = Duration::from_secs(10);
const CHANGES: u32 = 15;

/// The device sends to everybody for `whole`, ten times a second, while `meanwhile` goes: what that gives.
pub fn to_everybody<T>(
    cx: &mut Cx<'_>,
    port: u16,
    whole: Duration,
    meanwhile: impl FnOnce(&mut Cx<'_>) -> Result<T, Failure>,
) -> Result<(T, u32), Failure> {
    let posted = cx.device(DUT)?.post(MoveDatagrams {
        way: Way::ToTheHost {
            address: EVERYBODY.octets(),
            port,
        },
        octets: OCTETS,
        ms: u32::try_from(whole.as_millis()).unwrap_or(u32::MAX),
        kbit_per_s: rate_of(OCTETS, EACH),
    })?;
    let given = meanwhile(cx)?;
    match cx.device(DUT)?.wait(posted, whole)? {
        DatagramsMoved::Moved(moved) => Ok((given, moved.datagrams)),
        other => Err(Failure::Fail(format!("nothing was sent: {other:?}"))),
    }
}

/// Where the laptop hears what goes to everybody, at a port of its own, whose number it is told too.
pub fn hears() -> Result<(UdpSocket, u16), Failure> {
    let socket = |error: std::io::Error| {
        Failure::NotJudged(Cause::Stand, format!("a socket for everybody: {error}"))
    };
    let hears = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).map_err(socket)?;
    hears
        .set_read_timeout(Some(Duration::from_secs(2)))
        .map_err(socket)?;
    let port = hears.local_addr().map_err(socket)?.port();
    Ok((hears, port))
}

/// How many datagrams came, and how many are missing between the first of them and the last. The group is not acknowledged, so
/// the air may lose one: two of a hundred are allowed.
pub fn few_missing(came: &std::collections::BTreeMap<u32, u64>) -> Result<(usize, u32), Failure> {
    let (Some((first, _)), Some((last, _))) = (came.first_key_value(), came.last_key_value())
    else {
        return Err(Failure::Fail("nothing to everybody came".to_owned()));
    };
    let sent = last.saturating_sub(*first).saturating_add(1);
    let here = u32::try_from(came.len()).unwrap_or(u32::MAX);
    let missing = sent.saturating_sub(here);
    check(
        missing.saturating_mul(50) <= sent,
        format!("{missing} of {sent} datagrams to everybody are missing"),
    )?;
    Ok((came.len(), missing))
}

fn keys(cx: &mut Cx<'_>, file: &[u8]) -> Result<Vec<UnderAKey>, Failure> {
    let own = Eui48::new(stands(cx)?.own);
    group_keys(file, own).map_err(unread)
}

/// The laptop leaves while the device sends to everybody, and is back at once: the group goes under another key once, and the
/// laptop hears it from its second join on.
pub fn behind_a_leave(cx: &mut Cx<'_>) -> Result<(), Failure> {
    const WHOLE: Duration = Duration::from_secs(60);
    const STAYS: Duration = Duration::from_secs(5);
    let by = (StationSecurity::Wpa2, StationPower::Awake);
    let (network, _) = Network::named(cx, Security::Wpa2)?;
    network.serves(cx)?;
    let first = network.joined_by_the_laptop(cx, "first", by)?;
    awaits(cx, |now| now.iter().count() == 1)?;
    let listens = the_router_listens(cx, "group.pcap", KEPT)?;
    let (hears, port) = hears()?;
    let (came, sent) = to_everybody(cx, port, WHOLE, |cx| {
        std::thread::sleep(STAYS);
        first.leaves()?;
        awaits(cx, |now| now.iter().count() == 0)?;
        let again = network.joined_by_the_laptop(cx, "again", by)?;
        awaits(cx, |now| now.iter().count() == 1)?;
        the_laptop_s()?;
        // What came to the first one waits in the socket.
        let before = drained(&hears)?;
        let came = numbered(&hears);
        let (_, left) = again.leaves()?;
        check(left.joins == 1, format!("it joined {} times", left.joins))?;
        Ok((before, came))
    })?;
    let (before, came) = came;
    let under = keys(cx, &heard(listens)?)?;
    let told = few_missing(&came);
    cx.measure(
        "behind-a-leave",
        json!({ "sent": sent, "before": before, "came": came.len(), "under": under }),
    );
    none_lost(&refused(cx)?)?;
    halts(cx)?;
    ends(cx)?;
    told?;
    // Its second leave is behind the last datagram, or so near that a second change shows one more.
    check(
        matches!(under.len(), 2 | 3),
        format!("the group went under these keys: {under:?}"),
    )
}

/// How many datagrams wait in `socket`, which is empty then.
fn drained(socket: &UdpSocket) -> Result<usize, Failure> {
    let blocks = |on| {
        socket
            .set_nonblocking(on)
            .map_err(|error| Failure::NotJudged(Cause::Stand, format!("a socket: {error}")))
    };
    blocks(true)?;
    let mut text = [0; 2_048];
    let mut count = 0_usize;
    while socket.recv(&mut text).is_ok() {
        count = count.saturating_add(1);
    }
    blocks(false)?;
    Ok(count)
}

/// The keys change each ten seconds under the laptop, awake and then asleep, while the device sends to everybody: no change is
/// left out, what goes to everybody is heard, and the laptop stays.
fn by_time(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let whole = LASTS.saturating_mul(CHANGES);
    for (name, power) in [
        ("awake", StationPower::Awake),
        ("asleep", StationPower::Saves),
    ] {
        let (network, _) = Network::named(cx, Security::Wpa2)?;
        network.serves(cx)?;
        let joined = network.joined_by_the_laptop(cx, name, (StationSecurity::Wpa2, power))?;
        awaits(cx, |now| now.iter().count() == 1)?;
        let listens = the_router_listens(cx, &format!("{name}.pcap"), KEPT)?;
        let (hears, port) = hears()?;
        let (came, sent) = to_everybody(cx, port, whole, |_| Ok(numbered(&hears)))?;
        let under = keys(cx, &heard(listens)?)?;
        let told = few_missing(&came);
        let (_, left) = joined.leaves()?;
        cx.measure(
            name,
            json!({ "sent": sent, "came": came.len(), "under": under, "joins": left.joins }),
        );
        none_lost(&refused(cx)?)?;
        halts(cx)?;
        told?;
        check(left.joins == 1, format!("it joined {} times", left.joins))?;
        let changes = u32::try_from(under.len().saturating_sub(1)).unwrap_or(u32::MAX);
        // The time of the last change may lie at either end.
        check(
            changes.abs_diff(CHANGES) <= 1,
            format!("{changes} changes of the key in {whole:?}"),
        )?;
    }
    ends(cx)
}
