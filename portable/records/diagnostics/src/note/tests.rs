use std::vec::Vec;

use super::*;
use crate::path::{DiagPath, DiagnosticPath};
use crate::record::{self, DecodeError, Record};

fn encode(note: &Note<'_>) -> Vec<u8> {
    let mut bytes = Vec::new();
    record::encode(&Record::Note(*note), |chunk| {
        bytes.extend_from_slice(chunk);
        Ok::<_, ()>(())
    })
    .unwrap();
    bytes
}

fn decode(bytes: &[u8]) -> Result<Note<'_>, DecodeError> {
    match record::decode(bytes)? {
        Record::Note(note) => Ok(note),
        other @ Record::PreviousPanic(_) => panic!("not a note: {other:?}"),
    }
}

#[test]
fn every_topic_round_trips_with_a_full_set_of_values() {
    for &topic in ALL_TOPICS {
        let mut note = Note::new(topic);
        note.count = topic.word_count() as u8;
        for (index, word) in note.words.iter_mut().take(topic.word_count()).enumerate() {
            *word = 0x1000_0000 + index as u32;
        }
        note.name_count = topic.name_count() as u8;
        note.name_bytes = (topic.name_count() * 4) as u8;
        for name in note.names.iter_mut().take(topic.name_count()) {
            *name = "Name";
        }
        let bytes = encode(&note);
        assert_eq!(decode(&bytes), Ok(note), "{topic:?}");
        // Every strict prefix is an incomplete record, never a different one.
        for cut in 0..bytes.len() {
            assert_eq!(
                decode(&bytes[..cut]),
                Err(DecodeError::Truncated),
                "{topic:?} {cut}"
            );
        }
        let mut trailing = bytes.clone();
        trailing.push(0);
        assert_eq!(decode(&trailing), Err(DecodeError::Payload), "{topic:?}");
    }
}

#[test]
fn a_typed_constructor_keeps_each_value_in_its_field() {
    let note = Note::fatal_fail(1, crate::name!("RingSample"));
    assert_eq!(note.topic, Topic::FatalFail);
    assert_eq!(note.names(), ["RingSample"]);
    assert_eq!(note.words(), [1]);
    let note = Note::stack_guard(1, u32::MAX - 1, u32::MAX);
    assert_eq!(note.topic, Topic::StackGuard);
    assert!(note.names().is_empty());
    assert_eq!(note.words(), [1, u32::MAX - 1, u32::MAX]);
}

#[test]
fn an_unknown_topic_or_a_wrong_count_is_an_error_not_a_note() {
    let known = encode(&Note::stack_guard(1, 2, 3));
    let mut unknown = known.clone();
    unknown[1..3].copy_from_slice(&0xfff0_u16.to_le_bytes());
    assert_eq!(decode(&unknown), Err(DecodeError::UnknownRecord));
    let mut fewer = known.clone();
    fewer[3] -= 1;
    assert_eq!(decode(&fewer), Err(DecodeError::Payload));
    // A name where the topic has none.
    let mut named = known;
    named[4] = 1;
    named.extend([1, b'x']);
    assert_eq!(decode(&named), Err(DecodeError::Payload));
}

#[test]
fn a_count_past_the_note_arrays_is_refused_when_read() {
    // Seven names declared, six sent: the count alone is refused.
    let mut bytes = encode(&Note::fatal_fail(0, crate::name!("step")));
    bytes[4] = 1 + MAX_NAMES as u8;
    for _ in 0..MAX_NAMES - 1 {
        bytes.extend([1, b'x']);
    }
    assert_eq!(decode(&bytes), Err(DecodeError::Payload));
}

#[test]
fn names_beyond_their_limits_are_refused_when_read() {
    let mut bytes = encode(&Note::fatal_fail(0, crate::name!("Full")));
    // Same record with the name longer than a name may be.
    let name_at = bytes.len() - 5;
    bytes[name_at] = (MAX_NAME + 1) as u8;
    bytes.extend(core::iter::repeat_n(b'x', MAX_NAME));
    assert_eq!(decode(&bytes), Err(DecodeError::Payload));
    let mut text = encode(&Note::fatal_fail(0, crate::name!("Full")));
    let last = text.len() - 1;
    text[last] = 0xff;
    assert_eq!(decode(&text), Err(DecodeError::Payload));
}

/// A value whose path is the names it lists.
struct Pair(&'static [&'static str]);

impl DiagnosticPath for Pair {
    fn push_path(&self, path: &mut DiagPath) {
        for name in self.0 {
            path.name(name);
        }
    }
}

#[test]
fn a_result_names_its_side_before_the_value() {
    let ok: Result<Pair, Pair> = Ok(Pair(&["A"]));
    let err: Result<Pair, Pair> = Err(Pair(&["B", "C"]));
    assert_eq!(DiagPath::of(&ok).names(), ["Ok", "A"]);
    assert_eq!(DiagPath::of(&err).names(), ["Err", "B", "C"]);
}

#[cfg(feature = "render")]
mod render {
    use super::*;
    use crate::note::Field;

    fn text(note: &Note<'_>) -> std::string::String {
        let mut text = std::string::String::new();
        crate::render::note(note, &mut text).unwrap();
        text
    }

    #[test]
    fn every_layout_consumes_exactly_the_words_and_names_its_topic_declares() {
        for &topic in ALL_TOPICS {
            let (_, fields) = topic.layout();
            let words = fields
                .iter()
                .filter(|(_, field)| !matches!(*field, Field::Name))
                .count();
            let names = fields
                .iter()
                .filter(|(_, field)| matches!(*field, Field::Name))
                .count();
            assert_eq!(
                (words, names),
                (topic.word_count(), topic.name_count()),
                "{topic:?}"
            );
        }
    }

    #[test]
    fn notes_print_the_lines_the_firmware_used_to_format() {
        assert_eq!(
            text(&Note::stack_guard(1, 0xab, 0x4000_0010)),
            "OPEN_RADIO_HIL stack_guard hart=1 control=000000ab address=40000010"
        );
        assert_eq!(
            text(&Note::fatal_irq_pending(1, 2, 3, 4, 5, 0xffff_ffff)),
            "fatal irq_pending words=00000001,00000002,00000003,00000004,00000005,ffffffff"
        );
        assert_eq!(
            text(&Note::fatal_trap_vectors(
                42,
                0x5013_1378,
                0x2f00_6003,
                0x2f00_b400
            )),
            "fatal trap_vectors start=42 mepc=50131378 mtvec=2f006003 mtvt=2f00b400"
        );
        assert_eq!(
            text(&Note::fatal_start(1, 42)),
            "fatal start hart=1 number=42"
        );
        assert_eq!(
            text(&Note::fatal_fail(0, crate::name!("RetainedOwnerLost"))),
            "OPEN_RADIO_HIL runtime=FAIL boot=previous hart=0 reason=RetainedOwnerLost"
        );
        assert_eq!(
            text(&Note::diag_lost(12)),
            "OPEN_RADIO_HIL diag-lost bytes=12"
        );
    }
}
#[test]
fn a_longest_name_keeps_every_utf8_byte() {
    let note = Note::fatal_fail(u32::MAX, crate::name!("éééééééééééééééééééééééééééééééé"));
    assert_eq!(
        note.names().iter().map(|name| name.len()).sum::<usize>(),
        MAX_NAME
    );
    assert!(!note.overflowed());
    assert_eq!(decode(&encode(&note)), Ok(note));
}
