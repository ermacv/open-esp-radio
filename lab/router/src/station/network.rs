//! The dedicated station BSS network. All non-station network sections are fingerprinted
//! before and after applying it; no LAN address, port or route is rewritten.
//! Forwarding is rejected both ways, except UDP and TCP between the station
//! network and one host address when a run asks for it (its load generator or
//! a scenario's TCP peer). The network's DHCP server can be stopped and
//! served again while the network stays applied ([`serve_dhcp`]).

use oer_lab_capture::quote;

use crate::ssh::{Remote, Result};
use std::{net::Ipv4Addr, time::Duration};

pub const NAME: &str = "oer_station";
pub const BRIDGE: &str = "br-oer-station";
pub const GATEWAY: Ipv4Addr = Ipv4Addr::new(10, 231, 0, 1);
pub const LEASE_FILE: &str = "/tmp/oer-station.leases";

#[derive(Clone, Debug, Eq, PartialEq)]
struct Setting {
    path: String,
    value: String,
    list: bool,
}

fn settings(host: Option<Ipv4Addr>) -> Vec<Setting> {
    let scalar = [
        ("network.oer_station_device", "device"),
        ("network.oer_station_device.name", BRIDGE),
        ("network.oer_station_device.type", "bridge"),
        ("network.oer_station_device.bridge_empty", "1"),
        ("network.oer_station_device.ipv6", "0"),
        ("network.oer_station", "interface"),
        ("network.oer_station.device", BRIDGE),
        ("network.oer_station.proto", "static"),
        ("network.oer_station.ipaddr", "10.231.0.1"),
        ("network.oer_station.netmask", "255.255.255.0"),
        ("network.oer_station.delegate", "0"),
        ("network.oer_station.defaultroute", "0"),
        ("dhcp.oer_station_dns", "dnsmasq"),
        ("dhcp.oer_station_dns.port", "0"),
        ("dhcp.oer_station_dns.nonwildcard", "1"),
        ("dhcp.oer_station_dns.localuse", "0"),
        ("dhcp.oer_station_dns.noresolv", "1"),
        ("dhcp.oer_station_dns.nohosts", "1"),
        ("dhcp.oer_station_dns.readethers", "0"),
        ("dhcp.oer_station_dns.authoritative", "1"),
        ("dhcp.oer_station_dns.leasefile", LEASE_FILE),
        ("dhcp.oer_station", "dhcp"),
        ("dhcp.oer_station.interface", NAME),
        ("dhcp.oer_station.instance", "oer_station_dns"),
        ("dhcp.oer_station.start", "100"),
        ("dhcp.oer_station.limit", "100"),
        ("dhcp.oer_station.leasetime", "15m"),
        ("dhcp.oer_station.force", "1"),
        ("dhcp.oer_station.ignore", "0"),
        ("dhcp.oer_station.ra", "disabled"),
        ("dhcp.oer_station.dhcpv6", "disabled"),
        ("dhcp.oer_station.ndp", "disabled"),
        ("firewall.oer_station", "zone"),
        ("firewall.oer_station.name", NAME),
        ("firewall.oer_station.input", "REJECT"),
        ("firewall.oer_station.output", "ACCEPT"),
        ("firewall.oer_station.forward", "REJECT"),
        ("firewall.oer_station.masq", "0"),
        ("firewall.oer_station.masq6", "0"),
        ("firewall.oer_station_dhcp", "rule"),
        ("firewall.oer_station_dhcp.name", "oer-station-dhcp"),
        ("firewall.oer_station_dhcp.src", NAME),
        ("firewall.oer_station_dhcp.proto", "udp"),
        ("firewall.oer_station_dhcp.src_port", "68"),
        ("firewall.oer_station_dhcp.dest_port", "67"),
        ("firewall.oer_station_dhcp.family", "ipv4"),
        ("firewall.oer_station_dhcp.target", "ACCEPT"),
        ("firewall.oer_station_ping", "rule"),
        ("firewall.oer_station_ping.name", "oer-station-ping"),
        ("firewall.oer_station_ping.src", NAME),
        ("firewall.oer_station_ping.proto", "icmp"),
        ("firewall.oer_station_ping.icmp_type", "echo-request"),
        ("firewall.oer_station_ping.dest_ip", "10.231.0.1"),
        ("firewall.oer_station_ping.family", "ipv4"),
        ("firewall.oer_station_ping.target", "ACCEPT"),
        ("firewall.oer_station_out", "rule"),
        (
            "firewall.oer_station_out.name",
            "oer-station-no-forward-out",
        ),
        ("firewall.oer_station_out.src", NAME),
        ("firewall.oer_station_out.dest", "*"),
        ("firewall.oer_station_out.proto", "all"),
        ("firewall.oer_station_out.target", "REJECT"),
        ("firewall.oer_station_in", "rule"),
        ("firewall.oer_station_in.name", "oer-station-no-forward-in"),
        ("firewall.oer_station_in.src", "*"),
        ("firewall.oer_station_in.dest", NAME),
        ("firewall.oer_station_in.proto", "all"),
        ("firewall.oer_station_in.target", "REJECT"),
    ];
    let mut values = scalar
        .into_iter()
        .map(|(path, value)| Setting {
            path: path.into(),
            value: value.into(),
            list: false,
        })
        .collect::<Vec<_>>();
    for (path, value) in [
        ("dhcp.oer_station_dns.interface", NAME),
        ("dhcp.oer_station_dns.notinterface", "loopback"),
        ("dhcp.oer_station.dhcp_option", "3,10.231.0.1"),
        ("dhcp.oer_station.dhcp_option", "6"),
        ("firewall.oer_station.network", NAME),
        ("firewall.oer_station.device", BRIDGE),
    ] {
        values.push(Setting {
            path: path.into(),
            value: value.into(),
            list: true,
        });
    }
    if let Some(host) = host {
        let host = host.to_string();
        // Both sit in the chains the rejecting rules sit in (`src` `*`
        // forwards in `forward`, `src` station in `forward_oer_station`),
        // reordered before them.
        for (path, value) in [
            ("firewall.oer_station_host_in", "rule"),
            ("firewall.oer_station_host_in.name", "oer-station-host-in"),
            ("firewall.oer_station_host_in.src", "*"),
            ("firewall.oer_station_host_in.src_ip", host.as_str()),
            ("firewall.oer_station_host_in.dest", NAME),
            ("firewall.oer_station_host_in.proto", "tcp udp icmp"),
            ("firewall.oer_station_host_in.family", "ipv4"),
            ("firewall.oer_station_host_in.target", "ACCEPT"),
            ("firewall.oer_station_host_out", "rule"),
            ("firewall.oer_station_host_out.name", "oer-station-host-out"),
            ("firewall.oer_station_host_out.src", NAME),
            ("firewall.oer_station_host_out.dest", "*"),
            ("firewall.oer_station_host_out.dest_ip", host.as_str()),
            ("firewall.oer_station_host_out.proto", "tcp udp icmp"),
            ("firewall.oer_station_host_out.family", "ipv4"),
            ("firewall.oer_station_host_out.target", "ACCEPT"),
        ] {
            values.push(Setting {
                path: path.into(),
                value: value.into(),
                list: false,
            });
        }
    }
    values
}

const SECTIONS: &[&str] = &[
    "network.oer_station_device",
    "network.oer_station",
    "dhcp.oer_station_dns",
    "dhcp.oer_station",
    "firewall.oer_station",
    "firewall.oer_station_dhcp",
    "firewall.oer_station_ping",
    "firewall.oer_station_out",
    "firewall.oer_station_in",
    "firewall.oer_station_host_in",
    "firewall.oer_station_host_out",
];

/// The station network, forwarding UDP, TCP and ICMP to and from `host` when given.
pub fn render(host: Option<Ipv4Addr>) -> Result<String> {
    let mut script = String::from("set -e\n");
    for section in SECTIONS {
        script.push_str(&format!("uci delete {} || :\n", quote(section)?));
    }
    for value in settings(host) {
        script.push_str(&format!(
            "uci {} {}\n",
            if value.list { "add_list" } else { "set" },
            quote(&format!("{}={}", value.path, value.value))?
        ));
    }
    script.push_str(
        "uci reorder firewall.oer_station_out=0\nuci reorder firewall.oer_station_in=0\n",
    );
    if host.is_some() {
        script.push_str(
            "uci reorder firewall.oer_station_host_out=0\n\
             uci reorder firewall.oer_station_host_in=0\n",
        );
    }
    script.push_str(&forget_script());
    script.push_str(
        "fw4 check >/dev/null\n\
        uci commit firewall\n/etc/init.d/firewall reload >/dev/null\n\
        uci commit network\nuci commit dhcp\nubus call network reload >/dev/null\n\
        ifup oer_station\n",
    );
    Ok(script)
}

pub fn check_routes(text: &str) -> Result<()> {
    if text.len() > 64 * 1024 {
        return Err("oversized router route observation".into());
    }
    for route in text.lines() {
        if route == "default" {
            continue;
        }
        let (address, prefix) = route.split_once('/').unwrap_or((route, "32"));
        let address: Ipv4Addr = address
            .parse()
            .map_err(|_| "invalid router route observation")?;
        let prefix: u32 = prefix.parse().map_err(|_| "invalid router route prefix")?;
        if prefix > 32 {
            return Err("invalid router route prefix".into());
        }
        if prefix == 0 {
            continue;
        }
        let mask = u32::MAX
            .checked_shl(32 - prefix.min(24))
            .ok_or("invalid subnet mask")?;
        if u32::from(address) & mask == u32::from(GATEWAY) & mask {
            return Err("station subnet overlaps an existing non-station route".into());
        }
    }
    Ok(())
}

fn fingerprint(remote: &mut dyn Remote) -> Result<String> {
    let value = remote.run("set -e\nconfig=$(uci show network)\nprintf '%s\\n' \"$config\" | awk '$0 !~ /^network\\.oer_station(_device)?[.=]/' | sha256sum | cut -d ' ' -f 1")?;
    let value = value.trim();
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid non-station network fingerprint".into());
    }
    Ok(value.into())
}

/// Read-only preflight. Returns the fingerprint of every non-station network section.
pub fn prepare(remote: &mut dyn Remote) -> Result<String> {
    let changes = remote.run("set -e\nfor package in network dhcp firewall; do changes=$(uci changes \"$package\"); printf '%s\\n' \"$changes\" | sed 's/=.*//'; done")?;
    if !changes.trim().is_empty() {
        return Err("staged network, DHCP or firewall changes refuse station".into());
    }
    let routes = remote.run(&format!("set -e\ncommand -v fw4 >/dev/null\nnft list table inet fw4 >/dev/null\ntest -x /etc/init.d/dnsmasq\nroutes=$(ip -4 route show table all)\nprintf '%s\\n' \"$routes\" | awk -v own_bridge={} '{{own=0; for(i=1;i<NF;i++) if($i==\"dev\" && $(i+1)==own_bridge) own=1; if(!own && NF) {{ if($1 ~ /^(local|broadcast|unreachable|blackhole|prohibit|throw)$/) print $2; else print $1 }} }}'", quote(BRIDGE)?))?;
    check_routes(&routes)?;
    fingerprint(remote)
}

fn verify_script(
    (interface, beside): (&str, Option<&str>),
    host: Option<Ipv4Addr>,
) -> Result<String> {
    let mut script = String::from("set -e\n");
    // Check each scalar and list as committed, not only the rendered script.
    let mut expected = std::collections::BTreeMap::<String, String>::new();
    for value in settings(host) {
        if value.list {
            let entry = expected.entry(value.path).or_default();
            if !entry.is_empty() {
                entry.push(' ');
            }
            entry.push_str(&value.value);
        } else {
            expected.insert(value.path, value.value);
        }
    }
    for (path, value) in expected {
        script.push_str(&format!(
            "test \"$(uci get {})\" = {}\n",
            quote(&path)?,
            quote(&value)?
        ));
    }
    // Its ports and no other, in the order of `ls`.
    let mut ports = Vec::from_iter([interface].into_iter().chain(beside));
    ports.sort_unstable();
    script.push_str(&format!(
        "test \"$(readlink -f /sys/class/net/{}/master)\" = /sys/devices/virtual/net/{}\n\
         test \"$(ls /sys/class/net/{}/brif)\" = {}\n\
         test \"$(ip -4 -o addr show dev {} | awk '{{print $4}}')\" = 10.231.0.1/24\n\
         nft list chain inet fw4 forward_oer_station | grep -qF oer-station-no-forward-out\n\
         nft list chain inet fw4 forward | grep -qF oer-station-no-forward-in\n",
        quote(interface)?,
        BRIDGE,
        BRIDGE,
        quote(&ports.join("\n"))?,
        BRIDGE
    ));
    if host.is_some() {
        script.push_str(
            "nft list chain inet fw4 forward_oer_station | grep -qF oer-station-host-out\n\
             nft list chain inet fw4 forward | grep -qF oer-station-host-in\n",
        );
    }
    script.push_str("printf 'verified\\n'\n");
    Ok(script)
}

/// Verify the applied network of the access point `interface`, and of the one `beside` it where there is one, the forwarding
/// for `host` included. It
/// checks the network as [`render`] made it, its DHCP server serving: a
/// network whose DHCP [`serve_dhcp`] stopped fails it.
pub fn verify(
    remote: &mut dyn Remote,
    interfaces: (&str, Option<&str>),
    before: &str,
    host: Option<Ipv4Addr>,
) -> Result<()> {
    // fw4 resolves the source-zone device set again now that netifd has
    // created the bridge. The initial reload precedes station activation.
    remote
        .run("/etc/init.d/firewall reload >/dev/null")
        .map_err(|_| "cannot reload firewall for the active station device")?;
    let script = verify_script(interfaces, host)?;
    let mut verified = false;
    for attempt in 0..10 {
        if remote
            .run(&script)
            .is_ok_and(|output| output.trim() == "verified")
        {
            verified = true;
            break;
        }
        if attempt < 9 {
            remote.pause(Duration::from_secs(1));
        }
    }
    if !verified {
        return Err("station isolated network runtime verification failed".into());
    }
    if fingerprint(remote)? != before {
        return Err("non-station network configuration changed".into());
    }
    // DHCP starts only once the AP belongs to its addressed bridge.
    remote
        .run("/etc/init.d/dnsmasq reload >/dev/null")
        .map_err(|_| "cannot reload station DHCP service")?;
    let ready = format!(
        "set -e\ntest -r {}\ntest \"$(ubus call service list '{{\"name\":\"dnsmasq\"}}' | jsonfilter -e '@.dnsmasq.instances.oer_station_dns.running')\" = true\nprintf 'ready\\n'",
        quote(LEASE_FILE)?
    );
    for attempt in 0..10 {
        if remote
            .run(&ready)
            .is_ok_and(|output| output.trim() == "ready")
        {
            return Ok(());
        }
        if attempt < 9 {
            remote.pause(Duration::from_secs(1));
        }
    }
    Err("station DHCP instance did not become ready".into())
}

fn dhcp_script(serve: bool) -> Result<String> {
    let ignore = if serve { "0" } else { "1" };
    Ok(format!(
        "set -e\n\
         if [ \"$(uci -q get dhcp.oer_station || :)\" != dhcp ]; then printf 'absent\\n'; exit 0; fi\n\
         if [ -n \"$(uci changes dhcp)\" ]; then printf 'staged\\n'; exit 0; fi\n\
         uci set {}\n\
         uci commit dhcp\n\
         /etc/init.d/dnsmasq reload >/dev/null\n\
         printf 'ignore=%s\\n' \"$(uci get dhcp.oer_station.ignore)\"\n",
        quote(&format!("dhcp.oer_station.ignore={ignore}"))?
    ))
}

/// Have the applied station network's DHCP server serve (`serve`) or stop
/// answering, and read back that it does. Refused when no station profile
/// applied the network, or when the router has staged DHCP changes, which
/// the commit would take along. A later station profile renders the
/// network again, serving. Returns whether it serves.
pub fn serve_dhcp(remote: &mut dyn Remote, serve: bool) -> Result<bool> {
    let answer = remote
        .run(&dhcp_script(serve)?)
        .map_err(|error| format!("switching the station DHCP server: {error}"))?;
    match answer.trim() {
        "absent" => Err("the station network is not applied: apply a station profile first".into()),
        "staged" => Err("staged DHCP changes refuse switching the station DHCP server".into()),
        "ignore=0" if serve => Ok(true),
        "ignore=1" if !serve => Ok(false),
        _ => Err("the station DHCP server did not take the asked state".into()),
    }
}

/// The table of the rules that drop what goes to a station and from it.
const UNREACHED: &str = "oer_station_unreached";
/// The longest that a station may be unreached.
const LONGEST: Duration = Duration::from_secs(120);

fn forget_script() -> String {
    format!("nft delete table inet {UNREACHED} 2>/dev/null || :\n")
}

fn unreach_script(address: Ipv4Addr, lasts: Duration) -> String {
    let seconds = lasts.as_secs();
    // The address leaves the set by the kernel's own time: nobody has to come back for it.
    format!(
        "set -e\n{}\
         nft -f - <<'OER_RULES'\n\
         table inet {UNREACHED} {{\n\
         set station {{\n\
         type ipv4_addr\n\
         flags timeout\n\
         elements = {{ {address} timeout {seconds}s }}\n\
         }}\n\
         chain drops {{\n\
         type filter hook forward priority -1; policy accept;\n\
         ip saddr @station drop\n\
         ip daddr @station drop\n\
         }}\n\
         }}\n\
         OER_RULES\n\
         nft list set inet {UNREACHED} station | grep -qF '{address} timeout'\n\
         printf 'unreached\\n'\n",
        forget_script()
    )
}

fn reach_script() -> String {
    format!(
        "{}if nft list table inet {UNREACHED} >/dev/null 2>&1; then printf 'left\\n'; else printf 'reached\\n'; fi\n",
        forget_script()
    )
}

/// Drop without a word what the router would carry to the station at `address` and from it, for `lasts` from now. The
/// rules are a table of their own, and the address leaves it by the router's own time, whatever becomes of the one who
/// asked; the table, empty then, goes with [`reach`] or the next profile.
pub fn unreach(remote: &mut dyn Remote, address: Ipv4Addr, lasts: Duration) -> Result<()> {
    let [a, b, c, host] = address.octets();
    if [a, b, c] != [10, 231, 0] || !(2..255).contains(&host) {
        return Err("no address of a station of the network".into());
    }
    if lasts.is_zero() || lasts > LONGEST {
        return Err("a station is unreached for two minutes at the most".into());
    }
    match remote.run(&unreach_script(address, lasts))?.trim() {
        "unreached" => Ok(()),
        _ => Err("the station is reached yet".into()),
    }
}

/// Take away what [`unreach`] left, and read back that the router has nothing of it.
pub fn reach(remote: &mut dyn Remote) -> Result<()> {
    match remote.run(&reach_script())?.trim() {
        "reached" => Ok(()),
        _ => Err("the rules that drop what is a station's are left".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rendered_network_is_dedicated_and_exposes_only_dhcp_and_gateway_echo() {
        let script = render(None).unwrap();
        assert!(script.contains("network.oer_station_device.type=bridge"));
        assert!(!script.contains(".ports="));
        assert!(script.contains("network.oer_station.ipaddr=10.231.0.1"));
        assert!(script.contains("dhcp.oer_station.instance=oer_station_dns"));
        assert!(script.contains("dhcp.oer_station_dns.port=0"));
        assert!(script.contains("dhcp.oer_station_dns.leasefile=/tmp/oer-station.leases"));
        assert!(script.contains("dhcp.oer_station.dhcp_option=3,10.231.0.1"));
        assert!(script.contains("firewall.oer_station.forward=REJECT"));
        assert!(script.contains("firewall.oer_station.masq=0"));
        assert!(script.contains("firewall.oer_station_ping.dest_ip=10.231.0.1"));
        assert!(!script.contains("forwarding"));
        assert!(!script.contains("network.lan"));
        assert!(!script.contains("network.wan"));
        assert!(script.find("firewall reload").unwrap() < script.find("network reload").unwrap());
        assert!(!script.contains("network restart"));
        assert!(!script.contains("oer-station-host"));
        for setting in settings(Some(Ipv4Addr::new(192, 168, 178, 129))) {
            assert!(SECTIONS.iter().any(|section| setting.path == *section
                || setting.path.starts_with(&format!("{section}."))));
        }
    }
    #[test]
    fn subnet_rejects_intersections_but_not_the_default_route() {
        check_routes("default\n192.168.178.0/24\n192.168.178.2\n10.232.0.0/16").unwrap();
        for text in [
            "10.231.0.0/24",
            "10.231.0.100/32",
            "10.0.0.0/8",
            "garbage",
            "10.231.1.0/33",
        ] {
            assert!(check_routes(text).is_err());
        }
        check_routes("10.231.1.0/24").unwrap();
    }
    #[test]
    fn runtime_verification_quotes_the_interface_and_checks_isolation() {
        let script = verify_script(("made-up'interface", None), None).unwrap();
        assert!(script.contains(&quote("made-up'interface").unwrap()));
        assert!(script.contains("forward_oer_station | grep -qF oer-station-no-forward-out"));
        assert!(script.contains("fw4 forward | grep -qF oer-station-no-forward-in"));
        assert!(!script.contains("oer-station-host"));
    }

    #[test]
    fn a_host_gets_udp_and_tcp_forwarding_both_ways_ahead_of_the_rejections() {
        let host = Ipv4Addr::new(192, 168, 178, 129);
        let script = render(Some(host)).unwrap();
        for line in [
            "firewall.oer_station_host_in.src_ip=192.168.178.129",
            "firewall.oer_station_host_in.dest=oer_station",
            "firewall.oer_station_host_out.dest_ip=192.168.178.129",
            "firewall.oer_station_host_out.src=oer_station",
        ] {
            assert!(script.contains(line), "{line}");
        }
        assert!(script.contains("'firewall.oer_station_host_in.proto=tcp udp icmp'"));
        assert!(script.contains("'firewall.oer_station_host_out.proto=tcp udp icmp'"));
        // Reordered to the front after the rejections were.
        assert!(
            script.find("reorder firewall.oer_station_in=0").unwrap()
                < script
                    .find("reorder firewall.oer_station_host_in=0")
                    .unwrap()
        );
        let verify = verify_script(("phy0-ap0", Some("oer-told")), Some(host)).unwrap();
        // The bridge has the two networks of a set, and nothing else.
        assert!(
            verify.contains("/brif)\" = 'oer-told\nphy0-ap0'\n"),
            "{verify}"
        );
        assert!(verify.contains("grep -qF oer-station-host-out"));
        assert!(verify.contains("uci get firewall.oer_station_host_in.src_ip"));
        assert!(verify.contains("= 'tcp udp icmp'"));
    }

    struct Fake {
        replies: std::collections::VecDeque<String>,
        scripts: Vec<String>,
    }
    impl Remote for Fake {
        fn run(&mut self, script: &str) -> Result<String> {
            self.scripts.push(script.into());
            self.replies
                .pop_front()
                .ok_or("unexpected observation".into())
        }
        fn pause(&mut self, _: Duration) {
            panic!("this fixture must not wait");
        }
    }
    #[test]
    fn preflight_refuses_uncommitted_work_and_only_excludes_the_dedicated_bridge_routes() {
        let hash = "a".repeat(64);
        let mut remote = Fake {
            replies: [
                "".into(),
                "default\n192.168.178.0/24\n".into(),
                hash.clone(),
            ]
            .into(),
            scripts: vec![],
        };
        assert_eq!(prepare(&mut remote).unwrap(), hash);
        assert!(
            remote
                .scripts
                .iter()
                .any(|s| s.contains("$(i+1)==own_bridge"))
        );
        let mut remote = Fake {
            replies: ["network.someone_else\n".into()].into(),
            scripts: vec![],
        };
        assert!(prepare(&mut remote).is_err());
        assert_eq!(remote.scripts.len(), 1);
    }
    #[test]
    fn runtime_requires_unchanged_non_station_network_and_starts_dhcp_after_bridge_checks() {
        let hash = "a".repeat(64);
        let mut remote = Fake {
            replies: [
                "".into(),
                "verified\n".into(),
                hash.clone(),
                "".into(),
                "ready\n".into(),
            ]
            .into(),
            scripts: vec![],
        };
        verify(&mut remote, ("made-up-interface", None), &hash, None).unwrap();
        assert!(remote.scripts.first().unwrap().contains("firewall reload"));
        assert!(remote.scripts.iter().any(|s| s.contains("/master")));
        assert!(
            remote
                .scripts
                .iter()
                .position(|s| s.contains("sha256sum"))
                .unwrap()
                < remote
                    .scripts
                    .iter()
                    .position(|s| s.contains("dnsmasq reload"))
                    .unwrap()
        );
        let mut remote = Fake {
            replies: ["".into(), "verified\n".into(), "b".repeat(64)].into(),
            scripts: vec![],
        };
        assert!(verify(&mut remote, ("made-up-interface", None), &hash, None).is_err());
        assert!(!remote.scripts.iter().any(|s| s.contains("dnsmasq reload")));
    }

    #[test]
    fn the_dhcp_server_stops_and_serves_again_and_reads_back_its_state() {
        for (serve, reply, ignore) in [(false, "ignore=1\n", "1"), (true, "ignore=0\n", "0")] {
            let mut remote = Fake {
                replies: [reply.into()].into(),
                scripts: vec![],
            };
            assert_eq!(serve_dhcp(&mut remote, serve).unwrap(), serve);
            let [script] = remote.scripts.as_slice() else {
                panic!("one script");
            };
            assert!(script.contains(&format!("uci set 'dhcp.oer_station.ignore={ignore}'")));
            assert!(
                script.find("uci commit dhcp").unwrap()
                    < script.find("/etc/init.d/dnsmasq reload").unwrap()
            );
            assert!(script.contains("uci get dhcp.oer_station.ignore"));
        }
    }

    #[test]
    fn a_station_is_unreached_for_its_time_and_by_its_address_alone() {
        let answered = |reply: &str| Fake {
            replies: [reply.into()].into(),
            scripts: vec![],
        };
        let station = Ipv4Addr::new(10, 231, 0, 100);
        let lasts = Duration::from_secs(35);
        let mut remote = answered("unreached\n");
        unreach(&mut remote, station, lasts).unwrap();
        let [script] = remote.scripts.as_slice() else {
            panic!("one script");
        };
        assert!(script.contains("elements = { 10.231.0.100 timeout 35s }"));
        // None of the router's own chains is touched, and a second one replaces the first.
        assert!(!script.contains("fw4"));
        assert!(script.find("nft delete table").unwrap() < script.find("nft -f -").unwrap());
        assert!(unreach(&mut answered(""), station, lasts).is_err());
        for (address, lasts) in [
            (Ipv4Addr::new(10, 231, 0, 1), lasts),
            (Ipv4Addr::new(192, 168, 1, 100), lasts),
            (station, Duration::ZERO),
            (station, Duration::from_secs(121)),
        ] {
            let mut remote = answered("unreached\n");
            assert!(unreach(&mut remote, address, lasts).is_err());
            assert!(remote.scripts.is_empty(), "nothing goes to the router");
        }
        reach(&mut answered("reached\n")).unwrap();
        for reply in ["left\n", ""] {
            assert!(reach(&mut answered(reply)).is_err(), "{reply:?}");
        }
        assert!(render(None).unwrap().contains(&forget_script()));
    }

    #[test]
    fn the_dhcp_switch_refuses_an_absent_network_staged_changes_and_a_mismatch() {
        for reply in ["absent\n", "staged\n", "ignore=0\n", ""] {
            let mut remote = Fake {
                replies: [reply.into()].into(),
                scripts: vec![],
            };
            assert!(serve_dhcp(&mut remote, false).is_err(), "{reply:?}");
        }
    }
}
