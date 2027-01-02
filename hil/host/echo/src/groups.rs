//! Groups of hosts, both ways: the device's echo hears three, and its datagrams to one come to this host.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use oer_hil_host_harness::{Cx, Failure, check};
use oer_hil_services_link::{DatagramsMoved, HEARD_GROUPS, MoveDatagrams, Way};
use serde_json::json;

use crate::link::{DUT, io};
use crate::traffic::ECHO;

/// A group that the device's echo is not in.
const ANOTHER: [u8; 4] = [239, 9, 9, 9];
/// How many datagrams go to each group, and how often.
const EACH: u32 = 50;
const APART: Duration = Duration::from_millis(20);
/// How long an echo is waited for, behind the last of a group.
const WAITS: Duration = Duration::from_secs(1);
/// A group's frame is not acknowledged, so of fifty the air may lose five.
const ENOUGH: usize = 45;
/// The device's own: so many octets, and for so long.
const OCTETS: u16 = 100;
const SENDS: Duration = Duration::from_secs(2);
/// Fifty a second.
const KBIT_PER_S: u32 = 40;

/// What this host sends from `own` to each group, and how much of it `device` echoed; then what the device sent to the first
/// of them, and how much of it came.
///
/// # Errors
/// A group is not heard, one that nobody joined is, or too little of the device's came.
pub fn both_ways(cx: &mut Cx<'_>, own: Ipv4Addr, device: Ipv4Addr) -> Result<(), Failure> {
    let socket = UdpSocket::bind((own, 0)).map_err(io("a socket"))?;
    socket
        .set_read_timeout(Some(APART))
        .map_err(io("a socket"))?;
    let mut all = Vec::new();
    for group in HEARD_GROUPS.into_iter().chain([ANOTHER]) {
        all.push((group, echoed(&socket, group.into(), device)?));
    }
    let told: Vec<_> = all
        .iter()
        .map(|(group, came)| json!({ "group": Ipv4Addr::from(*group), "sent": EACH, "echoed": came }))
        .collect();
    cx.measure("to-groups", json!(told));
    let (sent, came) = from_the_device(cx, own, HEARD_GROUPS[0].into())?;
    cx.measure("from-the-device", json!({ "sent": sent, "came": came }));
    for (group, came) in all {
        let enough = if group == ANOTHER {
            came == 0
        } else {
            came >= ENOUGH
        };
        check(
            enough,
            format!("of {EACH} to {} came {came}", Ipv4Addr::from(group)),
        )?;
    }
    check(
        sent >= 50
            && came.saturating_mul(10) >= usize::try_from(sent).unwrap_or(0).saturating_mul(9),
        format!("of {sent} that the device sent to a group came {came}"),
    )
}

/// How many of [`EACH`] numbered datagrams to `group` came back from `device`, each counted once.
fn echoed(socket: &UdpSocket, group: Ipv4Addr, device: Ipv4Addr) -> Result<usize, Failure> {
    let mut came = std::collections::BTreeSet::new();
    let mut hears = |until: Instant| {
        let mut text = [0; 16];
        while Instant::now() < until {
            if let Ok((length, SocketAddr::V4(from))) = socket.recv_from(&mut text)
                && *from.ip() == device
                && let Some((number, of)) =
                    text.get(..length).and_then(<[u8]>::split_first_chunk::<4>)
                && *of == group.octets()
            {
                came.insert(u32::from_be_bytes(*number));
            }
        }
    };
    let begun = Instant::now();
    let mut next = begun.checked_add(APART).unwrap_or(begun);
    for number in 0..EACH {
        let mut text = number.to_be_bytes().to_vec();
        text.extend(group.octets());
        socket
            .send_to(&text, (group, ECHO))
            .map_err(io("a datagram to a group"))?;
        hears(next);
        next = next.checked_add(APART).unwrap_or(next);
    }
    let last = Instant::now();
    hears(last.checked_add(WAITS).unwrap_or(last));
    Ok(came.len())
}

/// How many datagrams the device sent to `group`, and how many came to this host at `own`.
fn from_the_device(
    cx: &mut Cx<'_>,
    own: Ipv4Addr,
    group: Ipv4Addr,
) -> Result<(u32, usize), Failure> {
    let hears = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).map_err(io("a socket"))?;
    hears
        .join_multicast_v4(&group, &own)
        .map_err(io("a group"))?;
    hears
        .set_read_timeout(Some(WAITS))
        .map_err(io("a socket"))?;
    let port = hears.local_addr().map_err(io("a socket"))?.port();
    let moved = cx.device(DUT)?.call(
        MoveDatagrams {
            way: Way::ToTheHost {
                address: group.octets(),
                port,
            },
            octets: OCTETS,
            ms: u32::try_from(SENDS.as_millis()).unwrap_or(u32::MAX),
            kbit_per_s: Some(KBIT_PER_S),
        },
        SENDS.saturating_add(Duration::from_secs(10)),
    )?;
    let DatagramsMoved::Moved(moved) = moved else {
        return Err(Failure::Fail(format!("nothing was sent: {moved:?}")));
    };
    // They waited in the socket.
    let mut text = [0; 256];
    let came = std::iter::from_fn(|| hears.recv(&mut text).ok()).count();
    Ok((moved.datagrams, came))
}
