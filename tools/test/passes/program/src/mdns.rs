//! What a message of multicast DNS costs its machine: one that somebody means, and the dearest that somebody may send.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

use oer_portable_time_values::{Duration, Instant};
use oer_protocols_network_mdns_core::{
    Came, Finder, Found, Here, HostName, Listens, Nobody, Notes, Responder, Service, To,
};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::dns::multicast::{
    KeptKind, KeptLabel, LONGEST, Label, Over, PORT, ServiceKind, Texts,
};

use crate::cases::{COUNTED, WARM, mark};

/// The message, by its octets.
#[derive(Clone, Copy)]
pub(crate) enum Comes {
    /// One question for the host's address.
    OneQuestion,
    /// One for the services of our kind, whose answer is known to its asker.
    KnownAnswer,
    /// As many questions as there is room for, each of five octets and for no name of ours.
    Questions,
    /// As many for all that our service has.
    QuestionsForUs,
    /// As many records as there is room for.
    Records,
    /// As many records of our service's as there is room for.
    RecordsOfOurs,
    /// As many records as there is room for of our kind, each of another's service.
    RecordsOfOurKind,
    /// As many whose services come to the number of ours, as somebody makes them who means harm.
    AlikeRecords,
    /// The same of the kinds that there are.
    AlikeKinds,
    /// As many services of our kind as there is room for, each another.
    OtherServices,
    /// Names that lead through each other, one further with each.
    FarNames,
    /// Questions that all lead to one name of 250 octets, as many as are read.
    LongName,
}

const SERVICES: usize = 4;

fn question(name: &[u8]) -> Vec<u8> {
    let mut message = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    message.extend(name);
    message.extend([0, 1, 0, 1]);
    message
}

fn octets(comes: Comes) -> Vec<u8> {
    let counted = |mut message: Vec<u8>, at: usize, count: usize| {
        message[at..at + 2].copy_from_slice(&u16::try_from(count).unwrap().to_be_bytes());
        message
    };
    const OURS: &[u8] = b"\x06Lamp c\x05_http\x04_tcp\x05local\x00";
    match comes {
        Comes::OneQuestion => question(b"\x04lamp\x05local\x00"),
        Comes::KnownAnswer => {
            let mut message = question(b"\x05_http\x04_tcp\x05local\x00");
            message[7] = 1;
            let at = message.len() - 4;
            message[at + 1] = 12;
            message.extend([0xC0, 12, 0, 12, 0, 1, 0, 0, 0x11, 0x94, 0, 9]);
            message.extend(b"\x06Lamp a\xC0\x0C");
            message
        }
        Comes::Questions => {
            let count = (LONGEST - 12) / 5;
            let mut message = vec![0; 12];
            for _ in 0..count {
                message.extend([0, 0, 1, 0, 1]);
            }
            counted(message, 4, count)
        }
        Comes::QuestionsForUs => {
            let mut message = question(OURS);
            let count = (LONGEST - message.len()) / 6;
            for _ in 0..count {
                message.extend([0xC0, 12, 0, 255, 0x80, 1]);
            }
            counted(message, 4, count + 1)
        }
        Comes::Records => {
            let count = (LONGEST - 12) / 11;
            let mut message = vec![0; 12];
            message[2] = 0x84;
            for _ in 0..count {
                message.extend([0, 0, 1, 0, 1, 0, 0, 0, 120, 0, 0]);
            }
            counted(message, 6, count)
        }
        Comes::RecordsOfOurs => {
            let mut message = question(OURS);
            let count = (LONGEST - message.len()) / 20;
            for _ in 0..count {
                message.extend([0xC0, 12, 0, 33, 0x80, 1, 0, 0, 0, 120, 0, 8]);
                message.extend([0, 0, 0, 0, 0, 81, 0xC0, 12]);
            }
            counted(message, 6, count)
        }
        Comes::RecordsOfOurKind | Comes::AlikeRecords => {
            let mut message = question(OURS);
            let services: u8 = match comes {
                // Another's label before our kind.
                Comes::RecordsOfOurKind => {
                    let at = message.len();
                    message.extend([0xC0, 19, 0, 12, 0, 1, 0, 0, 0x11, 0x94, 0, 9]);
                    message.extend(b"\x06Lamp x\xC0\x13");
                    u8::try_from(at + 12).unwrap()
                }
                // A name that comes to what ours does, and is another in its last label.
                _ => {
                    let at = message.len();
                    message.extend([0, 0, 1, 0, 1, 0, 0, 0, 120, 0, 27]);
                    message.extend(b"\x06Lamp c\x05_http\x04_tcp\x07cpci1o0\x00");
                    u8::try_from(at + 11).unwrap()
                }
            };
            let count = (LONGEST - message.len()) / 14;
            for _ in 0..count {
                message.extend([
                    0xC0, 19, 0, 12, 0, 1, 0, 0, 0x11, 0x94, 0, 2, 0xC0, services,
                ]);
            }
            counted(message, 6, count + 1)
        }
        Comes::OtherServices => {
            let mut message = question(OURS);
            let count = (LONGEST - message.len()) / 16;
            for nth in 0..count {
                message.extend([0xC0, 19, 0, 12, 0, 1, 0, 0, 0x11, 0x94, 0, 4]);
                message.extend([1, u8::try_from(nth).unwrap(), 0xC0, 19]);
            }
            counted(message, 6, count)
        }
        Comes::AlikeKinds => {
            let mut message = question(b"\x09_services\x07_dns-sd\x04_udp\x05local\x00");
            let at = u8::try_from(message.len() + 11).unwrap();
            message.extend([0, 0, 1, 0, 1, 0, 0, 0, 120, 0, 20]);
            message.extend(b"\x05_http\x04_tcp\x07avyuuad\x00");
            let count = (LONGEST - message.len()) / 14;
            for _ in 0..count {
                message.extend([0xC0, 12, 0, 12, 0, 1, 0, 0, 0x11, 0x94, 0, 2, 0xC0, at]);
            }
            counted(message, 6, count + 1)
        }
        Comes::LongName => {
            let mut name = Vec::new();
            for _ in 0..3 {
                name.push(63);
                name.extend([b'a'; 63]);
            }
            name.push(57);
            name.extend([b'a'; 57]);
            name.push(0);
            let mut message = question(&name);
            // Of 1024 + 4 * length octets each takes 251 and one.
            let count = (1024 + 4 * message.len()) / (252 - 24) - 2;
            for _ in 0..count {
                message.extend([0xC0, 12, 0, 1, 0, 1]);
            }
            counted(message, 4, count + 1)
        }
        Comes::FarNames => {
            let mut message = question(OURS);
            let count = (LONGEST - message.len()) / 6;
            let mut last = 12_u16;
            for nth in 0..count {
                let at = u16::try_from(message.len()).unwrap();
                message.extend((0xC000 | last).to_be_bytes());
                message.extend([0, 255, 0x80, 1]);
                if nth < 120 {
                    last = at;
                }
            }
            counted(message, 4, count + 1)
        }
    }
}

/// The same message, as of one who says it.
fn answer(comes: Comes) -> Vec<u8> {
    let mut message = octets(comes);
    message[2] = 0x84;
    message
}

/// The host looks for nobody.
pub(crate) fn run(comes: Comes) {
    hears(&octets(comes), &mut Nobody);
}

/// It asks for the services of its own kind, and has a full list of sixteen. What comes is an answer.
pub(crate) fn run_looking(comes: Comes) {
    let kind = ServiceKind::new("_http", Over::Tcp).unwrap();
    let room = Box::leak(Box::new([[0; 64]; 16]));
    let label = KeptLabel::of(Label::new(b"x").unwrap());
    let notes = Box::leak(Box::new(Notes::over(room, label, KeptKind::of(kind))));
    notes.services_of(kind);
    let mut finder = Finder::<16>::new(1);
    assert!(finder.asks(Instant::from_micros(0), notes).is_ok());
    hears(&answer(comes), &mut finder);
}

fn hears(message: &[u8], listens: &mut impl Listens) {
    let kind = ServiceKind::new("_http", Over::Tcp).unwrap();
    let services = ["Lamp a", "Lamp b", "Lamp d", "Lamp c"]
        .map(|name| Service::new(name, kind, 80, Texts::NONE).unwrap());
    let found = Found::<SERVICES>::new(HostName::new("lamp").unwrap(), services).unwrap();
    let mut host = Responder::place(Box::leak(Box::new_uninit()), found, 1);
    let mut now = Instant::from_micros(0);
    let here = Here {
        address: Ipv4Address::new([192, 0, 2, 1]),
        mask: Ipv4Address::new([255, 255, 255, 0]),
    };
    host.here(now, Some(here));
    let mut room = vec![0; LONGEST];
    while let Some(next) = host.deadline() {
        now = next;
        while host.step(now, &mut room).ok().unwrap().is_some() {}
    }
    let from = To {
        address: Ipv4Address::new([192, 0, 2, 7]),
        port: PORT,
    };
    // What fills a list, for who has one.
    let others = answer(Comes::OtherServices);
    let filled = host.input(now, (from, Came::ToTheGroup), &others, (&mut room, listens));
    assert_eq!(filled.ok(), Some(None));
    for nth in 0..WARM + COUNTED {
        now = now.saturating_add(Duration::from_secs(2));
        if nth >= WARM {
            mark(1);
        }
        let out = host.input(
            now,
            (from, Came::ToTheGroup),
            &message,
            (&mut room, listens),
        );
        core::hint::black_box(&out);
        if nth >= WARM {
            mark(2);
        }
        // What it owes goes outside the count.
        while let Some(next) = host.deadline() {
            now = now.max(next);
            while host.step(now, &mut room).ok().unwrap().is_some() {}
        }
    }
}
