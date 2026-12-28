use super::*;

#[test]
fn a_series_says_its_interval_once_and_is_bounded_by_it() {
    let address = Ipv4Addr::new(192, 0, 2, 8);
    assert_eq!(
        script(address, EchoCount::Ten, None),
        "LC_ALL=C ping -n -c 10 -i 1 -W 1 192.0.2.8"
    );
    assert_eq!(
        script(address, EchoCount::Ten, Some(Ipv4Addr::new(192, 0, 2, 7))),
        "LC_ALL=C ping -n -c 10 -i 1 -W 1 -I 192.0.2.7 192.0.2.8"
    );
    assert_eq!(
        series(EchoCount::Hundred, ECHO_SPARE),
        Duration::from_secs(115)
    );
}

#[test]
fn native_ping_preserves_sequence_gaps_and_every_duplicate_rtt() {
    let ping = parse(include_str!("../fixtures/ping-iputils.txt")).unwrap();
    assert_eq!(
        (ping.sent, ping.received, ping.interval),
        (4, 3, ECHO_INTERVAL)
    );
    assert_eq!(
        ping.replies
            .iter()
            .map(|reply| (reply.sequence, reply.rtt.as_micros(), reply.duplicate))
            .collect::<Vec<_>>(),
        [
            (1, 123, false),
            (3, 124, false),
            (3, 125, true),
            (4, 128, false)
        ]
    );
    assert_eq!(
        ping.rtt,
        Some(PingRtt {
            min: Duration::from_micros(123),
            avg: Duration::from_micros(125),
            max: Duration::from_micros(128),
            mdev: Some(Duration::from_micros(2)),
        })
    );
}

#[test]
fn busybox_native_output_keeps_its_zero_based_sequences_and_absent_mdev() {
    let ping = parse(include_str!("../fixtures/ping-busybox.txt")).unwrap();
    assert_eq!((ping.sent, ping.received), (3, 2));
    assert_eq!(
        ping.replies
            .iter()
            .map(|reply| (reply.sequence, reply.rtt.as_micros(), reply.duplicate))
            .collect::<Vec<_>>(),
        [(0, 1234, false), (2, 2500, false), (2, 3000, true)]
    );
    assert_eq!(
        ping.rtt,
        Some(PingRtt {
            min: Duration::from_micros(1234),
            avg: Duration::from_micros(2244),
            max: Duration::from_micros(3000),
            mdev: None,
        })
    );
}

#[test]
fn missing_rtt_summary_keeps_replies_without_synthesizing_statistics() {
    let text = include_str!("../fixtures/ping-iputils.txt");
    let without_rtt = text.split("rtt min/").next().unwrap();
    let ping = parse(without_rtt).unwrap();
    assert_eq!(ping.replies.len(), 4);
    assert_eq!(ping.rtt, None);
    let lost = parse(
        "PING 192.0.2.8 (192.0.2.8) 56(84) bytes of data.\n\
         From 192.0.2.1 icmp_seq=1 Destination Host Unreachable\n\
         --- 192.0.2.8 ping statistics ---\n\
         100 packets transmitted, 0 received, +100 errors, 100% packet loss, time 99000ms\n",
    )
    .unwrap();
    assert_eq!((lost.sent, lost.received), (100, 0));
    assert!(lost.replies.is_empty());
    assert_eq!(lost.rtt, None);
}

#[test]
fn missing_or_invalid_ping_data_returns_typed_errors() {
    let text = include_str!("../fixtures/ping-iputils.txt");
    for (input, error) in [
        ("".to_owned(), PingParseError::MissingPacketSummary),
        (
            "64 bytes from 192.0.2.8: icmp_seq=1 ttl=64 time=1 ms\n".to_owned(),
            PingParseError::MissingPacketSummary,
        ),
        (
            format!("{text}{text}"),
            PingParseError::RepeatedPacketSummary,
        ),
        (
            text.replace("4 packets transmitted", "101 packets transmitted"),
            PingParseError::ContradictoryCounts,
        ),
        (
            text.replace("3 received", "5 received"),
            PingParseError::ContradictoryCounts,
        ),
        (
            text.replace("3 received", "invalid received"),
            PingParseError::InvalidPacketSummary,
        ),
        (
            text.replace("icmp_seq=1", "icmp_seq=65536"),
            PingParseError::InvalidReply,
        ),
        (
            text.replace("time=0.123", "time<0.123"),
            PingParseError::InvalidReply,
        ),
        (
            text.replace("0.123/0.125/0.128/0.002", "0.123/0.125/0.128"),
            PingParseError::InvalidRoundTripSummary,
        ),
        (
            format!("{text}rtt min/avg/max/mdev = 0/0/0/0 ms\n"),
            PingParseError::RepeatedRoundTripSummary,
        ),
    ] {
        assert_eq!(parse(&input), Err(error), "{input}");
    }
}

#[test]
fn ping_decimal_times_are_exact_and_invalid_or_overflowing_values_are_errors() {
    for (text, value) in [("0", 0), ("1", 1000), ("12.3", 12300), ("0.001000", 1)] {
        assert_eq!(ping_time(text), Ok(Duration::from_micros(value)));
    }
    for text in [
        "-1",
        "NaN",
        "inf",
        "1e3",
        ".1",
        "1.2.3",
        "0.0001",
        "18446744073709551615",
    ] {
        assert_eq!(ping_time(text), Err(PingParseError::InvalidRoundTripTime));
    }
}
