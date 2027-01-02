use oer_lab_records::station::{StationPower, StationProfile, StationSecurity, StationTells};

use super::super::Routing;
use super::*;

fn crowd() -> Crowd {
    Crowd {
        place: Place {
            phy: "phy=phy7".to_owned(),
            interface: "many".to_owned(),
            directory: "/run/made-up/clients".to_owned(),
            dhcp: "udhcpc".to_owned(),
            routing: Routing::Shared,
        },
    }
}

fn client() -> Client {
    Client::new(&StationProfile {
        ssid: "ours".to_owned(),
        passphrase: "a made-up key".to_owned(),
        password_identifier: None,
        channel: 13,
        security: StationSecurity::Wpa2,
        address: StationAddress::Dhcp,
        power: StationPower::Awake,
        tells: StationTells::Events,
    })
    .unwrap()
}

/// Each has an interface and an address of its own, answers for its own address alone, and one program has them all.
#[test]
fn each_of_a_crowd_is_told_apart_on_the_air_and_in_the_network() {
    let script = crowd().start_script(&client(), MOST);
    let of = |what: &str| {
        script
            .lines()
            .filter(|line| line.contains(what))
            .map(str::to_owned)
            .collect::<std::collections::BTreeSet<_>>()
            .len()
    };
    assert_eq!(of(" interface add many"), usize::from(MOST));
    for setting in [
        "1 > /proc/sys/net/ipv4/conf/many",
        "2 > /proc/sys/net/ipv4/conf/many",
    ] {
        assert_eq!(of(setting), usize::from(MOST), "{setting}");
    }
    let programs = script
        .lines()
        .filter(|line| line.contains("exec wpa_supplicant"))
        .collect::<Vec<_>>();
    assert_eq!(programs.len(), 1);
    assert_eq!(programs[0].matches(" -i many").count(), usize::from(MOST));
    assert_eq!(programs[0].matches(" -N ").count(), usize::from(MOST) - 1);
}

/// What goes from a client's address, and what bears its mark, goes by its own table, and no two have one.
#[test]
fn each_of_a_crowd_has_its_own_way() {
    let (own, by) = (
        Ipv4Addr::new(198, 51, 100, 7),
        Ipv4Addr::new(198, 51, 100, 1),
    );
    let script = crowd().address_script(3, own, 24, by);
    let table = format!("table {}", mark(3));
    for rule in ["from 198.51.100.7 ", &format!("fwmark {} ", mark(3))] {
        let found = script.lines().find(|line| line.contains(rule)).unwrap();
        assert!(found.contains(&table), "{found}");
    }
    assert!(script.contains("198.51.100.0/24 dev many3 src 198.51.100.7"));
    let marks = (0..MOST)
        .map(mark)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(marks.len(), usize::from(MOST));
    // The table of a client alone is another's, and the router's `ip` takes none above 1 023.
    assert!(!marks.contains(&10_232) && marks.iter().all(|mark| *mark < 1_024));
}

/// Whatever was cut is taken away, how many there were or not: the program first, the files with the passphrase last.
#[test]
fn a_crowd_is_taken_away_in_order() {
    let script = crowd().leave_script();
    let at = |what: &str| {
        script
            .find(what)
            .unwrap_or_else(|| panic!("{what} in\n{script}"))
    };
    assert!(at("did not end") < at("iw dev many0 del"));
    for number in 0..MOST {
        let goes = at(&format!("iw dev many{number} del"));
        let rule = at(&format!("ip rule del table {}", mark(number)));
        assert!(goes < rule && rule < at("rm -rf /run/made-up/clients"));
    }
    assert_eq!(crowd().one_leaves_script(4), "ip link set many4 down\n");
}

#[test]
fn the_joins_of_each_are_counted_apart() {
    let mut joins = BTreeMap::new();
    for line in [
        "many0: CTRL-EVENT-CONNECTED - Connection to 02:00:00:00:00:01 completed",
        "many10: CTRL-EVENT-CONNECTED - Connection to 02:00:00:00:00:01 completed",
        "many0: CTRL-EVENT-DISCONNECTED bssid=02:00:00:00:00:01 reason=6",
        "many0: CTRL-EVENT-CONNECTED - Connection to 02:00:00:00:00:01 completed",
    ] {
        joined_by(&mut joins, line);
    }
    let told = joins.into_iter().collect::<Vec<_>>();
    assert_eq!(told, [("many0".to_owned(), 2), ("many10".to_owned(), 1)]);
}
