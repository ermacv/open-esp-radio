use super::*;

const REPORT: &str =
    "Current status for hub 4-8.3 [0bda:0411 Generic USB3.2 Hub, USB 3.20, 4 ports, ppps]
  Port 2: 02a0 power 5gbps Rx.Detect
Current status for hub 3-8.3 [0bda:5411 Generic USB2.1 Hub, USB 2.10, 4 ports, ppps]
  Port 1: 0100 power
  Port 2: 0000 off
  Port 3: 0103 power enable connect [303a:1001 Espressif USB JTAG/serial debug unit 02:00:00:00:F6:D0]
  Port 4: 0103 power enable connect [046d:c52b Logitech USB Receiver]
";

#[test]
fn a_port_is_read_from_its_own_hub_not_its_companion() {
    let report = parse(REPORT);
    assert_eq!(powered(&report, "3-8.3", 2), Some(false));
    assert_eq!(powered(&report, "3-8.3", 1), Some(true));
    assert_eq!(powered(&report, "4-8.3", 2), Some(true));
    assert_eq!(powered(&report, "3-8.3", 9), None);
}

#[test]
fn an_espressif_port_reports_its_mac_and_another_device_none() {
    let report = parse(REPORT);
    let hub = report.iter().find(|hub| hub.location == "3-8.3").unwrap();
    let board = hub.ports.iter().find(|port| port.port == 3).unwrap();
    assert!(board.powered && board.connected);
    assert_eq!(
        board.device,
        Some((
            String::from("303a:1001"),
            Some(crate::device_id::DeviceId::parse("02:00:00:00:F6:D0").unwrap())
        ))
    );
    let other = hub.ports.iter().find(|port| port.port == 4).unwrap();
    assert_eq!(other.device, Some((String::from("046d:c52b"), None)));
}

/// `uhubctl` on a made-up stand: a USB 2 hub `3-8.3` behind `3-8`, a hub
/// `3-8.3.4` on its port 4, their USB 3 companions on bus 4, and a hub
/// `3-9` that does not switch per port.
const STATUS: &str = "\
Current status for hub 4-1.3.4 [0bda:0411 Generic USB3.2 Hub, USB 3.20, 4 ports, ppps]
  Port 4: 02a0 power 5gbps Rx.Detect
Current status for hub 3-8.3.4 [0bda:5411 Generic USB2.1 Hub, USB 2.10, 4 ports, ppps]
  Port 1: 0100 power
  Port 2: 0000 off
  Port 3: 0100 power
  Port 4: 0103 power enable connect [303a:1001 Espressif USB JTAG/serial debug unit 02:00:00:00:01:D0]
Current status for hub 3-8.3 [0bda:5411 Generic USB2.1 Hub, USB 2.10, 4 ports, ppps]
  Port 2: 0103 power enable connect [303a:1001 Espressif USB JTAG/serial debug unit 02:00:00:00:02:64]
  Port 4: 0503 power highspeed enable connect [0bda:5411 Generic USB2.1 Hub, USB 2.10, 4 ports, ppps]
Current status for hub 3-9 [1a40:0101 Generic USB 2.0 Hub, USB 2.00, 4 ports, nops]
  Port 1: 0103 power enable connect [303a:1001 Espressif USB JTAG/serial debug unit 02:00:00:00:03:00]
";

/// A port's number, power and connection.
type Port = (u8, bool, bool);

/// Each hub's location and per-port switching, and each port's number,
/// power and connection.
fn shape(report: &str) -> Vec<(String, bool, Vec<Port>)> {
    parse(report)
        .into_iter()
        .map(|hub| {
            (
                hub.location,
                hub.per_port_power,
                hub.ports
                    .iter()
                    .map(|port| (port.port, port.powered, port.connected))
                    .collect(),
            )
        })
        .collect()
}

#[test]
fn the_status_names_each_hub_its_power_switching_and_ports() {
    let hubs = parse(STATUS);
    assert_eq!(
        hubs.iter()
            .map(|hub| hub.location.as_str())
            .collect::<Vec<_>>(),
        ["4-1.3.4", "3-8.3.4", "3-8.3", "3-9"]
    );
    assert!(hubs[1].per_port_power && !hubs[3].per_port_power);
    assert_eq!(
        hubs[1].ports[1],
        PortStatus {
            port: 2,
            powered: false,
            connected: false,
            device: None,
        }
    );
    assert_eq!(
        hubs[1].ports[3],
        PortStatus {
            port: 4,
            powered: true,
            connected: true,
            device: Some((
                String::from("303a:1001"),
                Some(crate::device_id::DeviceId::parse("02:00:00:00:01:D0").unwrap())
            )),
        }
    );
    assert!(parse(REPORT).iter().all(|hub| hub.per_port_power));
}

#[test]
fn a_header_without_a_description_is_a_hub_that_does_not_switch_per_port() {
    // Its ports stay its own: none joins the hub before it.
    let report = "\
Current status for hub 3-8 [0bda:5411 Hub, USB 2.10, 4 ports, ppps]
  Port 1: 0100 power
Current status for hub 3-9
  Port 2: 0103 power enable connect [303a:1001 x]
";
    assert_eq!(
        shape(report),
        [
            ("3-8".to_owned(), true, vec![(1, true, false)]),
            ("3-9".to_owned(), false, vec![(2, true, true)]),
        ]
    );
}

#[test]
fn the_location_is_the_first_word_after_the_header_whatever_the_spacing() {
    for report in [
        "Current status for hub  3-8 [0bda:5411 Hub, ppps]\n  Port 1: 0100 power\n",
        "Current status for hub 3-8\t[h, ppps]\n  Port 1: 0100 power\n",
    ] {
        assert_eq!(
            shape(report),
            [("3-8".to_owned(), true, vec![(1, true, false)])],
            "{report:?}"
        );
    }
}

#[test]
fn a_port_number_above_255_is_skipped() {
    let report = "Current status for hub 3-8 [0bda:5411 Hub, ppps]\n  Port 256: 0100 power\n  Port 1: 0100 power\n";
    assert_eq!(
        shape(report),
        [("3-8".to_owned(), true, vec![(1, true, false)])]
    );
}

#[test]
fn a_line_read_as_neither_a_header_nor_a_port_is_skipped() {
    // A port line before any header.
    assert_eq!(
        shape("  Port 1: 0100 power\nCurrent status for hub 3-8 [h, ppps]\n"),
        [("3-8".to_owned(), true, vec![])]
    );
    // A header with nothing after `hub `, and so its ports.
    assert_eq!(shape("Current status for hub \n  Port 1: 0100 power\n"), []);
    // A port line without a `:` after its number.
    assert_eq!(
        shape("Current status for hub 3-8 [h, ppps]\n  Port 1 0100 power\n"),
        [("3-8".to_owned(), true, vec![])]
    );
    // An indented header, and so its ports.
    assert_eq!(
        shape(" Current status for hub 3-8 [h, ppps]\n  Port 1: 0100 power\n"),
        []
    );
}

#[test]
fn crlf_line_ends_read_as_lf_ones() {
    assert_eq!(
        shape("Current status for hub 3-8 [h, ppps]\r\n  Port 1: 0100 power\r\n"),
        [("3-8".to_owned(), true, vec![(1, true, false)])]
    );
}
