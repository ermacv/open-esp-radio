//! What the scenario asks of the station.

use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use oer_hil_host_harness::{Cx, Failure};
use serde_json::json;

use oer_hil_services_station::{
    Connect, Connected, Linked, NameNetwork, Named, Read, Security, Stands,
};

use crate::network::Network;

/// The station's board, beside which a scenario may have others.
pub const DUT: &str = "dut";
/// An answer that waits for no frame of the air, or for a few.
pub const ANSWER: Duration = Duration::from_secs(10);
/// How often the station is read while an address is awaited.
const LOOK: Duration = Duration::from_millis(50);

/// Name `network`, joined by `security` with `password`: how long the secret took, in microseconds.
pub fn names(
    cx: &mut Cx<'_>,
    network: &Network,
    security: Security,
    password: &str,
) -> Result<u32, Failure> {
    names_to(cx, DUT, network, security, password)
}

/// The same of the station on the board of `role`.
pub fn names_to(
    cx: &mut Cx<'_>,
    role: &str,
    network: &Network,
    security: Security,
    password: &str,
) -> Result<u32, Failure> {
    let long = |_| Failure::Defect("a name or a password is too long".to_owned());
    let asked = NameNetwork {
        name: heapless::Vec::from_slice(network.name().as_bytes()).map_err(long)?,
        password: heapless::Vec::from_slice(password.as_bytes()).map_err(long)?,
        security,
    };
    match cx.device(role)?.call(asked, ANSWER)? {
        Named::Taken { secret_us } => Ok(secret_us),
        other => Err(Failure::Fail(format!(
            "the network was not taken: {other:?}"
        ))),
    }
}

/// Connect, within `limit`.
pub fn joins(cx: &mut Cx<'_>, limit: Duration) -> Result<Linked, Failure> {
    joins_at(cx, DUT, limit)
}

/// The same of the station on the board of `role`.
pub fn joins_at(cx: &mut Cx<'_>, role: &str, limit: Duration) -> Result<Linked, Failure> {
    match cx.device(role)?.call(Connect, limit)? {
        Connected::Linked(linked) => {
            let now = stands_at(cx, role)?;
            if let Some(why) = now.last_failure {
                // Since its start: an attempt that failed is followed by another, and the link alone does not tell of it.
                let told = json!({ "failures": now.failures, "last": format!("{why:?}"), "random": now.random_failures });
                cx.measure(format!("{role}-failures-before-this-link"), told);
            }
            Ok(linked)
        }
        other => Err(Failure::Fail(format!(
            "the station did not join: {other:?}"
        ))),
    }
}

pub fn stands(cx: &mut Cx<'_>) -> Result<Stands, Failure> {
    stands_at(cx, DUT)
}

pub fn stands_at(cx: &mut Cx<'_>, role: &str) -> Result<Stands, Failure> {
    cx.device(role)?.call(Read, ANSWER)
}

/// The router, in the network that it serves to stations.
const ROUTER: Ipv4Addr = Ipv4Addr::new(10, 231, 0, 1);

/// The address that the station leased in the router's network, within `limit`.
pub fn leases(cx: &mut Cx<'_>, limit: Duration) -> Result<Ipv4Addr, Failure> {
    leases_in(cx, limit, ROUTER)
}

/// The same of the station on the board of `role`.
pub fn leases_at(cx: &mut Cx<'_>, role: &str, limit: Duration) -> Result<Ipv4Addr, Failure> {
    leases_of(cx, role, limit, ROUTER)
}

/// The address that it leased of `server`, in whose network of 254 it lies. One of a network before is given up as this
/// server grants its own.
pub fn leases_in(cx: &mut Cx<'_>, limit: Duration, server: Ipv4Addr) -> Result<Ipv4Addr, Failure> {
    leases_of(cx, DUT, limit, server)
}

/// The same of the station on the board of `role`.
pub fn leases_of(
    cx: &mut Cx<'_>,
    role: &str,
    limit: Duration,
    server: Ipv4Addr,
) -> Result<Ipv4Addr, Failure> {
    let begun = Instant::now();
    loop {
        let now = stands_at(cx, role)?;
        if let Some(address) = now.address
            && address
                .iter()
                .zip(server.octets())
                .take(3)
                .all(|(one, other)| *one == other)
        {
            // A lease outlives its link, and is asked for again behind the next one: only the first one's
            // time says anything.
            let took = now.leased_us.checked_sub(now.linked_us);
            cx.measure(
                if role == DUT {
                    "link-to-a-lease".to_owned()
                } else {
                    format!("{role}-link-to-a-lease")
                },
                took.map_or(json!("kept"), |us| json!({ "us": us })),
            );
            return Ok(address.into());
        }
        if begun.elapsed() > limit {
            return Err(Failure::Fail(format!("no address came: {now:?}")));
        }
        std::thread::sleep(LOOK);
    }
}
