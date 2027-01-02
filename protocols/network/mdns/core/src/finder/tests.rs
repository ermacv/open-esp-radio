extern crate std;

use std::boxed::Box;
use std::string::{String, ToString};
use std::vec;
use std::vec::Vec;

use oer_protocols_network_wire::dns::multicast::{Answer, Message, Over, PORT, Texts};

use super::*;
use crate::{Came, Found, HostName, Responder, Service, To};

const HERE: Here = Here {
    address: address(1),
    mask: Ipv4Address::new([255, 255, 255, 0]),
};
const PAGES: ServiceKind<'_> = match ServiceKind::new("_http", Over::Tcp) {
    Some(kind) => kind,
    None => panic!("a kind of service"),
};
/// Two names that come to one number.
const ALIKE: [&str; 2] = ["Lamp1rja", "Lampipfo"];

const fn address(last: u8) -> Ipv4Address {
    Ipv4Address::new([192, 0, 2, last])
}

fn at(millis: u64) -> Instant {
    Instant::from_micros(millis * 1000)
}

fn label(text: &str) -> Label<'_> {
    Label::new(text.as_bytes()).unwrap()
}

/// A host that looks for others, and has a responder whose reading it hears.
struct Looks<const FOUND: usize> {
    finder: Finder<'static, FOUND>,
    responder: oer_portable_memory_placement::Occupied<'static, Responder<'static, 1>>,
}

type Asker<const FOUND: usize> = &'static mut Notes<'static, FOUND>;

fn notes<const FOUND: usize>() -> Asker<FOUND> {
    let room = Box::leak(Box::new([[0; ENTRY]; FOUND]));
    let nothing = KeptLabel::of(label("x"));
    Box::leak(Box::new(Notes::over(room, nothing, KeptKind::of(PAGES))))
}

impl<const FOUND: usize> Looks<FOUND> {
    /// From nought on here, with the question of `ask`.
    fn with(ask: impl FnOnce(&mut Notes<'static, FOUND>)) -> Self {
        let lamp = HostName::new("lamp").unwrap();
        let ours = Service::new("Ours", PAGES, 80, Texts::NONE).unwrap();
        let found = Found::one(lamp, ours);
        let mut responder = Responder::place(Box::leak(Box::new_uninit()), found, 1);
        responder.here(at(0), Some(HERE));
        let mut finder = Finder::new(1);
        finder.here(at(0), Some(HERE));
        let notes = notes();
        ask(notes);
        finder.asks(at(0), notes).unwrap();
        Self { finder, responder }
    }

    /// What goes until `until`, or the end of the question.
    fn until(&mut self, until: Instant) -> (Vec<(Instant, Vec<u8>)>, Option<Ended<FOUND>>) {
        let mut all = Vec::new();
        let mut now = at(0);
        for _ in 0..100 {
            let mut room = vec![0; LONGEST];
            match self.finder.step(now, label("lamp"), &mut room).unwrap() {
                Does::Goes(out) => {
                    assert_eq!(out.to, None);
                    all.push((now, room[..out.length].to_vec()));
                }
                Does::Ended(notes, end) => return (all, Some((now, notes, end))),
                Does::Nothing => match self.finder.deadline() {
                    Some(next) if next <= until => now = now.max(next),
                    _ => return (all, None),
                },
            }
        }
        panic!("it never rests");
    }

    fn hears(&mut self, now: Instant, octets: &[u8]) {
        let from = To {
            address: address(7),
            port: PORT,
        };
        let mut room = vec![0; LONGEST];
        self.responder
            .input(
                now,
                (from, Came::ToTheGroup),
                octets,
                (&mut room, &mut self.finder),
            )
            .unwrap();
    }
}

type Ended<const FOUND: usize> = (Instant, Asker<FOUND>, Result<(), NotFound>);

fn told(purpose: Purpose, write: impl FnOnce(&mut Letter<'_>)) -> Vec<u8> {
    let mut octets = vec![0; LONGEST];
    let mut letter = Letter::begin(&mut octets, Readers::Hosts).unwrap();
    write(&mut letter);
    let length = letter.finish(purpose);
    octets.truncate(length);
    octets
}

fn there_is(name: &str) -> Record<'_> {
    Record {
        name: LocalName::Kind(PAGES),
        data: Data::There(LocalName::Service(label(name), PAGES)),
    }
}

/// Others say that these services are there.
fn there(names: &[&str], life: Life) -> Vec<u8> {
    told(Purpose::Tells, |letter| {
        for name in names {
            letter
                .tell(Section::Answers, &there_is(name), life)
                .unwrap();
        }
    })
}

fn host_at(host: &str, last: u8) -> Record<'_> {
    Record {
        name: LocalName::Host(label(host)),
        data: Data::Address(address(last)),
    }
}

fn names<const FOUND: usize>(notes: &Notes<'_, FOUND>) -> (Vec<String>, Rest) {
    let (names, rest) = notes.services();
    let text = |name: Label<'_>| String::from_utf8(name.octets().to_vec()).unwrap();
    (names.map(text).collect(), rest)
}

/// How many questions a message has, and how many records beside them.
fn counts(message: &[u8]) -> (usize, usize) {
    let message = Message::parse(message).unwrap();
    assert_eq!(message.purpose(), Purpose::Asks);
    (message.questions().count(), message.records().count())
}

fn lists<const FOUND: usize>() -> Looks<FOUND> {
    Looks::with(|notes| notes.services_of(PAGES))
}

/// RFC 6762, 5.2 and 7.1: three questions, a second and two apart, each with what is known; and a second for the last.
#[test]
fn a_list_is_asked_for_three_times_with_what_is_known() {
    let mut looks = lists::<16>();
    let (all, end) = looks.until(at(500));
    let [(first, question)] = &all[..] else {
        panic!("one question: {all:?}");
    };
    assert!(*first >= at(20) && *first < at(120) && end.is_none());
    assert_eq!(counts(question), (1, 0));
    looks.hears(at(500), &there(&["One", "Two"], Life::OF_ANOTHER));
    looks.hears(at(600), &there(&["one", "Three"], Life::OF_ANOTHER));
    let (all, end) = looks.until(at(9_000));
    let after = |millis| first.saturating_add(Duration::from_millis(millis));
    let times: Vec<_> = all.iter().map(|(at, _)| *at).collect();
    assert_eq!(times, [after(1_000), after(3_000)]);
    assert!(all.iter().all(|(_, message)| counts(message) == (1, 3)));
    let (ended, notes, end) = end.unwrap();
    assert_eq!((ended, end), (after(4_000), Ok(())));
    let found = ["One", "Two", "Three"].map(ToString::to_string).to_vec();
    assert_eq!(names(notes), (found, Rest::None));
}

/// The first stay, whoever comes; and what is taken back makes room.
#[test]
fn a_full_list_stays_and_says_that_there_was_more() {
    let all: Vec<_> = (0..9_u8).map(|nth| (b'a' + nth) as char).collect();
    let all: Vec<_> = all.iter().map(ToString::to_string).collect();
    let all: Vec<_> = all.iter().map(String::as_str).collect();
    let mut looks = lists::<7>();
    looks.hears(at(10), &there(&all, Life::OF_ANOTHER));
    looks.hears(at(20), &there(&["b", "i", "none"], Life::GONE));
    looks.hears(at(30), &there(&["i"], Life::OF_ANOTHER));
    let (_, end) = looks.until(at(9_000));
    let (found, rest) = names(end.unwrap().1);
    assert_eq!(
        (found, rest),
        (
            ["a", "g", "c", "d", "e", "f", "i"]
                .map(ToString::to_string)
                .to_vec(),
            Rest::Some
        )
    );
}

/// Two names of one number are two devices; and one that a message says many times is one.
#[test]
fn names_of_one_number_are_two() {
    let [one, other] = ALIKE;
    for orders in [[one, other], [other, one]] {
        // In one message, and in two.
        let mut looks = lists::<16>();
        looks.hears(at(10), &there(&orders, Life::OF_ANOTHER));
        looks.hears(at(20), &there(&orders, Life::OF_ANOTHER));
        looks.hears(at(30), &there(&[other; 50], Life::OF_ANOTHER));
        looks.hears(at(40), &there(&[one], Life::OF_ANOTHER));
        let (_, end) = looks.until(at(9_000));
        let (mut found, _) = names(end.unwrap().1);
        found.sort();
        assert_eq!(found, ALIKE.map(ToString::to_string));
    }
}

/// RFC 6762, 7.3: another asks it for us, if he knows no more than we do. The end stays where it was.
#[test]
fn another_s_question_is_ours_where_he_knows_no_more() {
    let asks = |known: &[&str]| {
        told(Purpose::Asks, |letter| {
            letter
                .look_for(LocalName::Kind(PAGES), LooksFor::There)
                .unwrap();
            for name in known {
                letter
                    .tell(Section::Answers, &there_is(name), Life::OF_ANOTHER)
                    .unwrap();
            }
        })
    };
    for (known, questions) in [(&[][..], 1), (&["One"][..], 1), (&["Two"][..], 2)] {
        let mut looks = lists::<16>();
        looks.until(at(500));
        looks.hears(at(500), &there(&["One"], Life::OF_ANOTHER));
        looks.hears(at(600), &asks(known));
        let (all, end) = looks.until(at(9_000));
        assert_eq!(all.len(), questions, "{known:?}");
        let ended = end.unwrap().0;
        assert!(ended >= at(4_020) && ended < at(4_120));
    }
}

fn asks_for(host: &'static str) -> Looks<7> {
    Looks::with(|notes| notes.host_of(label(host)))
}

/// RFC 6762, 5.2: an answer ends it. So does the word that there is none (6.1), and silence after the third question.
#[test]
fn a_host_is_found_or_is_not() {
    let mut looks = asks_for("desk");
    looks.hears(
        at(300),
        &told(Purpose::Tells, |letter| {
            for record in [host_at("lamp-9", 9), host_at("DESK", 7), host_at("desk", 8)] {
                let life = record.life();
                letter.tell(Section::Answers, &record, life).unwrap();
            }
        }),
    );
    let (_, end) = looks.until(at(0));
    let (_, notes, end) = end.unwrap();
    assert_eq!(end, Ok(()));
    assert_eq!(notes.addresses(), [address(7), address(8)]);

    let mut looks = asks_for("desk");
    let none = Record {
        name: LocalName::Host(label("desk")),
        data: Data::Only(oer_protocols_network_wire::dns::multicast::Only::Service),
    };
    looks.hears(
        at(300),
        &told(Purpose::Tells, |letter| {
            letter.tell(Section::Answers, &none, none.life()).unwrap();
        }),
    );
    assert_eq!(looks.until(at(0)).1.unwrap().2, Err(NotFound::NoAddress));

    let (all, end) = asks_for("desk").until(at(9_000));
    assert_eq!(all.len(), 3);
    assert_eq!(end.unwrap().2, Err(NotFound::Silent));
}

/// Nobody is asked for our own name, or he would say that nobody has it.
#[test]
fn our_own_name_is_here() {
    let (all, end) = asks_for("LAMP").until(at(200));
    assert_eq!(all.len(), 0);
    assert_eq!(end.unwrap().1.addresses(), [address(1)]);
}

/// Without an address of our own it waits, and at another one it begins anew.
#[test]
fn a_question_waits_for_an_address_and_begins_anew_with_it() {
    let mut looks = lists::<7>();
    looks.hears(at(10), &there(&["One"], Life::OF_ANOTHER));
    looks.finder.here(at(20), None);
    assert_eq!(looks.until(at(9_000)).0.len(), 0);
    looks.finder.here(at(20_000), Some(HERE));
    let first = looks.finder.deadline().unwrap();
    assert!(first >= at(20_020) && first < at(20_120));
    let (all, end) = looks.until(at(30_000));
    assert_eq!((all.len(), counts(&all[0].1)), (3, (1, 0)));
    assert_eq!(names(end.unwrap().1).0.len(), 0);
}

fn asks_where() -> Looks<7> {
    Looks::with(|notes| notes.service_of(label("One"), PAGES))
}

fn texts<const FOUND: usize>(notes: &Notes<'_, FOUND>) -> (Vec<Vec<u8>>, Rest) {
    let (texts, rest) = notes.texts();
    (texts.map(<[u8]>::to_vec).collect(), rest)
}

fn of_one(data: Data<'_>) -> Record<'_> {
    Record {
        name: LocalName::Service(label("One"), PAGES),
        data,
    }
}

const AT: Data<'_> = Data::At {
    host: match Label::new(b"desk") {
        Some(host) => host,
        None => panic!("a host"),
    },
    port: 8080,
};
const SAID: Data<'_> = Data::Texts(match Texts::new(&["path=/", "a"]) {
    Some(texts) => texts,
    None => panic!("short texts"),
});

/// RFC 6763, 12: all in one message, and without that the host's address by a question of its own.
#[test]
fn a_service_is_found_from_one_message_or_from_several() {
    let tells = |records: &[Record<'_>]| {
        told(Purpose::Tells, |letter| {
            for record in records {
                letter
                    .tell(Section::Answers, record, record.life())
                    .unwrap();
            }
        })
    };
    let is_whole = |notes: Asker<7>| {
        let Some((Host::Local(host, at), 8080)) = notes.place() else {
            panic!("{:?}", notes.place());
        };
        assert_eq!((host, at), (label("desk"), address(7)));
        let said = vec![b"path=/".to_vec(), b"a".to_vec()];
        assert_eq!(texts(notes), (said, Rest::None));
    };
    let mut looks = asks_where();
    let (all, _) = looks.until(at(200));
    assert_eq!(counts(&all[0].1), (2, 0));
    looks.hears(
        at(300),
        &tells(&[of_one(AT), of_one(SAID), host_at("desk", 7)]),
    );
    let (all, end) = looks.until(at(300));
    assert_eq!(all.len(), 0);
    is_whole(end.unwrap().1);

    let mut looks = asks_where();
    looks.until(at(200));
    looks.hears(at(300), &tells(&[of_one(SAID)]));
    looks.hears(at(400), &tells(&[of_one(AT)]));
    let next = looks.finder.deadline().unwrap();
    assert!(next >= at(420) && next < at(520));
    let (all, _) = looks.until(at(600));
    assert_eq!(counts(&all[0].1), (1, 0));
    // The same again puts nothing off.
    looks.hears(at(700), &tells(&[of_one(AT)]));
    assert_eq!(
        looks.finder.deadline().unwrap(),
        next.saturating_add(SECOND)
    );
    looks.hears(at(800), &tells(&[host_at("desk", 7)]));
    is_whole(looks.until(at(800)).1.unwrap().1);

    // Where it is and no texts is not the whole.
    let mut looks = asks_where();
    looks.hears(at(10), &tells(&[of_one(AT), host_at("desk", 7)]));
    assert_eq!(looks.until(at(9_000)).1.unwrap().2, Err(NotFound::Silent));
}

/// A record of `One` of `kind`, and its data.
fn raw(records: &[(u8, &[u8])]) -> Vec<u8> {
    let mut message = vec![0, 0, 0x84, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    message[7] = u8::try_from(records.len()).unwrap();
    for (kind, data) in records {
        message.extend(b"\x03One\x05_http\x04_tcp\x05local\x00");
        message.extend([0, *kind, 0x80, 1, 0, 0, 0, 120]);
        message.extend(u16::try_from(data.len()).unwrap().to_be_bytes());
        message.extend(*data);
    }
    message
}

/// A host of another name is for a server of DNS: its name is the answer, and nobody here is asked for it.
#[test]
fn a_service_on_a_host_elsewhere_has_its_name() {
    let mut looks = asks_where();
    let place = b"\x00\x00\x00\x00\x01\xBB\x03www\x07example\x03com\x00";
    looks.hears(at(10), &raw(&[(33, place), (16, b"\x00")]));
    let (all, end) = looks.until(at(10));
    assert_eq!(all.len(), 0);
    let (_, notes, end) = end.unwrap();
    assert_eq!(end, Ok(()));
    let Some((Host::Elsewhere(host), 443)) = notes.place() else {
        panic!("{:?}", notes.place());
    };
    assert!(host.is("www.example.com"));
    assert_eq!(texts(notes), (vec![], Rest::None));
}

/// What is beyond the room for texts, or is cut, is not given, and the answer says so.
#[test]
fn of_long_texts_the_whole_ones_are_kept() {
    let place = b"\x00\x00\x00\x00\x00\x50\x01a\x01b\x00";
    let long = [
        &[200][..],
        &[b'x'; 200],
        &[150],
        &[b'y'; 150],
        &[100],
        &[b'z'; 100],
    ]
    .concat();
    for (said, lengths, rest) in [
        (&long[..], &[200, 150][..], Rest::Some),
        (&long[..352], &[200, 150], Rest::None),
        (b"\x01a\x09b", &[1], Rest::Some),
        (b"", &[], Rest::None),
    ] {
        let mut looks = asks_where();
        looks.hears(at(10), &raw(&[(33, place), (16, said)]));
        let (texts, kept) = texts(looks.until(at(10)).1.unwrap().1);
        let found: Vec<_> = texts.iter().map(Vec::len).collect();
        assert_eq!((&found[..], kept), (lengths, rest));
    }
}

/// Given up, the notes come back, and another question is heard; one that goes on is not put aside.
#[test]
fn a_question_is_given_up_with_its_notes() {
    let mut looks = lists::<7>();
    let other = notes();
    let other = looks.finder.asks(at(10), other).unwrap_err();
    assert!(looks.finder.gives_up().is_some());
    assert!(looks.finder.rests() && looks.finder.deadline().is_none());
    other.host_of(label("desk"));
    looks.finder.asks(at(10), other).unwrap();
    assert!(!looks.finder.rests());
    // A question to us says nothing of others.
    let asked = told(Purpose::Asks, |letter| {
        letter
            .ask(LocalName::Host(label("desk")), Answer::ToAll)
            .unwrap();
        let record = host_at("desk", 7);
        letter
            .tell(Section::Authorities, &record, record.life())
            .unwrap();
    });
    looks.hears(at(20), &asked);
    assert_eq!(looks.until(at(9_000)).1.unwrap().2, Err(NotFound::Silent));
}
