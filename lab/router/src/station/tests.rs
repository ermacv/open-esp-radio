use super::*;

#[test]
fn station_requires_the_target_and_all_association_flags() {
    assert!(parse_station("1 1 1 1\ntrue\nfalse\n").unwrap().joined());
    assert!(!parse_station("1 1 0 1\n").unwrap().joined());
    assert_eq!(
        parse_station("0 0 0 0\n").unwrap(),
        RouterStation::default()
    );
    for text in ["2 1 1 1", "0 1 0 0", "1 1 1", "1 1 1 1 garbage", ""] {
        assert!(parse_station(text).is_err(), "{text}");
    }
}

/// What an associated station is to the router's program is told, or the answer is none: silence is not "no HE".
#[test]
fn a_station_s_formats_are_the_programs_word() {
    let formats = |text| parse_station(text).map(|station| (station.ht, station.he));
    assert_eq!(formats("1 1 1 1\ntrue\ntrue\n"), Ok((true, true)));
    assert_eq!(formats("1 1 1 1\ntrue\nfalse\n"), Ok((true, false)));
    for text in ["1 1 1 1\n", "1 1 1 1\ntrue\n", "1 1 1 1\ntrue\nmaybe\n"] {
        assert!(formats(text).is_err(), "{text}");
    }
}

#[test]
fn leases_are_unique_for_the_exact_target_and_keep_expiration() {
    assert_eq!(parse_lease("").unwrap(), None);
    assert_eq!(
        parse_lease("192.0.2.8 0").unwrap().unwrap().remaining,
        Remaining::For(Duration::ZERO)
    );
    assert_eq!(
        parse_lease("192.0.2.8 3600").unwrap().unwrap().address,
        Ipv4Addr::new(192, 0, 2, 8)
    );
    let endless = parse_lease("192.0.2.8 no-end").unwrap().unwrap();
    assert_eq!(endless.remaining, Remaining::NoEnd);
    assert_eq!(
        serde_json::to_string(&endless).unwrap(),
        r#"{"address":"192.0.2.8","remaining":"no-end"}"#
    );
    let ending = parse_lease("192.0.2.8 3600").unwrap().unwrap();
    assert_eq!(
        serde_json::to_string(&ending).unwrap(),
        r#"{"address":"192.0.2.8","remaining":{"seconds":3600}}"#
    );
    for text in [
        "192.0.2.8 10\n192.0.2.9 20",
        "invalid",
        "0.0.0.0 20",
        "224.0.0.1 20",
        "192.0.2.8 -1",
        "192.0.2.8 20 hostname",
    ] {
        assert!(parse_lease(text).is_err(), "{text}");
    }
}

/// The router whose one lease has no end: it answers what the script prints for an expiry of 0.
struct Endless;

impl Remote for Endless {
    fn run(&mut self, script: &str) -> Result<String> {
        let (_, printed) = script.split_once("if($1==0) print $3, \"").unwrap();
        let (word, _) = printed.split_once('"').unwrap();
        Ok(format!("192.0.2.8 {word}\n"))
    }
}

#[test]
fn a_lease_without_an_end_is_told_so_and_not_as_a_number() {
    let target = Mac::parse("02:00:00:00:00:01").unwrap();
    let told = lease(&mut Endless, target).unwrap().unwrap();
    assert_eq!(told.remaining, Remaining::NoEnd);
}

#[test]
fn numeric_echo_parser_refuses_garbage_and_truncation() {
    let line =
        "1792590000.000123 IP 192.0.2.8 > 192.0.2.1: ICMP echo request, id 25, seq 1, length 64";
    let parsed = parse_echoes(line).unwrap();
    assert_eq!(parsed[0].at_us, 1_792_590_000_000_123);
    assert!(!parsed[0].reply);
    for text in [
        line.replace("request,", "unreachable,"),
        line.replace(".000123", ".1"),
        line.replace("seq 1,", "seq 65536,"),
        format!("{line}\ngarbage"),
        line.replace("length 64", "length 2"),
    ] {
        assert!(parse_echoes(&text).is_err());
    }
}
