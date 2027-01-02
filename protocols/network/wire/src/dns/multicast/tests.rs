extern crate std;

use std::vec;
use std::vec::Vec;

use super::*;

const PAGES: ServiceKind<'_> = match ServiceKind::new("_http", Over::Tcp) {
    Some(kind) => kind,
    None => panic!("a kind of service"),
};
const LAMP: Label<'_> = label("lamp");
/// A service's own name may have a dot and a space.
const SHOWN: Label<'_> = label("My Lamp v1.0");
const TEXTS: Texts<'_> = match Texts::new(&["path=/"]) {
    Some(texts) => texts,
    None => panic!("short texts"),
};
const SERVICE: LocalName<'_> = LocalName::Service(SHOWN, PAGES);

const ADDRESS: Record<'_> = Record {
    name: LocalName::Host(LAMP),
    data: Data::Address(Ipv4Address::new([192, 0, 2, 1])),
};
const THERE: Record<'_> = Record {
    name: LocalName::Kind(PAGES),
    data: Data::There(SERVICE),
};
const AT: Record<'_> = Record {
    name: SERVICE,
    data: Data::At {
        host: LAMP,
        port: 80,
    },
};
const SAYS: Record<'_> = Record {
    name: SERVICE,
    data: Data::Texts(TEXTS),
};
const KIND: Record<'_> = Record {
    name: LocalName::EveryKind,
    data: Data::There(LocalName::Kind(PAGES)),
};
const ALL: [Record<'_>; 5] = [ADDRESS, THERE, AT, SAYS, KIND];

const fn label(text: &str) -> Label<'_> {
    match Label::new(text.as_bytes()) {
        Some(label) => label,
        None => panic!("a label"),
    }
}

/// What `write` writes for `readers`.
fn letter(readers: Readers, purpose: Purpose, write: impl FnOnce(&mut Letter<'_>)) -> Vec<u8> {
    let mut octets = vec![0xAA; LONGEST];
    let mut letter = Letter::begin(&mut octets, readers).unwrap();
    write(&mut letter);
    let length = letter.finish(purpose);
    octets.truncate(length);
    octets
}

fn message_of(records: &[Record<'_>]) -> Vec<u8> {
    letter(Readers::Hosts, Purpose::Tells, |letter| {
        for record in records {
            letter
                .tell(Section::Answers, record, record.life())
                .unwrap();
        }
    })
}

/// Whether `told` is this record, by its name too.
fn says(told: &Told<'_>, record: &Record<'_>) -> bool {
    told.is_of(&Sought::of(record.name)) && told.says(record)
}

/// RFC 6762, 8.1, 8.2, 18: a question for all there is of the name, by which the asker takes an answer alone, and what it
/// would like to say behind it, whose name is a word of two octets.
#[test]
fn a_probe_lies_as_the_standard_has_it() {
    let probe = letter(Readers::Hosts, Purpose::Asks, |letter| {
        letter.ask(ADDRESS.name, Answer::ToTheAsker).unwrap();
        letter
            .tell(Section::Authorities, &ADDRESS, ADDRESS.life())
            .unwrap();
    });
    let expected: &[&[u8]] = &[
        &[0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0],
        b"\x04lamp\x05local\x00",
        &[0, 255, 0x80, 1],
        &[0xC0, 12, 0, 1, 0, 1, 0, 0, 0, 120, 0, 4, 192, 0, 2, 1],
    ];
    assert_eq!(probe, expected.concat());
}

/// RFC 6763, 4 and 6; RFC 2782; RFC 6762, 10 and 18.13 and 18.14: the own records have their bit, the shared ones not, and
/// each end of a name that was there is a word.
#[test]
fn what_a_host_has_lies_as_the_standards_have_it() {
    let message = message_of(&[THERE, AT, SAYS]);
    let expected: &[&[u8]] = &[
        &[0, 0, 0x84, 0, 0, 0, 0, 3, 0, 0, 0, 0],
        b"\x05_http\x04_tcp\x05local\x00",
        &[0, 12, 0, 1, 0, 0, 0x11, 0x94, 0, 15],
        b"\x0cMy Lamp v1.0\xC0\x0C",
        &[0xC0, 40, 0, 33, 0x80, 1, 0, 0, 0, 120, 0, 13],
        b"\x00\x00\x00\x00\x00\x50\x04lamp\xC0\x17",
        &[0xC0, 40, 0, 16, 0x80, 1, 0, 0, 0x11, 0x94, 0, 7],
        b"\x06path=/",
    ];
    assert_eq!(message, expected.concat());
}

/// RFC 6762, 6.1; RFC 4034, 4.1.2: kind 1 is the second bit, 16 is the first of the third octet, 33 the second of the fifth.
#[test]
fn what_a_name_has_not_is_said_by_what_it_has() {
    let none = |name, only| Record {
        name,
        data: Data::Only(only),
    };
    let host = message_of(&[none(ADDRESS.name, Only::Address)]);
    assert_eq!(
        host[12 + 12..],
        [0, 47, 0x80, 1, 0, 0, 0, 120, 0, 5, 0xC0, 12, 0, 1, 0x40]
    );
    let service = message_of(&[none(SERVICE, Only::Service)]);
    assert_eq!(service[service.len() - 7..], [0, 5, 0, 0, 0x80, 0, 0x40]);
    assert!(Message::parse(&service).is_ok());
}

#[test]
fn what_is_told_is_read_again() {
    let message = message_of(&ALL);
    let read = Message::parse(&message).unwrap();
    assert_eq!(
        (read.purpose(), read.more()),
        (Purpose::Tells, More::Nothing)
    );
    assert_eq!(read.records().count(), ALL.len());
    for (at, told) in read.records().enumerate() {
        for (of, record) in ALL.iter().enumerate() {
            assert_eq!(says(&told, record), at == of, "{at} {of}");
        }
        assert_eq!(
            (told.section, told.life),
            (Section::Answers, ALL[at].life())
        );
        assert_eq!(told.whose, ALL[at].whose());
        assert_eq!(told.stands_to(&ALL[at]), Ordering::Equal);
    }
}

/// RFC 6762, 6: a question is answered by its name, its kind and its class, where "any" is each; of a name case says
/// nothing.
#[test]
fn a_question_is_for_the_records_that_it_names() {
    let asks = |kind: u16, class: u16| {
        let mut message = vec![0, 7, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        message.extend(b"\x0cMY LAMP V1.0\x05_HTTP\x04_tcp\x05LOCAL\x00");
        message.extend(kind.to_be_bytes());
        message.extend(class.to_be_bytes());
        let read = Message::parse(&message).unwrap();
        assert_eq!(read.id(), 7);
        let [asked] = read.questions().collect::<Vec<_>>()[..] else {
            panic!("one question");
        };
        (
            ALL.map(|record| asked.names(&Sought::of(record.name)) && asked.asks_for(&record)),
            asked.names(&Sought::of(SERVICE)),
            asked.answer,
        )
    };
    let none = [false; 5];
    assert_eq!(
        asks(33, 1),
        ([false, false, true, false, false], true, Answer::ToAll)
    );
    assert_eq!(
        asks(255, 0x8001),
        ([false, false, true, true, false], true, Answer::ToTheAsker)
    );
    assert_eq!(asks(16, 255).0, [false, false, false, true, false]);
    assert_eq!(
        asks(28, 1),
        (none, true, Answer::ToAll),
        "a kind that it has not"
    );
    assert_eq!(asks(33, 3), (none, false, Answer::ToAll), "another class");
}

/// A name of labels is no text: what has a dot in its first label is not what has one label more (RFC 6763, 4.3).
#[test]
fn a_dot_in_a_label_parts_nothing() {
    let message = message_of(&[Record {
        name: LocalName::Service(label("a.b"), PAGES),
        data: Data::Texts(Texts::NONE),
    }]);
    let read = Message::parse(&message).unwrap();
    let told = read.records().next().unwrap();
    assert!(told.is_of(&Sought::of(LocalName::Service(label("A.B"), PAGES))));
    assert!(!told.is_of(&Sought::of(LocalName::Service(label("a"), PAGES))));
    // No text at all is one empty text.
    assert_eq!(message[message.len() - 3..], [0, 1, 0]);
}

/// RFC 6762, 8.2, with its own two addresses: the octets count as numbers without a sign; then the kind, before the data;
/// and what ends first is the earlier.
#[test]
fn the_later_of_two_who_want_a_name_is_told() {
    let address = |last: [u8; 2]| Record {
        data: Data::Address(Ipv4Address::new([169, 254, last[0], last[1]])),
        ..ADDRESS
    };
    let (earlier, later) = (address([99, 200]), address([200, 50]));
    let stands = |theirs: Record<'_>, ours: Record<'_>| {
        let message = message_of(&[theirs]);
        let read = Message::parse(&message).unwrap();
        read.records().next().unwrap().stands_to(&ours)
    };
    assert_eq!(stands(earlier, later), Ordering::Less);
    assert_eq!(stands(later, earlier), Ordering::Greater);
    assert_eq!(stands(later, later), Ordering::Equal);
    assert_eq!(stands(AT, SAYS), Ordering::Greater, "33 is more than 16");
    let longer = Record {
        data: Data::Texts(Texts::new(&["path=/", "a"]).unwrap()),
        ..SAYS
    };
    assert_eq!(stands(longer, SAYS), Ordering::Greater);
    // The names in a record's data are compared whole, and not as the words that stand for them.
    let message = message_of(&[THERE, AT]);
    let read = Message::parse(&message).unwrap();
    assert_eq!(
        read.records().nth(1).unwrap().stands_to(&AT),
        Ordering::Equal
    );
    let other_host = Record {
        data: Data::At {
            host: label("lamq"),
            port: 80,
        },
        ..AT
    };
    assert_eq!(
        read.records().nth(1).unwrap().stands_to(&other_host),
        Ordering::Less
    );
}

/// RFC 6762, 7.1.
#[test]
fn an_answer_is_known_for_half_of_its_life() {
    assert!(Life::OF_A_HOST.is_half_of(Life::OF_A_HOST));
    assert!(Life(60).is_half_of(Life::OF_A_HOST));
    assert!(!Life(59).is_half_of(Life::OF_A_HOST));
}

/// RFC 6762, 6.7 and 18.14: the number and the question again, no record replaces another, none lives longer than ten
/// seconds, and the host of a service is whole.
#[test]
fn one_who_asks_as_of_a_server_is_answered_so() {
    let mut asks = vec![0x12, 0x34, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    asks.extend(b"\x0cMy Lamp v1.0\x05_http\x04_tcp\x05local\x00\x00\x21\x00\x01");
    let read = Message::parse(&asks).unwrap();
    let asked = read.questions().next().unwrap();
    let answer = letter(Readers::OneWhoAsked(read.id()), Purpose::Tells, |letter| {
        letter.repeat(&asked).unwrap();
        letter.tell(Section::Answers, &AT, AT.life()).unwrap();
        letter
            .tell(Section::Additionals, &ADDRESS, Life(3))
            .unwrap();
    });
    assert_eq!(answer[..12], [0x12, 0x34, 0x84, 0, 0, 1, 0, 1, 0, 0, 0, 1]);
    assert_eq!(answer[12..asks.len()], asks[12..]);
    assert_eq!(
        answer[asks.len()..],
        [
            &[0xC0, 12, 0, 33, 0, 1, 0, 0, 0, 10, 0, 18][..],
            b"\x00\x00\x00\x00\x00\x50\x04lamp\x05local\x00",
            &[0xC0, 65, 0, 1, 0, 1, 0, 0, 0, 3, 0, 4, 192, 0, 2, 1],
        ]
        .concat()
    );
}

/// What does not fit leaves what is there as it was, and a shorter one may follow.
#[test]
fn a_record_without_room_is_left_out_whole() {
    let whole = message_of(&[THERE, ADDRESS]).len();
    for room in 0..=whole {
        let mut octets = vec![0; room];
        let Ok(mut letter) = Letter::begin(&mut octets, Readers::Hosts) else {
            assert!(room < 12);
            continue;
        };
        let told = [THERE, ADDRESS, KIND].map(|record| {
            letter
                .tell(Section::Answers, &record, record.life())
                .is_ok()
        });
        let length = letter.finish(Purpose::Tells);
        let fits = [THERE, ADDRESS, KIND].into_iter().zip(told);
        let fits: Vec<_> = fits
            .filter_map(|(record, told)| told.then_some(record))
            .collect();
        assert_eq!(octets[..length], message_of(&fits), "{room}");
    }
}

/// RFC 6762, 18.3 and 18.11; and no octets are read that are not there, nor a name without an end.
#[test]
fn what_is_no_message_is_not_read() {
    let message = message_of(&ALL);
    for length in 0..message.len() {
        assert_eq!(
            Message::parse(&message[..length]).err(),
            Some(NoMessage),
            "{length}"
        );
    }
    for (at, value) in [(2, 0x08), (3, 3)] {
        let mut another = message.clone();
        another[at] |= value;
        assert_eq!(Message::parse(&another).err(), Some(NoMessage));
    }
    // A name that leads to itself, and a pointer that fills less than its record.
    let ring = [0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0xC0, 12, 0, 1, 0, 1];
    assert_eq!(Message::parse(&ring).err(), Some(NoMessage));
    let mut loose = message_of(&[THERE]);
    let length = loose.len();
    loose.push(0);
    loose[length - 16] += 1;
    assert_eq!(Message::parse(&loose).err(), Some(NoMessage));
}

/// One of a kind that nobody here knows hides none beside it (RFC 6762, 6.1).
#[test]
fn a_record_of_another_kind_is_passed_over() {
    let mut message = vec![0, 0, 0x84, 0, 0, 0, 0, 2, 0, 0, 0, 0];
    message.extend(b"\x01x\x00\x00\x2F\x80\x01\x00\x00\x00\x78\x00\x03\xFF\xFF\xFF");
    message
        .extend(b"\x04lamp\x05local\x00\x00\x01\x80\x01\xFF\xFF\xFF\xFF\x00\x04\xC0\x00\x02\x01");
    let read = Message::parse(&message).unwrap();
    let told = read.records().nth(1).unwrap();
    assert!(says(&told, &ADDRESS));
    // RFC 2181, 8.
    assert_eq!(told.life, Life::GONE);
}

#[test]
fn what_a_program_names_is_checked() {
    assert!(Label::new(b"").is_none() && Label::new(&[b'a'; 64]).is_none());
    assert!(Label::new(&[b'a'; 63]).is_some());
    for wrong in ["http", "_", "_sixteen-letters-", "_a.b", "_a b"] {
        assert!(ServiceKind::new(wrong, Over::Udp).is_none(), "{wrong}");
    }
    let long = [b'a'; 256];
    let long = core::str::from_utf8(&long).unwrap();
    assert!(Texts::new(&[long]).is_none());
    assert!(Texts::new(&[&long[..200], &long[..200]]).is_none());
}

/// A list of sixty services that its asker knows is read whole; questions that all lead to one long name, and names that lead
/// through each other, are let go: no message is walked for longer than it is worth.
#[test]
fn a_message_that_was_made_to_be_walked_is_not_read() {
    let names: Vec<_> = (0..60).map(|nth| std::format!("Light {nth}")).collect();
    let known = letter(Readers::Hosts, Purpose::Asks, |letter| {
        letter.ask(LocalName::Kind(PAGES), Answer::ToAll).unwrap();
        for name in &names {
            let data = Data::There(LocalName::Service(label(name), PAGES));
            letter
                .tell(
                    Section::Answers,
                    &Record { data, ..THERE },
                    Life::OF_ANOTHER,
                )
                .unwrap();
        }
    });
    assert!(known.len() > 1_400);
    assert_eq!(Message::parse(&known).unwrap().records().count(), 60);

    let walked = |name: &[u8], count: u16, next: fn(u16) -> u16| {
        let mut message = vec![0; 12];
        message.extend(name);
        message.extend([0, 1, 0, 1]);
        for nth in 0..count {
            message.extend((0xC000 | next(nth)).to_be_bytes());
            message.extend([0, 1, 0, 1]);
        }
        message[4..6].copy_from_slice(&(count + 1).to_be_bytes());
        Message::parse(&message).is_ok()
    };
    let long: Vec<u8> = [[63; 64], [63; 64], [63; 64]]
        .concat()
        .into_iter()
        .chain([0])
        .collect();
    assert!(walked(&long, 4, |_| 12));
    assert!(!walked(&long, 100, |_| 12));
    // Each leads to the one before it.
    let next = |nth| if nth == 0 { 12 } else { 21 + 6 * (nth - 1) };
    assert!(walked(b"\x03ab.\x00", 20, next));
    assert!(!walked(b"\x03ab.\x00", 200, next));
}
