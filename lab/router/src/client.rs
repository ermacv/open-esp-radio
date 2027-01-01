//! The router as the client of an access point, and the way of the wired host's traffic through its radio.
//!
//! The host sends to [`ACCESS_POINT_OVER_THE_ROUTER`], an address of the station network that no machine has: its route
//! into that network leads to the router. The router puts the access point's address in its place and its own client's
//! address in the host's place, so the access point answers to the radio. So whatever arrived had no other way than
//! the radio, the host needs no setting for it, and every port is the traffic's to choose.

use std::net::Ipv4Addr;

use oer_lab_capture::quote;
use oer_lab_records::station::ACCESS_POINT_OVER_THE_ROUTER;
use oer_lab_records::station::StationJoined;
use oer_lab_station::client::crowd::{Crowd, MOST, mark};
use oer_lab_station::client::{Place, Routing};

use crate::ssh::Result;

/// The client's interface. No stand file names it.
const INTERFACE: &str = "oersta0";
/// The directory of its files, in the router's memory.
const DIRECTORY: &str = "/tmp/oer-client";
/// The table of its rules, and the comment of those in the firewall's own.
const TABLE: &str = "oer_client";

/// Where the client is on the router, on the radio of the section `radio`.
///
/// # Errors
/// `radio` is no word of the remote shell.
pub fn place(radio: &str) -> Result<Place> {
    Ok(on(format!(
        "phy=$(iwinfo nl80211 phyname {})",
        quote(radio)?
    )))
}

fn on(phy: String) -> Place {
    Place {
        phy,
        interface: INTERFACE.to_owned(),
        directory: DIRECTORY.to_owned(),
        dhcp: "udhcpc".to_owned(),
        routing: Routing::Shared,
    }
}

/// Carry what `host` sends to [`ACCESS_POINT_OVER_THE_ROUTER`] to `access_point`, as from `client`, and the answers
/// back. `nft` takes all of it or nothing.
pub fn forward_script(host: Ipv4Addr, client: Ipv4Addr, access_point: Ipv4Addr) -> String {
    format!(
        "nft -f - <<'OER_RULES'\n\
         table inet {TABLE} {{\n\
         chain to_the_access_point {{\n\
         type nat hook prerouting priority -101;\n\
         iifname != \"{INTERFACE}\" ip saddr {host} ip daddr {ACCESS_POINT_OVER_THE_ROUTER} dnat ip to {access_point}\n\
         }}\n\
         chain as_the_client {{\n\
         type nat hook postrouting priority 101;\n\
         oifname \"{INTERFACE}\" ip saddr {host} ip daddr {access_point} snat ip to {client}\n\
         }}\n\
         }}\n\
         insert rule inet fw4 forward oifname \"{INTERFACE}\" ip saddr {host} ip daddr {access_point} accept comment \"{TABLE}\"\n\
         insert rule inet fw4 forward iifname \"{INTERFACE}\" ip saddr {access_point} ip daddr {host} ct state established accept comment \"{TABLE}\"\n\
         OER_RULES\n"
    )
}

/// The front of the names of many clients' interfaces, the directory of their files and the table of their rules.
const MANY: &str = "oermany";
const DIRECTORY_OF_MANY: &str = "/tmp/oer-clients";
const TABLE_OF_MANY: &str = "oer_clients";

/// Where many clients are on the router, on the radio of the section `radio`.
///
/// # Errors
/// `radio` is no word of the remote shell.
pub fn crowd(radio: &str) -> Result<Crowd> {
    Ok(many(format!(
        "phy=$(iwinfo nl80211 phyname {})",
        quote(radio)?
    )))
}

fn many(phy: String) -> Crowd {
    Crowd {
        place: Place {
            interface: MANY.to_owned(),
            directory: DIRECTORY_OF_MANY.to_owned(),
            ..on(phy)
        },
    }
}

/// Carry what `host` sends to the address `n` behind [`ACCESS_POINT_OVER_THE_ROUTER`] to the access point by client `n` of `joined`,
/// and the answers back. Each packet is marked, for the table of routes of its client, before its address is another (-101), and behind
/// the chains at -150: Tailscale's there gives each packet but a connection's first the mark that its connection has, which is none.
pub fn forward_many_script(host: Ipv4Addr, joined: &[StationJoined]) -> String {
    let crowd = many(String::new());
    let (mut marks, mut to, mut from) = (String::new(), String::new(), String::new());
    for (number, joined) in (0..MOST).zip(joined) {
        let over = Ipv4Addr::from_bits(
            ACCESS_POINT_OVER_THE_ROUTER
                .to_bits()
                .saturating_add(number.into()),
        );
        let (interface, mark) = (crowd.interface(number), mark(number));
        let (client, access_point) = (joined.address, joined.access_point);
        marks.push_str(&format!(
            "ip saddr {host} ip daddr {over} meta mark set {mark}\n"
        ));
        to.push_str(&format!(
            "ip saddr {host} ip daddr {over} dnat ip to {access_point}\n"
        ));
        from.push_str(&format!(
            "oifname \"{interface}\" ip saddr {host} snat ip to {client}\n"
        ));
    }
    format!(
        "nft -f - <<'OER_RULES'\n\
         table inet {TABLE_OF_MANY} {{\n\
         chain marks {{\ntype filter hook prerouting priority -140;\n{marks}}}\n\
         chain to_the_access_point {{\ntype nat hook prerouting priority -101;\n{to}}}\n\
         chain as_the_client {{\ntype nat hook postrouting priority 101;\n{from}}}\n\
         }}\n\
         insert rule inet fw4 forward oifname \"{MANY}*\" ip saddr {host} accept comment \"{TABLE_OF_MANY}\"\n\
         insert rule inet fw4 forward iifname \"{MANY}*\" ip daddr {host} ct state established accept comment \"{TABLE_OF_MANY}\"\n\
         OER_RULES\n"
    )
}

/// Take away whatever many clients left on the router.
pub fn many_leave_script() -> String {
    rules_go(TABLE_OF_MANY) + &many(String::new()).leave_script()
}

/// Take away whatever a client left on the router, one that was cut among them: its rules, then itself.
pub fn leave_script() -> String {
    rules_go(TABLE) + &on(String::new()).leave_script()
}

/// The table `table` goes, and the two rules in the firewall's own chain that have its name.
fn rules_go(table: &str) -> String {
    format!(
        "nft delete table inet {table} 2>/dev/null || true\n\
         for handle in $(nft -a list chain inet fw4 forward | sed -n 's/.* comment \"{table}\" # handle \\([0-9]*\\)$/\\1/p'); do\n\
         nft delete rule inet fw4 forward handle \"$handle\" || exit 1\ndone\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 129);
    const CLIENT: Ipv4Addr = Ipv4Addr::new(198, 51, 100, 7);
    const ACCESS_POINT: Ipv4Addr = Ipv4Addr::new(198, 51, 100, 1);

    /// The host's traffic to the one address goes by the radio, both ways, and nobody else's does.
    #[test]
    fn the_host_reaches_the_access_point_by_the_radio_alone() {
        let script = forward_script(HOST, CLIENT, ACCESS_POINT);
        let rules = script
            .lines()
            .filter(|line| line.contains("name "))
            .collect::<Vec<_>>();
        assert_eq!(rules.len(), 4, "{script}");
        for rule in rules {
            assert!(rule.contains(&HOST.to_string()), "{rule}");
            assert!(rule.contains("\"oersta0\""), "{rule}");
        }
        assert!(script.contains("ip daddr 10.231.0.2 dnat ip to 198.51.100.1\n"));
        assert!(script.contains("ip daddr 198.51.100.1 snat ip to 198.51.100.7\n"));
    }

    /// Its rules go before its interface, and by the comment that set them.
    #[test]
    fn a_client_is_taken_away_with_its_rules() {
        let script = leave_script();
        let at = |what: &str| {
            script
                .find(what)
                .unwrap_or_else(|| panic!("{what} in\n{script}"))
        };
        assert!(at("delete table inet oer_client") < at("iw dev oersta0 del"));
        assert!(at("delete rule inet fw4 forward handle") < at("iw dev oersta0 del"));
        let comment = "comment \"oer_client\"";
        assert!(script.contains(comment));
        assert_eq!(
            forward_script(HOST, CLIENT, ACCESS_POINT)
                .matches(comment)
                .count(),
            2
        );
    }

    /// Each address of the host's leads to one client, by its mark and its own interface, and nobody else's traffic does.
    #[test]
    fn the_host_reaches_the_access_point_by_each_of_many() {
        use oer_lab_records::router::RouterChannelWidth;
        let joined = (0..15)
            .map(|number| StationJoined {
                address: Ipv4Addr::new(198, 51, 100, 16 - number),
                access_point: ACCESS_POINT,
                width: RouterChannelWidth::Mhz20,
                management_protected: true,
            })
            .collect::<Vec<_>>();
        let script = forward_many_script(HOST, &joined);
        for (number, one) in (0..).zip(&joined) {
            let over = Ipv4Addr::new(10, 231, 0, 2 + number);
            let rule = |what: &str| {
                let found = script
                    .lines()
                    .filter(|line| line.contains(what))
                    .collect::<Vec<_>>();
                assert_eq!(found.len(), 1, "{what}");
                assert!(found[0].contains(&HOST.to_string()), "{found:?}");
            };
            rule(&format!("ip daddr {over} meta mark set {}", mark(number)));
            rule(&format!("ip daddr {over} dnat ip to 198.51.100.1"));
            rule(&format!(
                "\"oermany{number}\" ip saddr {HOST} snat ip to {}",
                one.address
            ));
        }
        assert!(script.contains("type filter hook prerouting priority -140;"));
        assert!(many_leave_script().starts_with("nft delete table inet oer_clients "));
        assert!(!many_leave_script().contains("oersta0"));
    }
}
