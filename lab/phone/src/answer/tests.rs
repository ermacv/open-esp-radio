use super::*;

const HOME: &str = "The Neighbour's Home";

fn ours() -> [Name; 1] {
    [Name::new("oer-phone-1a").unwrap()]
}

const JOINED: &str = "ours oer-phone-1a\nIP: /10.231.0.17\nSecurity type: 2\n\
                      Supplicant state: COMPLETED\nFrequency: 2472MHz\n";

#[test]
fn a_state_is_ours_with_its_link_or_a_word() {
    let state = |text: &str| state(text, &ours()).unwrap();
    assert_eq!(state("off\n"), PhoneWifi::Off);
    assert_eq!(state("nowhere\n"), PhoneWifi::Nowhere);
    assert_eq!(state("another\n"), PhoneWifi::Another);
    let link = PhoneLink {
        ssid: "oer-phone-1a".to_owned(),
        address: Some(Ipv4Addr::new(10, 231, 0, 17)),
        security: PhoneSecurity::Wpa2,
        frequency_mhz: 2472,
    };
    assert_eq!(state(JOINED), PhoneWifi::Ours(link.clone()));
    // Before DHCP.
    for none in ["/0.0.0.0", "null", "<none>"] {
        let without = PhoneLink {
            address: None,
            ..link.clone()
        };
        assert_eq!(
            state(&JOINED.replace("/10.231.0.17", none)),
            PhoneWifi::Ours(without)
        );
    }
    // On its way there.
    let on_its_way = JOINED.replace("COMPLETED", "FOUR_WAY_HANDSHAKE");
    assert_eq!(state(&on_its_way), PhoneWifi::Nowhere);
}

/// If a filter on the phone ever let something through, it ends here: no answer and no error has it.
#[test]
fn a_name_that_is_not_ours_is_in_no_answer_and_no_error() {
    let texts = [
        HOME.to_owned(),
        format!("ours {HOME}\n"),
        format!("{JOINED}SSID: \"{HOME}\"\n"),
        format!("{JOINED}{HOME}\n"),
        format!("offered\n{HOME}\n"),
        format!("PING {HOME}\n10 packets transmitted, 9 received\n"),
    ];
    for text in &texts {
        let said = [
            format!("{:?}", state(text, &ours())),
            format!("{:?}", echoes(text, EchoCount::Ten)),
            format!("{:?}", offered(text)),
        ];
        for said in said {
            assert!(!said.contains("Neighbour"), "{said}");
        }
    }
}

#[test]
fn echoes_have_the_time_of_each_answer() {
    let text = "PING 10.231.0.1 (10.231.0.1) 56(84) bytes of data.\n\
                64 bytes from 10.231.0.1: icmp_seq=1 ttl=64 time=3.25 ms\n\
                64 bytes from 10.231.0.1: icmp_seq=3 ttl=64 time=117 ms\n\n\
                --- 10.231.0.1 ping statistics ---\n\
                10 packets transmitted, 2 received, 80% packet loss, time 9012ms\n\
                rtt min/avg/max/mdev = 3.250/60.125/117.000/56.875 ms\n";
    let expected = PhoneEchoes {
        sent: 10,
        answered_us: vec![3_250, 117_000],
    };
    assert_eq!(echoes(text, EchoCount::Ten), Ok(expected));
    assert!(echoes(text, EchoCount::Hundred).is_err());
    assert!(echoes(&text.replace("2 received", "3 received"), EchoCount::Ten).is_err());
    assert!(echoes(&text.replace("3.25", "3.2.5"), EchoCount::Ten).is_err());
    assert!(echoes("", EchoCount::Ten).is_err());
}

#[test]
fn a_name_is_an_address_or_nothing() {
    let address = Some(std::net::Ipv4Addr::new(10, 0, 0, 1));
    assert_eq!(found("10.0.0.1\n"), Ok(PhoneFound { address }));
    assert_eq!(found(""), Ok(PhoneFound { address: None }));
    assert!(found("lamp\n").is_err());
}

#[test]
fn a_country_is_two_letters_or_digits() {
    for code in ["DE", "00"] {
        assert_eq!(country(&format!("{code}\n")).unwrap().code, code);
    }
    for text in ["", "D\n", "DEU\n", "D \n"] {
        assert!(country(text).is_err(), "{text}");
    }
}

#[test]
fn a_network_is_heard_at_its_nearest_access_point_or_not() {
    assert_eq!(hears(""), Ok(PhoneHears::Nothing));
    let nearest = PhoneHears::It {
        frequency_mhz: 2_472,
        dbm: -45,
    };
    assert_eq!(hears("2412 -70\n2472 -45\n"), Ok(nearest));
    for text in ["2472\n", "a name -45\n", "2472 x\n"] {
        assert!(hears(text).is_err(), "{text}");
    }
}

#[test]
fn a_network_is_offered_or_not() {
    assert_eq!(offered(""), Ok(false));
    assert_eq!(offered("offered\n"), Ok(true));
    assert!(offered("offered\noffered\n").is_err());
}
