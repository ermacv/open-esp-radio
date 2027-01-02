use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::Ipv4Addr;

use super::{
    Arguments, Avahi, Body, ERROR_NAME, Interface, MEMBER, Message, REPLY_SERIAL, SIGNATURE,
    Service, aligned, interface_in, length, lengths, string,
};

/// A bus that says what was written down, and keeps what it is told.
#[derive(Default)]
struct Bus {
    says: VecDeque<u8>,
    told: Vec<u8>,
}

impl Read for Bus {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        self.says.read(into)
    }
}

impl Write for Bus {
    fn write(&mut self, octets: &[u8]) -> std::io::Result<usize> {
        self.told.write(octets)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A message of `kind`: what it answers, its member or its error, and its body.
fn message(kind: u8, answers: Option<u32>, name: &str, body: &Arguments) -> Vec<u8> {
    let mut fields = Vec::new();
    if let Some(serial) = answers {
        fields.extend([REPLY_SERIAL, 1, b'u', 0]);
        fields.extend(serial.to_le_bytes());
    }
    if !name.is_empty() {
        aligned(&mut fields, 8);
        fields.extend([if kind == 3 { ERROR_NAME } else { MEMBER }, 1, b's', 0]);
        string(&mut fields, name);
    }
    aligned(&mut fields, 8);
    fields.extend([SIGNATURE, 1, b'g', 0, 0, 0]);
    let mut message = vec![b'l', kind, 0, 1];
    message.extend(length(body.octets.len()));
    message.extend([9, 0, 0, 0]);
    message.extend(length(fields.len()));
    message.extend(fields);
    aligned(&mut message, 8);
    message.extend(&body.octets);
    message
}

fn nothing() -> Arguments {
    Arguments::default()
}

/// A talk on the interface 7, which hears `messages` behind its greeting.
fn talk(messages: &[Vec<u8>]) -> Avahi<Bus> {
    let mut bus = Bus::default();
    bus.says.extend(b"DATA\r\nOK 0123\r\n");
    bus.says.extend(message(2, Some(1), "", &nothing()));
    bus.says.extend(messages.iter().flatten());
    Avahi::over(bus, Interface(7)).unwrap()
}

/// What was called, with its body.
fn called(bus: &Bus) -> Vec<(String, Body)> {
    let behind = bus.told.windows(7).position(|at| at == b"BEGIN\r\n");
    let mut told = &bus.told[behind.unwrap() + 7..];
    let mut all = Vec::new();
    while let Some(head) = told.first_chunk() {
        let (fields, body) = lengths(*head).unwrap();
        let (one, rest) = told.split_at(16 + fields.next_multiple_of(8) + body);
        let one = Message::read(one.to_vec(), fields).unwrap();
        all.push((one.member.clone(), one.body()));
        told = rest;
    }
    all
}

/// Each question to Avahi names our interface first: nought would be all networks of this computer.
#[test]
fn every_question_names_the_interface() {
    let found = nothing().int(7).int(0).string("lamp.local").int(0);
    let none = "org.freedesktop.Avahi.TimeoutError";
    let mut talk = talk(&[
        message(2, Some(2), "", &found.string("192.0.2.7").word(0)),
        message(
            2,
            Some(3),
            "",
            &nothing().string("/Client1/ServiceBrowser1"),
        ),
        message(4, None, "AllForNow", &nothing()),
        message(3, Some(4), none, &nothing()),
    ]);
    let address = talk.address_of("lamp.local").unwrap();
    assert_eq!(address.as_deref(), Some("192.0.2.7"));
    assert_eq!(talk.services_of("_http._tcp").unwrap(), [""; 0]);
    assert_eq!(talk.service("Lamp", "_http._tcp").unwrap(), None);
    let mut names = Vec::new();
    for (name, mut body) in called(&talk.bus) {
        if name != "Hello" {
            assert_eq!(body.word(), Some(7), "{name}");
        }
        names.push(name);
    }
    assert_eq!(
        names,
        [
            "Hello",
            "ResolveHostName",
            "ServiceBrowserNew",
            "ResolveService"
        ]
    );
}

#[test]
fn services_come_behind_the_answer_until_that_is_all() {
    let item = |on, name| nothing().int(on).int(0).string(name).string("_http._tcp");
    let mut talk = talk(&[
        message(2, Some(2), "", &nothing().string("/a")),
        message(4, None, "ItemNew", &item(7, "A lamp")),
        message(4, None, "ItemNew", &item(2, "Of another network")),
        message(4, None, "CacheExhausted", &nothing()),
        message(4, None, "ItemNew", &item(7, "Lamp 2")),
        message(4, None, "AllForNow", &nothing()),
        message(4, None, "ItemNew", &item(7, "Late")),
    ]);
    assert_eq!(
        talk.services_of("_http._tcp").unwrap(),
        ["A lamp", "Lamp 2"]
    );
}

#[test]
fn a_service_is_read_where_it_is() {
    let mut body = nothing().int(7).int(0);
    for text in ["Lamp", "_http._tcp", "local", "lamp.local"] {
        body = body.string(text);
    }
    let mut body = body.int(0).string("192.0.2.7");
    aligned(&mut body.octets, 2);
    body.octets.extend(80_u16.to_le_bytes());
    let found = talk(&[message(2, Some(2), "", &body)])
        .service("Lamp", "_http._tcp")
        .unwrap();
    let service = Service {
        host: "lamp.local".to_owned(),
        address: "192.0.2.7".to_owned(),
        port: 80,
    };
    assert_eq!(found, Some(service));
}

/// Nobody has the name: no error. Any other refusal, and a bus that ends, is one.
#[test]
fn only_a_wait_for_nothing_is_none() {
    let refused = |name| talk(&[message(3, Some(2), name, &nothing())]).address_of("lamp.local");
    assert_eq!(refused("org.freedesktop.Avahi.TimeoutError").unwrap(), None);
    assert!(refused("org.freedesktop.DBus.Error.ServiceUnknown").is_err());
    assert!(talk(&[]).address_of("lamp.local").is_err());
}

#[test]
fn an_interface_is_the_one_that_has_our_address() {
    let shown = br#"[{"ifindex":1,"ifname":"lo","addr_info":[{"local":"127.0.0.1"}]},
        {"ifindex":4,"ifname":"wlan0","addr_info":[{"local":"192.0.2.1"},{"local":"192.0.2.9"}]},
        {"ifindex":5,"ifname":"a","addr_info":[{"local":"198.51.100.1"}]},
        {"ifindex":6,"ifname":"b","addr_info":[{"local":"198.51.100.1"}]}]"#;
    let of = |own| interface_in(shown, own);
    assert_eq!(of(Ipv4Addr::new(192, 0, 2, 9)), Some(Interface(4)));
    assert_eq!(of(Ipv4Addr::new(192, 0, 2, 3)), None);
    assert_eq!(of(Ipv4Addr::new(198, 51, 100, 1)), None);
    assert_eq!(interface_in(b"", Ipv4Addr::LOCALHOST), None);
}
