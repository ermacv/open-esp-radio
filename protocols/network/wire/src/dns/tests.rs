use std::vec::Vec;

use super::*;

extern crate std;

const WWW: Name<'_> = match Name::new("www.example.com") {
    Ok(name) => name,
    Err(_) => panic!("a name"),
};
const ASKED: Question<'_> = Question {
    id: 0x1234,
    name: WWW,
};

fn labels(name: &str) -> Vec<u8> {
    let mut octets = Vec::new();
    for label in name.split('.') {
        octets.push(u8::try_from(label.len()).unwrap());
        octets.extend(label.as_bytes());
    }
    octets.push(0);
    octets
}

/// A response to [`ASKED`] with these flags and answer records.
fn response(flags: u16, records: &[Vec<u8>]) -> Vec<u8> {
    let mut message = std::vec![0x12, 0x34];
    message.extend(flags.to_be_bytes());
    message.extend([0, 1, 0, u8::try_from(records.len()).unwrap(), 0, 0, 0, 0]);
    message.extend(labels("www.example.com"));
    message.extend([0, 1, 0, 1]);
    message.extend(records.iter().flatten());
    message
}

fn record(owner: &[u8], kind: u8, life: u32, data: &[u8]) -> Vec<u8> {
    let mut record = owner.to_vec();
    record.extend([0, kind, 0, 1]);
    record.extend(life.to_be_bytes());
    record.extend(u16::try_from(data.len()).unwrap().to_be_bytes());
    record.extend(data);
    record
}

/// RFC 1035, 4.1, its pictures by hand.
#[test]
fn a_question_is_written_as_the_document_draws_it() {
    let mut octets = [0xAA; LONGEST_QUESTION];
    let mut writer = Writer::new(&mut octets);
    ASKED.write(&mut writer).unwrap();
    let length = writer.written();
    assert_eq!(length, ASKED.length().get());
    let mut expected = std::vec![0x12, 0x34, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 1];
    expected.extend(b"\x03www\x07example\x03com\x00\x00\x01\x00\x01");
    // OPT: the root, 41, 1 232, nothing more.
    expected.extend([0, 0, 41, 0x04, 0xD0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(octets[..length], expected);
}

#[test]
fn the_longest_name_is_the_longest_question() {
    let label = "a".repeat(63);
    let text = [&label[..], &label, &label, &label[..61]].join(".");
    assert_eq!(text.len(), TEXT);
    let name = Name::new(&text).unwrap();
    let mut kept = KeptName::NONE;
    kept.keep(name);
    assert!(kept.name().is(&text));
    kept.keep(WWW);
    assert!(kept.name().is("www.example.com"));
    kept.keep(name);
    assert!(kept.name().is(&text));
    let question = Question { id: 0, name };
    assert_eq!(question.length().get(), LONGEST_QUESTION);
    let mut room = [0; LONGEST_QUESTION];
    question.write(&mut Writer::new(&mut room)).unwrap();
    question
        .write(&mut Writer::new(&mut room[1..]))
        .unwrap_err();
}

#[test]
fn what_is_no_host_s_name_is_refused() {
    for (text, why) in [
        ("", NameRefused::Length),
        (".", NameRefused::Length),
        (&"a.".repeat(128)[..255], NameRefused::Length),
        ("a..b", NameRefused::Label),
        (".a", NameRefused::Label),
        ("a.b..", NameRefused::Label),
        ("-a.b", NameRefused::Label),
        ("a-.b", NameRefused::Label),
        ("a.b-", NameRefused::Label),
        (&"a".repeat(64), NameRefused::Label),
        ("a b", NameRefused::Octet),
        ("bücher.example", NameRefused::Octet),
        ("192.0.2.1", NameRefused::Address),
        ("1", NameRefused::Address),
    ] {
        assert_eq!(Name::new(text).unwrap_err(), why, "{text}");
    }
    for text in ["router", "1.a", "a.b1", "_x.a-b.", "3com.com"] {
        Name::new(text).unwrap();
    }
    assert!(Name::new("printer.Local.").unwrap().ends_in("local"));
    assert!(!Name::new("local.example").unwrap().ends_in("local"));
}

/// An alias and its address, the names compressed as servers do it: the
/// question's name lies at 12, `example.com` at 16, and the alias's at 45.
#[test]
fn answers_are_read_through_compressed_names() {
    let message = response(
        0x8180,
        &[
            record(&[0xC0, 12], 5, 300, b"\x03cdn\xC0\x10"),
            record(&[0xC0, 45], 1, 60, &[192, 0, 2, 7]),
            record(&labels("WWW.Example.com"), 28, 1, &[0; 16]),
        ],
    );
    let response = Response::parse(&message, &ASKED).unwrap();
    assert_eq!(response.code(), ResponseCode::NoError);
    assert!(!response.is_truncated());
    let answers: Vec<_> = response.answers().map(Result::unwrap).collect();
    let [alias, address, other] = answers[..] else {
        panic!("three: {answers:?}");
    };
    assert!(alias.owner.is(WWW));
    assert_eq!((alias.life, address.life), (300, 60));
    let Says::Alias(to) = alias.says else {
        panic!("{alias:?}");
    };
    assert!(to.is(Name::new("cdn.example.com").unwrap()));
    assert!(address.owner.is_that(&to));
    assert!(!address.owner.is(WWW));
    assert!(matches!(address.says, Says::Address(at) if at.octets() == [192, 0, 2, 7]));
    assert!(other.owner.is(WWW), "case says nothing");
    assert!(matches!(other.says, Says::Another));
}

/// RFC 5452, 9.1: each attribute of the question that a response has.
#[test]
fn a_response_to_another_question_is_no_answer() {
    let right = response(0x8180, &[]);
    Response::parse(&right, &ASKED).unwrap();
    // The identifier; QR; the opcode; two questions; a letter; the type; the class.
    for (at, octet) in [
        (1, 0),
        (2, 0x01),
        (2, 0x91),
        (5, 2),
        (13, b'v'),
        (30, 28),
        (32, 3),
    ] {
        let mut wrong = right.clone();
        wrong[at] = octet;
        let refused = Response::parse(&wrong, &ASKED).unwrap_err();
        assert_eq!(refused, NoAnswer::Another, "{at}");
    }
    for length in 0..right.len() {
        let refused = Response::parse(&right[..length], &ASKED).unwrap_err();
        assert_eq!(refused, NoAnswer::Broken, "{length}");
    }
}

#[test]
fn a_name_that_points_on_or_to_itself_or_is_too_long_is_broken() {
    for owner in [
        // To itself, on, to the run that it is of, and a reserved kind.
        &[0xC0, 33][..],
        &[0xC0, 40],
        &[1, b'a', 0xC0, 33],
        &[0x80, 0],
        &[0x40, 0],
    ] {
        let message = response(0x8180, &[record(owner, 1, 60, &[192, 0, 2, 7])]);
        let mut answers = Response::parse(&message, &ASKED).unwrap().answers();
        assert_eq!(answers.next().unwrap().unwrap_err(), NoAnswer::Broken);
        assert!(answers.next().is_none(), "nothing is read behind it");
    }
    // 193 octets, and what it points to has 193 again.
    let first = labels(&[&"a".repeat(63)[..]; 3].join("."));
    let mut second = std::vec![63];
    second.extend([b'b'; 63]);
    second.extend([0xC0, 33]);
    let message = response(
        0x8180,
        &[
            record(&first, 1, 60, &[192, 0, 2, 7]),
            record(&second, 1, 60, &[192, 0, 2, 7]),
        ],
    );
    let answers: Vec<_> = Response::parse(&message, &ASKED)
        .unwrap()
        .answers()
        .collect();
    assert!(answers[0].is_ok());
    assert_eq!(*answers[1].as_ref().unwrap_err(), NoAnswer::Broken);
}

/// A name that is pointers alone, each to the one before it: 127 of them may stand before as many labels, and no name has more.
#[test]
fn a_name_through_more_pointers_than_it_may_have_labels_is_broken() {
    for (pointers, reads) in [(127_usize, true), (128, false)] {
        // The first stands for the question's name, in the data of a record that nobody asked.
        let first = 33 + 1 + 10;
        let mut chain = std::vec![0xC0, 12];
        for nth in 1..pointers {
            let to = u16::try_from(first + 2 * (nth - 1)).unwrap() | 0xC000;
            chain.extend(to.to_be_bytes());
        }
        let owner = chain.split_off(chain.len() - 2);
        let message = response(
            0x8180,
            &[
                record(&[0], 16, 60, &chain),
                record(&owner, 1, 60, &[192, 0, 2, 7]),
            ],
        );
        let answers: Vec<_> = Response::parse(&message, &ASKED)
            .unwrap()
            .answers()
            .collect();
        assert!(answers[0].is_ok());
        match &answers[1] {
            Ok(answer) => assert!(reads && answer.owner.is(WWW), "{pointers}"),
            Err(why) => assert!(!reads && *why == NoAnswer::Broken, "{pointers}"),
        }
    }
}

/// No octet of a response makes the reader fail otherwise than by saying so, and its
/// work has an end.
#[test]
fn any_octets_are_read_to_an_end() {
    let right = response(
        0x8180,
        &[
            record(&[0xC0, 12], 5, 300, b"\x03cdn\xC0\x10"),
            record(&[0xC0, 45], 1, 60, &[192, 0, 2, 7]),
        ],
    );
    for at in 0..right.len() {
        for octet in 0..=255 {
            let mut message = right.clone();
            message[at] = octet;
            if let Ok(response) = Response::parse(&message, &ASKED) {
                for answer in response.answers().flatten() {
                    let _ = answer.owner.is(WWW);
                    if let Says::Alias(alias) = answer.says {
                        let _ = alias.is_that(&answer.owner);
                    }
                }
            }
        }
    }
}

/// RFC 2181, 8.
#[test]
fn a_life_past_the_greatest_is_none() {
    for (life, read) in [(0x7FFF_FFFF, 0x7FFF_FFFF), (0x8000_0000, 0), (u32::MAX, 0)] {
        let message = response(0x8180, &[record(&[0xC0, 12], 1, life, &[192, 0, 2, 7])]);
        let mut answers = Response::parse(&message, &ASKED).unwrap().answers();
        assert_eq!(answers.next().unwrap().unwrap().life, read);
    }
}
