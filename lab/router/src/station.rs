//! Independent router observations for the HIL station. Remote output is
//! filtered before it leaves the router, except numeric ping output parsed on
//! the host; identities stay masked in evidence.

use std::{net::Ipv4Addr, time::Duration};

use oer_lab_records::{
    router::{EchoCount, RouterStation},
    spans,
};
use oer_lab_station::ping::{self, Ping};
use serde::{Deserialize, Serialize};

use oer_lab_capture::quote;

use crate::{
    mac::Mac,
    ssh::{Remote, Result, Ssh},
};

pub mod airtime;
pub mod held;
pub mod link;
pub mod network;
pub mod shared;
pub mod stream;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Lease {
    pub address: Ipv4Addr,
    pub remaining: Remaining,
}

/// What is left of a lease.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Remaining {
    #[serde(rename = "seconds")]
    For(#[serde(with = "spans::seconds")] Duration),
    /// The lease does not end.
    NoEnd,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Echo {
    pub at_us: u64,
    pub source: Ipv4Addr,
    pub destination: Ipv4Addr,
    pub reply: bool,
    pub identifier: u16,
    pub sequence: u16,
}

pub fn usable_address(address: Ipv4Addr) -> bool {
    !address.is_unspecified()
        && !address.is_loopback()
        && !address.is_multicast()
        && !address.is_broadcast()
        && !address.is_link_local()
}

fn mac_text(mac: Mac) -> String {
    mac.octets().map(|b| format!("{b:02x}")).join(":")
}

/// Read only the selected target's station state, never another peer's MAC. Whether it is a station of HT and of
/// HE is the word of the router's program, which has it from the elements of the request that it took.
///
/// SOURCE: OpenWrt 25.12.5, `package/network/services/hostapd/src/src/ap/ubus.c`, `hostapd_bss_get_clients`.
pub fn station(remote: &mut dyn Remote, interface: &str, target: Mac) -> Result<RouterStation> {
    let script = format!(
        "set -e\ninfo=$(iw dev {} station dump)\nprintf '%s\\n' \"$info\" | \
         awk -v target={} '\n\
         $1 == \"Station\" {{ selected=(tolower($2)==target); if(selected) found++ }}\n\
         selected && $1 == \"authorized:\" {{ authorized=($2==\"yes\") }}\n\
         selected && $1 == \"authenticated:\" {{ authenticated=($2==\"yes\") }}\n\
         selected && $1 == \"associated:\" {{ associated=($2==\"yes\") }}\n\
         END {{ printf \"%d %d %d %d\\n\", found, authenticated, associated, authorized }}'\n\
         ubus call {} get_clients | jsonfilter -e {} -e {} || true",
        quote(interface)?,
        quote(&mac_text(target))?,
        quote(&format!("hostapd.{interface}"))?,
        quote(&format!("@.clients[\"{}\"].ht", mac_text(target)))?,
        quote(&format!("@.clients[\"{}\"].he", mac_text(target)))?,
    );
    parse_station(&remote.run(&script)?)
}

pub fn parse_station(text: &str) -> Result<RouterStation> {
    let values = text.split_whitespace().collect::<Vec<_>>();
    let [present, authenticated, associated, authorized, formats @ ..] = values.as_slice() else {
        return Err("invalid router station observation".to_owned());
    };
    let flag = |s: &str| match s {
        "0" | "false" => Ok(false),
        "1" | "true" => Ok(true),
        _ => Err("invalid router station flag".to_owned()),
    };
    let (ht, he) = match formats {
        // The program has no such station.
        [] => (false, false),
        [ht, he] => (flag(ht)?, flag(he)?),
        _ => {
            return Err(
                "the router's program tells a station's formats in no known form".to_owned(),
            );
        }
    };
    let state = RouterStation {
        present: flag(present)?,
        authenticated: flag(authenticated)?,
        associated: flag(associated)?,
        authorized: flag(authorized)?,
        ht,
        he,
    };
    if state.associated && formats.is_empty() {
        return Err(
            "the router's program does not tell the formats of an associated station".to_owned(),
        );
    }
    if !state.present && (state.authenticated || state.associated || state.authorized) {
        return Err("absent router station has association flags".to_owned());
    }
    Ok(state)
}

/// How the router's script tells a lease without an end, whose expiry
/// dnsmasq writes as 0.
///
/// SOURCE: dnsmasq 2.90 `src/lease.c::lease_update_file`, which writes
/// `lease->expires`, 0 for an infinite lease.
const NO_END: &str = "no-end";

/// dnsmasq's matching MAC only; hostnames and client identifiers stay remote.
/// Ambiguous leases refuse the observation.
pub fn lease(remote: &mut dyn Remote, target: Mac) -> Result<Option<Lease>> {
    let script = format!(
        "set -e\nnow=$(date +%s)\nawk -v target={} -v now=\"$now\" \
         'tolower($2)==target {{ if(NF!=5 || $1 !~ /^[0-9]+$/) {{print \"invalid\"; next}}; \
         if($1==0) print $3, \"{NO_END}\"; else print $3, ($1>now ? $1-now : 0) }}' {}",
        quote(&mac_text(target))?,
        quote(network::LEASE_FILE)?
    );
    parse_lease(&remote.run(&script)?)
}

pub fn parse_lease(text: &str) -> Result<Option<Lease>> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let values = text.split_whitespace().collect::<Vec<_>>();
    let [address, remaining] = values.as_slice() else {
        return Err("ambiguous or invalid router DHCP lease".to_owned());
    };
    let address = address
        .parse()
        .map_err(|_| "invalid router lease address")?;
    if !usable_address(address) {
        return Err("unusable router lease address".to_owned());
    }
    let remaining = match *remaining {
        NO_END => Remaining::NoEnd,
        seconds => seconds
            .parse()
            .map(|seconds| Remaining::For(Duration::from_secs(seconds)))
            .map_err(|_| "invalid router lease lifetime")?,
    };
    Ok(Some(Lease { address, remaining }))
}

pub fn ping(ssh: &Ssh, address: Ipv4Addr, count: EchoCount) -> Result<Ping> {
    if !usable_address(address) {
        return Err("unusable ping address".to_owned());
    }
    let output = ssh.output(
        &ping::script(address, count, None),
        ping::series(count, ping::ECHO_SPARE),
    )?;
    // Native ping may exit 1 on packet loss; its counts still feed the gates.
    if !matches!(output.status.code(), Some(0 | 1)) {
        return Err("router ping command failed".to_owned());
    }
    ping::parse(std::str::from_utf8(&output.stdout).map_err(|_| "invalid router ping encoding")?)
        .map_err(|error| error.to_string())
}

/// Decode only numeric IPv4 ICMP echo rows. No raw packet or identifiers are
/// retained. A truncated, foreign or unsupported line refuses the observation.
pub fn parse_echoes(text: &str) -> Result<Vec<Echo>> {
    if text.len() > 128 * 1024 {
        return Err("oversized ICMP observation".to_owned());
    }
    let mut echoes = Vec::new();
    for line in text.lines() {
        let p = line.split_whitespace().collect::<Vec<_>>();
        let [
            at,
            "IP",
            source,
            ">",
            destination,
            "ICMP",
            "echo",
            kind,
            "id",
            id,
            "seq",
            sequence,
            "length",
            length,
        ] = p.as_slice()
        else {
            return Err("invalid ICMP observation row".to_owned());
        };
        let reply = match *kind {
            "request," => false,
            "reply," => true,
            _ => return Err("non-echo ICMP observation".to_owned()),
        };
        let (seconds, fraction) = at.split_once('.').ok_or("invalid ICMP timestamp")?;
        if fraction.len() != 6 || !fraction.bytes().all(|b| b.is_ascii_digit()) {
            return Err("invalid ICMP timestamp precision".to_owned());
        }
        let at_us = seconds
            .parse::<u64>()
            .ok()
            .and_then(|s| s.checked_mul(1_000_000))
            .and_then(|s| s.checked_add(fraction.parse().ok()?))
            .ok_or("invalid ICMP timestamp")?;
        let parse_u16 = |s: &str| {
            s.strip_suffix(',')
                .ok_or("invalid ICMP delimiter")?
                .parse::<u16>()
                .map_err(|_| "invalid ICMP number")
        };
        if length.parse::<u16>().map_err(|_| "invalid ICMP length")? < 8 {
            return Err("short ICMP echo".to_owned());
        }
        echoes.push(Echo {
            at_us,
            reply,
            source: source.parse().map_err(|_| "invalid ICMP source")?,
            destination: destination
                .strip_suffix(':')
                .ok_or("invalid ICMP destination")?
                .parse()
                .map_err(|_| "invalid ICMP destination")?,
            identifier: parse_u16(id)?,
            sequence: parse_u16(sequence)?,
        });
        if echoes.len() > 400 {
            return Err("too many ICMP observations".to_owned());
        }
    }
    Ok(echoes)
}

#[cfg(test)]
mod tests;
