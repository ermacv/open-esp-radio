use super::*;
use oer_lab_records::laptop::{LaptopBeacons, LaptopCoexistence, LaptopName, LaptopNetwork};
use oer_lab_records::router::{ManagementProtection, RouterSecurity};

const HOST: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 7);

fn served() -> Served {
    let network = LaptopNetwork::Ht {
        width: RouterChannelWidth::Mhz40Below,
        security: RouterSecurity::Wpa2(ManagementProtection::Offered),
        coexistence: LaptopCoexistence::Heeded { scan_seconds: 10 },
        beacons: LaptopBeacons::Open,
        name: LaptopName::Unsaid,
    };
    Served::new("ours", "a made-up key $(x)", 13, network, "DE").unwrap()
}

/// A box that answers by the first line of a script, and keeps every script.
struct Second {
    /// How often it is not up yet as it is asked.
    late: u32,
    scripts: Vec<String>,
    waited: Duration,
}

impl Remote for Second {
    fn run(&mut self, script: &str) -> Result<String> {
        self.scripts.push(script.to_owned());
        if !script.contains("iw reg get") {
            return Ok(String::new());
        }
        if self.late > 0 {
            self.late -= 1;
            return Err("it looks for others".to_owned());
        }
        Ok("\tchannel 13 (2472 MHz), width: 40 MHz, center1: 2462 MHz\n".to_owned())
    }

    fn pause(&mut self, duration: Duration) {
        self.waited += duration;
    }
}

fn second(late: u32) -> Second {
    Second {
        late,
        scripts: Vec::new(),
        waited: Duration::ZERO,
    }
}

/// It is brought into its known state first, whatever a run that was cut left there; then the network is made; and it is
/// asked until it serves, for a bounded time.
#[test]
fn a_network_comes_up_from_the_known_state_and_within_a_time() {
    let mut box_ = second(3);
    let width = serve(&mut box_, "phy=phy7", (&served(), "DE"), (HOST, 0)).unwrap();
    assert_eq!(width, RouterChannelWidth::Mhz40Below);
    assert_eq!(box_.scripts[0], end_script());
    assert!(box_.scripts[1].contains("phy=phy7\n"));
    assert_eq!(box_.scripts.len(), 2 + 4);
    let mut never = second(u32::MAX);
    let error = serve(&mut never, "phy=phy7", (&served(), "DE"), (HOST, 0)).unwrap_err();
    assert!(error.contains("it looks for others"), "{error}");
    assert!(never.waited <= Duration::from_secs(60));
}

/// Nothing goes into the configuration of the box, and it keeps its files, the passphrase among them, to itself
/// in its memory.
#[test]
fn nothing_is_written_that_a_restart_keeps() {
    let serve = serve_script(&served(), "phy=phy7", HOST, 20);
    for script in [&serve, &end_script()] {
        for word in ["uci", "/etc/", "wifi ", "commit"] {
            assert!(!script.contains(word), "{word}: {script}");
        }
    }
    let (before, _) = serve.split_once("cat >").unwrap();
    assert!(before.contains("umask 077\n"));
    assert!(serve.contains("wpa_passphrase=a made-up key $(x)\n"));
}

/// What its stations send goes on later by what was asked for, and at once where nothing was.
#[test]
fn a_longer_way_is_asked_for() {
    let of = |delay_ms| serve_script(&served(), "phy=phy7", HOST, delay_ms);
    assert!(of(20).contains("netem delay 20ms"));
    assert!(!of(0).contains("netem"));
}

/// The stations' network has no port of the wire, and no address of its own takes another's place: a station reaches the one
/// host, and what is not said before is dropped, which stands behind.
#[test]
fn the_stations_network_stays_off_the_wire() {
    let serve = serve_script(&served(), "phy=phy7", HOST, 0);
    for word in ["br-lan", "vlan", "master", "masquerade", "snat", "dnat"] {
        assert!(!serve.contains(word), "{word}");
    }
    let rules = rules(HOST);
    for chain in ["forward", "input"] {
        let of: Vec<_> = rules
            .lines()
            .filter(|rule| rule.contains(&format!("fw4 {chain} ")))
            .collect();
        let last_drop = of.iter().rposition(|rule| rule.contains(" drop ")).unwrap();
        // Each is put before those that are there.
        assert!(
            of[last_drop + 1..]
                .iter()
                .all(|rule| rule.contains(" accept "))
        );
        assert!(of[..=last_drop].iter().all(|rule| rule.contains(" drop ")));
    }
    assert_eq!(rules.matches(&HOST.to_string()).count(), 2);
}

/// The host that asks and the box are the two ends of the connection that asks.
#[test]
fn the_ends_are_those_of_the_connection() {
    struct Says(&'static str);
    impl Remote for Says {
        fn run(&mut self, _: &str) -> Result<String> {
            Ok(self.0.to_owned())
        }
    }
    let of = |said| ends(&mut Says(said));
    let second = Ipv4Addr::new(192, 0, 2, 3);
    assert_eq!(
        of("192.0.2.7 50000 192.0.2.3 22\n"),
        Ok(Ends { second, host: HOST })
    );
    for none in ["\n", "2001:db8::7 50000 2001:db8::3 22\n"] {
        assert!(of(none).is_err(), "{none}");
    }
}

/// The box ends all of it by itself once nobody says any more that he is there, by the script of the end itself; and each
/// look at the network says so before it asks.
#[test]
fn it_ends_by_itself_where_nobody_is_there() {
    let watch = watch_script();
    assert!(watch.ends_with(&end_script()));
    assert!(watch.contains(&format!("-lt {} ", SILENCE.as_secs())));
    assert!(serve_script(&served(), "phy=phy7", HOST, 0).contains(&watch));
    let mut box_ = second(0);
    goes_on(&mut box_, "DE").unwrap();
    assert!(box_.scripts[0].starts_with("touch /tmp/oer-second/beat\n"));
    assert!(BEAT * 3 <= SILENCE, "a lost word or two end nothing");
}

/// What the driver says of each station is told by its names, and one station's lines are not another's.
#[test]
fn the_stations_are_told_apart() {
    struct Dump;
    impl Remote for Dump {
        fn run(&mut self, _: &str) -> Result<String> {
            Ok("\tchannel 13 (2472 MHz), width: 20 MHz, center1: 2472 MHz\n\
                \tfrequency:\t\t\t2472 MHz [in use]\n\tchannel busy time:\t\t310 ms\n\
                Station 02:00:00:00:00:01 (on oer-ap)\n\ttx bitrate:\t24.0 MBit/s\n\tMFP:\t\tyes\n\
                Station 02:00:00:00:00:02 (on oer-ap)\n\ttx bitrate:\t150.0 MBit/s MCS 7 40MHz short GI\n"
                .to_owned())
        }
    }
    let state = state(&mut Dump).unwrap();
    assert_eq!(state.width, RouterChannelWidth::Mhz20);
    assert_eq!(state.channel["channel busy time"], "310 ms");
    let [first, second] = &state.stations[..] else {
        panic!("two stations");
    };
    assert_eq!(first.mac, "02:00:00:00:00:01");
    assert_eq!(first.says["tx bitrate"], "24.0 MBit/s");
    assert_eq!(first.says["MFP"], "yes");
    assert_eq!(
        second.says["tx bitrate"],
        "150.0 MBit/s MCS 7 40MHz short GI"
    );
    assert_eq!(second.says.len(), 1);
}
