use super::*;

const KEY: &str = "a made-up key $(x)";

fn served(network: LaptopNetwork) -> Served {
    Served::new("ours", KEY, 9, network, "DE").unwrap()
}

fn ht(security: RouterSecurity, coexistence: LaptopCoexistence) -> LaptopNetwork {
    LaptopNetwork::Ht {
        width: RouterChannelWidth::Mhz40Below,
        security,
        coexistence,
        beacons: LaptopBeacons::Open,
        name: LaptopName::Unsaid,
    }
}

const PLAIN: RouterSecurity = RouterSecurity::Wpa2(ManagementProtection::Off);

fn has(file: &str, line: &str) -> bool {
    file.lines().any(|found| found == line)
}

/// Our patch's word stands in the file of that one run, and nowhere else.
#[test]
fn only_the_run_that_asks_for_it_begins_unscanned() {
    let file = |coexistence| served(ht(PLAIN, coexistence)).configuration("wlan0");
    let scan_seconds = 30;
    let ignored = file(LaptopCoexistence::Ignored);
    let heeded = file(LaptopCoexistence::Heeded { scan_seconds });
    let unscanned = file(LaptopCoexistence::HeededUnscanned { scan_seconds });
    assert!(has(&ignored, "noscan=1") && has(&ignored, "ht_coex=0"));
    for file in [&heeded, &unscanned] {
        assert!(has(file, "noscan=0") && has(file, "ht_coex=1") && has(file, "obss_interval=30"));
    }
    assert!(has(&unscanned, "oer_ht40_unscanned=1"));
    let dsss = served(LaptopNetwork::Dsss).configuration("wlan0");
    for file in [&ignored, &heeded, &dsss] {
        assert!(!file.contains("oer_ht40_unscanned"));
    }
    assert_eq!(
        unscanned.replace("oer_ht40_unscanned=1\n", ""),
        heeded,
        "they differ in that word alone"
    );
}

#[test]
fn a_network_of_802_11b_has_four_rates_and_nothing_newer() {
    let file = served(LaptopNetwork::Dsss).configuration("wlan0");
    for line in ["hw_mode=b", "supported_rates=10 20 55 110", "wmm_enabled=0"] {
        assert!(has(&file, line), "{line}");
    }
    assert!(!file.contains("ieee80211n") && !file.contains("ht_capab"));
}

const fn mixed(overriding: RsnOverriding, transition: PersonalTransition) -> RouterSecurity {
    RouterSecurity::Wpa2AndWpa3 {
        overriding,
        transition,
    }
}

#[test]
fn each_security_offers_its_own() {
    let file = |security| served(ht(security, LaptopCoexistence::Ignored)).configuration("wlan0");
    let wpa3 = file(RouterSecurity::Wpa3);
    assert!(has(&wpa3, "wpa_key_mgmt=SAE") && has(&wpa3, "ieee80211w=2"));
    let without = file(mixed(RsnOverriding::Without, PersonalTransition::Open));
    assert!(has(&without, "ieee80211w=1") && has(&without, "sae_require_mfp=1"));
    assert!(!without.contains("rsn_override"));
    let with = file(mixed(RsnOverriding::With, PersonalTransition::Open));
    assert!(with.contains("rsn_override_key_mgmt=SAE") && !with.contains("transition_disable"));
    let alone = file(mixed(RsnOverriding::Alone, PersonalTransition::Open));
    assert!(has(&alone, "wpa_key_mgmt=WPA-PSK WPA-PSK-SHA256"));
    assert!(has(&alone, "rsn_override_key_mgmt=SAE"));
    let over = file(mixed(RsnOverriding::Without, PersonalTransition::Over));
    assert_eq!(over.replace("transition_disable=0x01\n", ""), without);
    assert_ne!(over, without);
    assert!(has(&file(PLAIN), "ieee80211w=0"));
}

#[test]
fn what_would_be_another_line_is_refused_and_a_key_is_shown_nowhere() {
    let network = ht(PLAIN, LaptopCoexistence::Ignored);
    let new = |ssid: &str, key: &str, channel, country: &str| {
        Served::new(ssid, key, channel, network, country)
    };
    assert!(
        new("ours\nnoscan=1", KEY, 9, "DE").is_ok(),
        "it is written as octets"
    );
    for refused in [
        new("", KEY, 9, "DE"),
        new("ours", "a key\nnoscan=1", 9, "DE"),
        new("ours", "short", 9, "DE"),
        new("ours", KEY, 9, "de"),
        new("ours", KEY, 1, "DE"),
        new("ours", KEY, 14, "DE"),
    ] {
        let why = refused.unwrap_err();
        assert!(!why.contains("noscan"), "{why}");
    }
    assert!(!format!("{:?}", new("ours", KEY, 9, "DE").unwrap()).contains("made-up"));
    for scan_seconds in [9, 901] {
        let heeded = ht(PLAIN, LaptopCoexistence::Heeded { scan_seconds });
        assert!(Served::new("ours", KEY, 9, heeded, "DE").is_err());
    }
}

#[test]
fn a_line_of_another_interface_says_nothing_of_ours() {
    assert!(says("wlan0: AP-ENABLED ", "wlan0", "AP-ENABLED"));
    assert!(says(
        "wlan0: AP-STA-CONNECTED 02:00:00:00:00:01",
        "wlan0",
        "AP-STA-CONNECTED"
    ));
    for line in ["wlan01: AP-ENABLED", "AP-ENABLED", "wlan0: AP-DISABLED"] {
        assert!(!says(line, "wlan0", "AP-ENABLED"), "{line}");
    }
}

/// A network that protects its beacons says so to the program and has nobody's address; it needs protected management
/// frames.
#[test]
fn protected_beacons_come_with_an_address_of_nobody() {
    let of = |security, beacons, name| {
        let network = LaptopNetwork::Ht {
            width: RouterChannelWidth::Mhz20,
            security,
            coexistence: LaptopCoexistence::Ignored,
            beacons,
            name,
        };
        Served::new("ours", KEY, 9, network, "DE")
    };
    let protected = of(
        RouterSecurity::Wpa3,
        LaptopBeacons::Protected,
        LaptopName::Protected,
    )
    .unwrap();
    let file = protected.configuration("wlan0");
    assert!(has(&file, "beacon_prot=1") && has(&file, "wpa_group_rekey=30"));
    let open = of(
        RouterSecurity::Wpa3,
        LaptopBeacons::Open,
        LaptopName::Unsaid,
    )
    .unwrap();
    assert!(has(&file, "ssid_protection=1"));
    let other = open.configuration("wlan0");
    assert!(!other.contains("beacon_prot") && !other.contains("ssid_protection"));
    assert!(of(PLAIN, LaptopBeacons::Protected, LaptopName::Unsaid).is_err());
}
