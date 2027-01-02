use super::*;

const KEY: &str = "a made-up \"key\" $(x)";

fn profile(security: StationSecurity) -> StationProfile {
    StationProfile {
        ssid: "ours".to_owned(),
        passphrase: KEY.to_owned(),
        password_identifier: None,
        channel: 13,
        security,
        address: StationAddress::Dhcp,
        power: StationPower::Awake,
        tells: StationTells::Events,
    }
}

fn place(routing: Routing) -> Place {
    Place {
        phy: "phy=phy7".to_owned(),
        interface: "sta7".to_owned(),
        directory: "/run/made-up/client".to_owned(),
        dhcp: "udhcpc".to_owned(),
        routing,
    }
}

fn has(file: &str, line: &str) -> bool {
    file.lines().any(|found| found == line)
}

/// On a network of both, a station that also offered the other way would not say which it was.
#[test]
fn a_station_joins_by_the_one_way_it_was_asked_for() {
    let file = |security| Client::new(&profile(security)).unwrap().configuration();
    let (wpa2, wpa3) = (file(StationSecurity::Wpa2), file(StationSecurity::Wpa3));
    assert!(has(&wpa3, "key_mgmt=SAE") && has(&wpa3, "ieee80211w=2"));
    let overriding = file(StationSecurity::Wpa3Overriding);
    assert_eq!(overriding, format!("rsn_overriding=2\n{wpa3}"));
    let open = file(StationSecurity::Wpa2Unprotected);
    assert!(has(&open, "key_mgmt=WPA-PSK") && has(&open, "ieee80211w=0"));
    assert!(!wpa3.contains("psk="));
    assert!(has(&wpa2, "key_mgmt=WPA-PSK WPA-PSK-SHA256") && has(&wpa2, "ieee80211w=1"));
    assert!(!wpa2.contains("SAE") && !wpa2.contains("sae_password"));
    let named = StationProfile {
        password_identifier: Some("one.of-2".to_owned()),
        ..profile(StationSecurity::Wpa3)
    };
    let named = Client::new(&named).unwrap().configuration();
    assert!(has(&named, "sae_password_id=\"one.of-2\"") && !wpa3.contains("sae_password_id"));
    for file in [wpa2, open, wpa3] {
        assert!(has(&file, "ssid=6f757273") && has(&file, "scan_freq=2472"));
        assert!(file.contains(&format!("=\"{KEY}\"\n")));
    }
}

#[test]
fn what_would_be_another_line_or_another_network_is_refused_and_a_key_is_shown_nowhere() {
    let from = StationAddress::Static {
        address: Ipv4Addr::new(198, 51, 100, 7),
        prefix: 24,
        access_point: Ipv4Addr::new(198, 51, 101, 1),
    };
    let good = profile(StationSecurity::Wpa2);
    let refused = [
        StationProfile {
            ssid: String::new(),
            ..good.clone()
        },
        StationProfile {
            passphrase: "a key\npsk=x".to_owned(),
            ..good.clone()
        },
        StationProfile {
            channel: 14,
            ..good.clone()
        },
        // It has no SAE; and the second would be another line.
        StationProfile {
            password_identifier: Some("one".to_owned()),
            ..good.clone()
        },
        StationProfile {
            password_identifier: Some("one\"\nkey_mgmt=NONE".to_owned()),
            ..profile(StationSecurity::Wpa3)
        },
        StationProfile {
            address: from,
            ..good.clone()
        },
    ];
    for profile in refused {
        assert!(
            !Client::new(&profile).unwrap_err().contains("psk"),
            "{profile:?}"
        );
    }
    let shown = format!("{good:?} {:?}", Client::new(&good).unwrap());
    assert!(!shown.contains("made-up"), "{shown}");
}

/// The wired host's own way into the same network stays as it was where the client's machine is that host.
#[test]
fn a_client_apart_leaves_the_machine_s_own_routes() {
    let (own, ap) = (
        Ipv4Addr::new(198, 51, 100, 7),
        Ipv4Addr::new(198, 51, 100, 1),
    );
    let apart = place(Routing::Apart).address_script(own, 24, ap);
    assert!(apart.contains("address add 198.51.100.7/24 dev sta7 noprefixroute\n"));
    for route in apart
        .lines()
        .filter(|line| line.starts_with("ip route") || line.starts_with("ip rule"))
    {
        assert!(route.contains("table 10232"), "{route}");
    }
    assert!(
        place(Routing::Apart)
            .leave_script()
            .contains("ip rule del table 10232")
    );
    let shared = place(Routing::Shared);
    assert!(!shared.address_script(own, 24, ap).contains("table"));
    assert!(!shared.leave_script().contains("ip rule"));
    // Whichever it is, an access point that the cable reaches is refused.
    for script in [apart, shared.address_script(own, 24, ap)] {
        assert!(
            script.contains("route get 198.51.100.1 from 198.51.100.7"),
            "{script}"
        );
        assert!(
            script.contains("\" dev sta7 \"") && script.contains("exit 6"),
            "{script}"
        );
    }
}

/// Each driver has its own default: the interface is told either way, before the program joins.
#[test]
fn a_client_sleeps_or_not_as_it_is_told() {
    for (power, word) in [(StationPower::Awake, "off"), (StationPower::Saves, "on")] {
        let client = Client::new(&StationProfile {
            power,
            ..profile(StationSecurity::Wpa2)
        });
        let script = place(Routing::Shared).start_script(&client.unwrap());
        let told = script.find(&format!("iw dev sta7 set power_save {word}\n"));
        assert!(
            told < script.find("exec wpa_supplicant") && told.is_some(),
            "{script}"
        );
    }
}

/// The program goes first, by its own end, which tells the access point; its credentials go last.
#[test]
fn a_client_is_taken_away_in_order() {
    let script = place(Routing::Apart).leave_script();
    let steps = [
        "kill -TERM",
        "kill -KILL",
        "did not end",
        "iw dev sta7 del",
        "rm -rf /run/made-up/client",
    ]
    .map(|step| {
        script
            .find(step)
            .unwrap_or_else(|| panic!("{step} in\n{script}"))
    });
    assert!(steps.is_sorted(), "{steps:?}");
}

#[test]
fn an_interface_is_read_whole_or_not_at_all() {
    let text = "\tchannel 13 (2472 MHz), width: 40 MHz, center1: 2462 MHz\n12\n34\n\tMFP:\t\tyes\n";
    let read = Look {
        width: RouterChannelWidth::Mhz40Below,
        sent: 12,
        received: 34,
        management_protected: true,
    };
    assert_eq!(look(text), Ok(read));
    let unprotected = look(&text.replace("yes", "no")).unwrap();
    assert!(!unprotected.management_protected);
    for text in [
        "",
        "12\n34\n",
        &text.replace("34", "x"),
        &text.replace("yes", "maybe"),
    ] {
        assert!(look(text).is_err(), "{text}");
    }
}

#[test]
fn a_lease_has_an_address_its_bits_and_a_server() {
    let own = Ipv4Addr::new(198, 51, 100, 7);
    let server = Ipv4Addr::new(198, 51, 100, 1);
    assert_eq!(
        lease("bound 198.51.100.7/24 198.51.100.1\n"),
        Ok((own, 24, server))
    );
    for text in [
        "",
        "bound 198.51.100.7/24 \n",
        "bound /24 198.51.100.1",
        "bound 198.51.100.7/33 198.51.100.1",
    ] {
        assert!(lease(text).is_err(), "{text}");
    }
}

/// Why it did not join is told, and neither the network nor anybody's hardware is.
#[test]
fn a_failure_names_the_refusals_and_nobody() {
    let said = [
        "sta7: CTRL-EVENT-SCAN-STARTED ",
        "sta7: CTRL-EVENT-ASSOC-REJECT bssid=02:00:00:00:00:01 status_code=1",
        "sta7: CTRL-EVENT-SSID-TEMP-DISABLED id=0 ssid=\"ours\" auth_failures=1 duration=10 reason=WRONG_KEY",
        "sta7: CTRL-EVENT-ASSOC-REJECT bssid=02:00:00:00:00:01 status_code=1",
        "sta7: CTRL-EVENT-TERMINATING ",
        "sta7: Trying to associate with 02:00:00:00:00:01",
    ]
    .map(str::to_owned);
    assert_eq!(
        refusals(&said),
        [
            "ASSOC-REJECT status_code=1",
            "SSID-TEMP-DISABLED reason=WRONG_KEY"
        ]
    );
}

/// Only who is asked for it runs at the level that names the keys, and a key is told by its identifier alone.
#[test]
fn a_client_tells_of_the_igtk_that_it_was_given_where_it_is_asked_for_it() {
    for (tells, runs) in [
        (StationTells::Events, "exec wpa_supplicant -i sta7 "),
        (StationTells::Keys, "exec wpa_supplicant -d -i sta7 "),
    ] {
        let client = Client::new(&StationProfile {
            tells,
            ..profile(StationSecurity::Wpa2)
        });
        let script = place(Routing::Shared).start_script(&client.unwrap());
        assert!(script.contains(runs), "{script}");
    }
    for (line, id) in [
        ("sta7: WPA: IGTK keyid 4 pn 000000000000", Some(4)),
        ("WPA: IGTK keyid 5 pn 010000000000", Some(5)),
        ("sta7: WPA: BIGTK keyid 6 pn 000000000000", None),
        ("sta7: WPA: Failed to configure IGTK to the driver", None),
        ("IGTK in EAPOL-Key - hexdump(len=28): [REMOVED]", None),
    ] {
        assert_eq!(igtk_of(line), id, "{line}");
    }
}
