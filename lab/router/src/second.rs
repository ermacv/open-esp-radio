//! The stand's second router as an access point (README.md, "The second router").
//!
//! Its stations have a network of its own: a bridge without a port of the wire, an address server on that bridge alone, and
//! a way to one host over the box's wired address, by plain IP and without another address in its place. All of it is made
//! while the box runs, in its memory: nothing goes into its configuration, so a restart is the known state as well as
//! [`end_script`] is. The service says every [`BEAT`] that it is there; the box ends all of it by itself once that has not come for
//! [`SILENCE`].

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::time::Duration;

use oer_lab_capture::quote;
use oer_lab_records::router::RouterChannelWidth;
use oer_lab_records::second_router::{SECOND_ADDRESS, SecondState, SecondStation};
use oer_lab_station::serve::{Served, width};

use crate::ssh::{Remote, Result};

/// The bridge of the stations' network, and the mark of our rules in the box's packet filter.
const BRIDGE: &str = "oer-second";
const INTERFACE: &str = "oer-ap";
const STATE: &str = "/tmp/oer-second";
/// `hostapd` looks for others first, where it heeds them.
const UP_ATTEMPTS: u32 = 40;
const PAUSE: Duration = Duration::from_secs(1);

/// How often the service says that it is there, and after how long without a word the box ends.
pub const BEAT: Duration = Duration::from_secs(10);
pub const SILENCE: Duration = Duration::from_secs(60);

/// The network of [`SECOND_ADDRESS`].
pub fn network() -> String {
    let [a, b, c, _] = SECOND_ADDRESS.octets();
    format!("{a}.{b}.{c}.0/24")
}

/// Where the box is on the wire, and the host that asks: the one that its stations are to reach.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Ends {
    pub second: Ipv4Addr,
    pub host: Ipv4Addr,
}

/// Both ends of the way by which this very question comes.
///
/// # Errors
/// It comes by none of IPv4.
pub fn ends(second: &mut dyn Remote) -> Result<Ends> {
    let said = second.run("echo \"$SSH_CONNECTION\"\n")?;
    let mut words = said.split_whitespace();
    let (host, _, second) = (words.next(), words.next(), words.next());
    match (
        second.map(str::parse::<Ipv4Addr>),
        host.map(str::parse::<Ipv4Addr>),
    ) {
        (Some(Ok(second)), Some(Ok(host))) => Ok(Ends { second, host }),
        _ => Err("the second router is not reached by IPv4".to_owned()),
    }
}

/// The known state of the box, reached from any other: nothing of this module's is on it.
pub fn end_script() -> String {
    format!(
        "for name in hostapd dnsmasq watch; do\n\
         pid=$(cat {STATE}/$name.pid 2>/dev/null) || continue\n\
         test \"$pid\" != $$ || continue\n\
         grep -q {STATE} /proc/$pid/cmdline 2>/dev/null || continue\n\
         kill $pid\nn=0\n\
         while test -d /proc/$pid && test $n -lt 5; do n=$((n+1)); sleep 1; done\n\
         if test -d /proc/$pid; then kill -9 $pid; fi\n\
         done\n\
         ours() {{ nft -a list chain inet fw4 $1 | sed -n 's/.*comment \"{BRIDGE}\".* handle \\([0-9]*\\)$/\\1/p'; }}\n\
         for chain in input forward; do\n\
         for rule in $(ours $chain); do nft delete rule inet fw4 $chain handle $rule; done\ndone\n\
         if iw dev {INTERFACE} info >/dev/null 2>&1; then iw dev {INTERFACE} del; fi\n\
         if test -e /sys/class/net/{BRIDGE}; then ip link del {BRIDGE}; fi\n\
         rm -rf {STATE}\n\
         test ! -e /sys/class/net/{BRIDGE} && test ! -e /sys/class/net/{INTERFACE} && test ! -e {STATE} && \
         test -z \"$(ours input)$(ours forward)\"\n"
    )
}

/// What ends it where nobody says any more that he is there.
fn watch_script() -> String {
    format!(
        "while sleep 5; do\n\
         now=$(date +%s)\nlast=$(date -r {STATE}/beat +%s 2>/dev/null) || last=0\n\
         test $((now-last)) -lt {} || break\ndone\n{}",
        SILENCE.as_secs(),
        end_script()
    )
}

/// The rules by which a station reaches `host` and nobody else, and the box itself for an address and a ping alone. Each goes
/// before the last one.
fn rules(host: Ipv4Addr) -> String {
    let network = network();
    [
        ("forward", format!("iifname {BRIDGE} drop")),
        ("forward", format!("oifname {BRIDGE} drop")),
        (
            "forward",
            format!("iifname {BRIDGE} ip saddr {network} ip daddr {host} accept"),
        ),
        (
            "forward",
            format!("oifname {BRIDGE} ip saddr {host} ip daddr {network} accept"),
        ),
        ("input", format!("iifname {BRIDGE} drop")),
        ("input", format!("iifname {BRIDGE} udp dport 67 accept")),
        (
            "input",
            format!("iifname {BRIDGE} ip daddr {SECOND_ADDRESS} icmp type echo-request accept"),
        ),
        (
            "input",
            format!("iifname {BRIDGE} ct state established,related accept"),
        ),
    ]
    .map(|(chain, rule)| {
        format!("nft insert rule inet fw4 {chain} {rule} comment '\"{BRIDGE}\"'\n")
    })
    .concat()
}

/// `served` over the radio that `phy`, a line of shell, names, its stations `delay_ms` further away from `host`.
fn serve_script(served: &Served, phy: &str, host: Ipv4Addr, delay_ms: u16) -> String {
    let delay = match delay_ms {
        0 => String::new(),
        // The frames of 200 ms at this radio's highest rate.
        delay => format!(
            "modprobe sch_netem\ntc qdisc add dev {BRIDGE} root netem delay {delay}ms limit 4000\n"
        ),
    };
    let daemon = "start-stop-daemon -S -b -m";
    let [a, b, c, _] = SECOND_ADDRESS.octets();
    format!(
        "set -e\n{phy}\ntest \"$(cat /proc/sys/net/ipv4/ip_forward)\" = 1\numask 077\nmkdir {STATE}\ntouch {STATE}/beat\n\
         cat > {STATE}/hostapd.conf <<'OER_HOSTAPD'\n{file}bridge={BRIDGE}\nOER_HOSTAPD\n\
         cat > {STATE}/watch.sh <<'OER_WATCH'\n{watch}OER_WATCH\n\
         {daemon} -p {STATE}/watch.pid -x /bin/sh -- {STATE}/watch.sh\n\
         ip link add {BRIDGE} type bridge\n\
         ip addr add {SECOND_ADDRESS}/24 dev {BRIDGE}\nip link set {BRIDGE} up\n{delay}{rules}\
         iw phy \"$phy\" interface add {INTERFACE} type managed\n\
         {daemon} -p {STATE}/dnsmasq.pid -x /usr/sbin/dnsmasq -- --keep-in-foreground --conf-file=/dev/null --port=0 \
         --interface={BRIDGE} --except-interface=lo --bind-interfaces --dhcp-authoritative \
         --dhcp-range={a}.{b}.{c}.100,{a}.{b}.{c}.199,1h --dhcp-leasefile={STATE}/leases --pid-file= --user=root\n\
         {daemon} -p {STATE}/hostapd.pid -x /usr/sbin/hostapd -- {STATE}/hostapd.conf\n",
        file = served.configuration(INTERFACE),
        watch = watch_script(),
        rules = rules(host),
    )
}

/// What it says of itself: a line of its channel, once it serves by the rules of `country`.
fn state_script(country: &str) -> Result<String> {
    Ok(format!(
        "set -e\nkill -0 $(cat {STATE}/hostapd.pid)\nkill -0 $(cat {STATE}/dnsmasq.pid)\nkill -0 $(cat {STATE}/watch.pid)\n\
         test \"$(cat /sys/class/net/{INTERFACE}/operstate)\" = up\n\
         test \"$(ls /sys/class/net/{BRIDGE}/brif)\" = {INTERFACE}\n\
         iw reg get | grep -qF {}\n\
         info=$(iw dev {INTERFACE} info)\nprintf '%s\\n' \"$info\" | grep -q 'type AP$'\n\
         printf '%s\\n' \"$info\" | grep '^[[:space:]]*channel '\n",
        quote(&format!("country {country}:"))?
    ))
}

/// Serve `served`, whose rules are those of `country`, to stations that reach `host`, and give how wide it came up.
///
/// # Errors
/// It did not come up. What there is of it is to be ended.
pub fn serve(
    second: &mut dyn Remote,
    phy: &str,
    (served, country): (&Served, &str),
    (host, delay_ms): (Ipv4Addr, u16),
) -> Result<RouterChannelWidth> {
    second
        .run(&end_script())
        .map_err(|error| format!("the second router is not in its known state: {error}"))?;
    second
        .run(&serve_script(served, phy, host, delay_ms))
        .map_err(|error| format!("the second router's network was not made: {error}"))?;
    let state = state_script(country)?;
    let mut last = String::new();
    for _ in 0..UP_ATTEMPTS {
        match second.run(&state) {
            Ok(line) => return width(&line),
            Err(error) => last = error,
        }
        second.pause(PAUSE);
    }
    Err(format!(
        "the second router's access point did not come up: {last}"
    ))
}

/// Say that the service is there, and hear how wide the network is.
///
/// # Errors
/// It does not serve any more.
pub fn goes_on(second: &mut dyn Remote, country: &str) -> Result<RouterChannelWidth> {
    let script = format!("touch {STATE}/beat\n{}", state_script(country)?);
    second
        .run(&script)
        .map_err(|error| format!("the second router serves no more: {error}"))
        .and_then(|line| width(&line))
}

/// How wide the network is and what the box's driver knows of each station.
///
/// # Errors
/// It serves none, or what it says is not to be read.
pub fn state(second: &mut dyn Remote) -> Result<SecondState> {
    let said = second.run(&format!(
        "set -e\niw dev {INTERFACE} info | grep '^[[:space:]]*channel '\n\
         iw dev {INTERFACE} survey dump | grep -A9 'in use' | sed '/^Survey/,$d'\niw dev {INTERFACE} station dump\n"
    ))?;
    let (channel, rest) = said.split_once('\n').unwrap_or((&said, ""));
    let mut state = SecondState {
        width: width(channel)?,
        channel: BTreeMap::new(),
        stations: Vec::new(),
    };
    for line in rest.lines() {
        if let Some(station) = line.strip_prefix("Station ") {
            let mac = station.split_whitespace().next().unwrap_or_default();
            state.stations.push(SecondStation {
                mac: mac.to_owned(),
                says: BTreeMap::new(),
            });
        } else if let Some((name, value)) = line.split_once(':') {
            let of = match state.stations.last_mut() {
                Some(station) => &mut station.says,
                None => &mut state.channel,
            };
            of.insert(name.trim().to_owned(), value.trim().to_owned());
        }
    }
    Ok(state)
}

/// This host's way to the stations: over the box's wired address.
pub fn way_script(second: Ipv4Addr) -> String {
    format!("ip route replace {} via {second}\n", network())
}

/// This host without it.
pub fn no_way_script() -> String {
    let network = network();
    format!(
        "if test -n \"$(ip route show {network})\"; then ip route del {network}; fi\ntest -z \"$(ip route show {network})\"\n"
    )
}

#[cfg(test)]
mod tests;
