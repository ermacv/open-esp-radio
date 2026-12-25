use super::*;
use std::{format, vec, vec::Vec};

fn encode(panic: &PreviousPanic<'_>) -> Vec<u8> {
    let mut bytes = Vec::new();
    Console::new(|chunk: &[u8]| {
        bytes.extend_from_slice(chunk);
        Ok::<_, ()>(())
    })
    .previous_panic(panic)
    .unwrap();
    bytes
}

/// A record an image sends, with nothing of its own to compare.
fn refused() -> Note<'static> {
    Note::runtime_fail(crate::name!("refused"))
}

fn line(bytes: &[u8]) -> &[u8] {
    bytes
        .strip_prefix(b"\r\n")
        .unwrap()
        .strip_suffix(b"\r\n")
        .unwrap()
}

fn raw_frame(tag: u8, payload: &[u8]) -> Vec<u8> {
    let mut raw = vec![0, 0, 0, 0, tag];
    raw.extend_from_slice(payload);
    let crc = raw.iter().fold(0xffff, |crc, &byte| checksum(crc, byte));
    raw.extend_from_slice(&crc.to_le_bytes());
    let mut frame = PREFIX.to_vec();
    for byte in raw {
        frame.extend_from_slice(format!("{byte:02x}").as_bytes());
    }
    frame
}

#[test]
fn crc_matches_ccitt_false_check_value() {
    assert_eq!(
        b"123456789"
            .iter()
            .fold(0xffff, |crc, &byte| checksum(crc, byte)),
        0x29b1
    );
}

#[test]
fn previous_panic_round_trip_keeps_every_field_and_message_presence() {
    for message in [None, Some(""), Some("panic: Привет\n\r\0")] {
        for pc in [None, Some(0), Some(u32::MAX)] {
            let panic = PreviousPanic {
                hart: 1,
                in_interrupt: pc.is_some(),
                interrupted_pc: pc,
                line: u32::MAX,
                column: 1234,
                file: "目录/паника.rs",
                message,
            };
            let wire = encode(&panic);
            let mut scratch = [0; MAX_PAYLOAD + 7];
            assert_eq!(
                decode(line(&wire), &mut scratch),
                Ok(Some((0, Record::PreviousPanic(panic))))
            );
        }
    }
    let panic = PreviousPanic {
        hart: 0,
        in_interrupt: false,
        interrupted_pc: None,
        line: 0,
        column: 0,
        file: &"f".repeat(48),
        message: Some(&"m".repeat(64)),
    };
    let wire = encode(&panic);
    assert_eq!(
        decode(line(&wire), &mut [0; MAX_PAYLOAD + 7]),
        Ok(Some((0, Record::PreviousPanic(panic))))
    );
}

#[test]
fn truncation_corruption_unknown_records_and_versions_return_errors() {
    let mut bytes = Vec::new();
    Console::new(|chunk: &[u8]| {
        bytes.extend_from_slice(chunk);
        Ok::<_, ()>(())
    })
    .note(&refused())
    .unwrap();
    let frame = line(&bytes).to_vec();
    assert_eq!(
        decode(&frame, &mut [0; MAX_PAYLOAD + 7]),
        Ok(Some((0, Record::Note(refused()))))
    );
    for end in PREFIX.len()..frame.len() {
        assert!(
            decode(&frame[..end], &mut [0; MAX_PAYLOAD + 7]).is_err(),
            "cut {end}"
        );
    }
    let mut corrupt = frame.clone();
    corrupt[PREFIX.len()] = b'1';
    assert_eq!(
        decode(&corrupt, &mut [0; MAX_PAYLOAD + 7]),
        Err(DecodeError::Checksum)
    );
    corrupt[PREFIX.len()] = b'z';
    assert_eq!(
        decode(&corrupt, &mut [0; MAX_PAYLOAD + 7]),
        Err(DecodeError::Hex)
    );
    // No record has tag 2.
    for tag in [0, 2, 4, 99] {
        assert_eq!(
            decode(&raw_frame(tag, &[0; 10]), &mut [0; MAX_PAYLOAD + 7]),
            Err(DecodeError::UnknownRecord)
        );
    }
    assert_eq!(
        decode(b"OER-DIAG:02", &mut [0; MAX_PAYLOAD + 7]),
        Err(DecodeError::Version)
    );
    assert_eq!(
        decode(b"ROM boot banner", &mut [0; MAX_PAYLOAD + 7]),
        Ok(None)
    );
}

#[test]
fn malformed_panic_payloads_never_panic_even_with_a_valid_checksum() {
    for length in 0..=MAX_PAYLOAD + 1 {
        for byte in 0..=255 {
            let mut payload = vec![0; length];
            if length > 1 {
                payload[1] = byte;
            }
            if length > 14 {
                payload[14] = byte;
            }
            if length > 15 {
                payload[15] = byte;
            }
            let _ = decode(&raw_frame(1, &payload), &mut [0; MAX_PAYLOAD + 7]);
        }
    }
    let mut payload = vec![0; 17];
    payload[14] = 1;
    payload[16] = 0xff;
    assert_eq!(
        decode(&raw_frame(1, &payload), &mut [0; MAX_PAYLOAD + 7]),
        Err(DecodeError::Payload)
    );
}

#[test]
fn failed_write_consumes_sequence_and_the_next_record_resynchronizes() {
    let mut bytes = Vec::new();
    let mut writes = 0;
    let mut console = Console::new(|chunk: &[u8]| {
        writes += 1;
        if writes == 3 {
            return Err(());
        }
        bytes.extend_from_slice(chunk);
        Ok(())
    });
    assert!(console.note(&refused()).is_err());
    console.note(&refused()).unwrap();
    let records = bytes
        .split(|&byte| byte == b'\n')
        .filter(|line| line.starts_with(PREFIX))
        .collect::<Vec<_>>();
    assert_eq!(records.len(), 2);
    assert!(
        decode(
            records[0].strip_suffix(b"\r").unwrap(),
            &mut [0; MAX_PAYLOAD + 7]
        )
        .is_err()
    );
    assert_eq!(
        decode(
            records[1].strip_suffix(b"\r").unwrap(),
            &mut [0; MAX_PAYLOAD + 7]
        ),
        Ok(Some((1, Record::Note(refused()))))
    );
}

#[test]
fn line_frames_remain_byte_identical_to_the_saved_stand_records() {
    for fixture in [
        include_str!("fixtures/previous-panic-static.txt"),
        include_str!("fixtures/previous-panic-formatted-irq.txt"),
    ] {
        let mut bytes = Vec::new();
        let mut console = Console::new(|part: &[u8]| {
            bytes.extend_from_slice(part);
            Ok::<_, ()>(())
        });
        let mut expected = Vec::new();
        for (sequence, line) in fixture.lines().enumerate() {
            let mut scratch = [0; MAX_PAYLOAD + 7];
            let (received, record) = decode(line.as_bytes(), &mut scratch).unwrap().unwrap();
            assert_eq!(received, sequence as u32);
            match record {
                Record::PreviousPanic(panic) => console.previous_panic(&panic).unwrap(),
                Record::Note(note) => console.note(&note).unwrap(),
            }
            expected.extend_from_slice(format!("\r\n{line}\r\n").as_bytes());
        }
        assert_eq!(bytes, expected);
    }
}

#[test]
fn the_longest_note_fits_the_line_bound() {
    // Every word and every name byte a note may carry: an application's
    // line at its budgets.
    let mut note = crate::Note::new(crate::note::Topic::Line);
    note.words = [u32::MAX; crate::note::MAX_WORDS];
    note.count = crate::note::MAX_WORDS as u8;
    note.names = ["abcdefghijklmnop"; crate::note::MAX_NAMES];
    note.name_count = crate::note::MAX_NAMES as u8;
    note.name_bytes = crate::note::MAX_NAME_BYTES as u8;
    let mut line = Vec::new();
    Console::new(|bytes: &[u8]| {
        line.extend_from_slice(bytes);
        Ok::<_, ()>(())
    })
    .note(&note)
    .unwrap();
    assert!(line.len() <= MAX_NOTE_LINE);
    assert!(line.starts_with(b"\r\nOER-DIAG:01") && line.ends_with(b"\r\n"));
}

#[test]
fn invalid_retained_text_writes_nothing_and_preserves_the_local_sequence() {
    use crate::record::{EncodeError, PanicTextError};
    let mut bytes = Vec::new();
    let mut console = Console::starting_at(
        |chunk: &[u8]| {
            bytes.extend_from_slice(chunk);
            Ok::<_, ()>(())
        },
        42,
    );
    let mut panic = PreviousPanic {
        hart: 0,
        in_interrupt: false,
        interrupted_pc: None,
        line: 1,
        column: 1,
        file: "valid.rs",
        message: None,
    };
    let file = "f".repeat(49);
    panic.file = &file;
    assert_eq!(
        console.previous_panic(&panic),
        Err(EncodeError::Input(PanicTextError::FileTooLong {
            bytes: 49
        }))
    );
    panic.file = "valid.rs";
    let message = "m".repeat(65);
    panic.message = Some(&message);
    assert_eq!(
        console.previous_panic(&panic),
        Err(EncodeError::Input(PanicTextError::MessageTooLong {
            bytes: 65
        }))
    );
    assert_eq!(console.sequence, 42);
    assert!(bytes.is_empty());
}

#[test]
fn a_panic_sink_error_retains_its_value_and_consumes_the_sequence() {
    let mut console = Console::starting_at(|_: &[u8]| Err("sink"), u32::MAX);
    let panic = PreviousPanic {
        hart: 0,
        in_interrupt: false,
        interrupted_pc: None,
        line: 1,
        column: 1,
        file: "valid.rs",
        message: None,
    };
    assert_eq!(
        console.previous_panic(&panic),
        Err(record::EncodeError::Sink("sink"))
    );
    assert_eq!(console.sequence, 0);
}

#[test]
fn notes_and_the_previous_panic_take_increasing_numbers_of_one_sequence() {
    // The shared sequence is this boot's one counter; other tests may take
    // numbers in between, so only the order is checked.
    fn sequence_of(line: &[u8]) -> u32 {
        let start = line
            .windows(PREFIX.len())
            .position(|window| window == PREFIX)
            .expect("a frame")
            + PREFIX.len();
        let hex = core::str::from_utf8(&line[start..start + 8]).unwrap();
        let bytes: Vec<u8> = (0..4)
            .map(|i| u8::from_str_radix(hex.get(2 * i..2 * i + 2).unwrap(), 16).unwrap())
            .collect();
        u32::from_le_bytes(bytes.try_into().unwrap())
    }
    let mut lines = Vec::new();
    for _ in 0..2 {
        let mut note = Vec::new();
        crate::emit_note(&Note::fatal_start(1, 42), |bytes: &[u8]| {
            note.extend_from_slice(bytes);
            Ok::<(), ()>(())
        })
        .unwrap();
        lines.push(sequence_of(&note));
        let mut panic = Vec::new();
        crate::emit_previous_panic(
            &PreviousPanic {
                hart: 0,
                in_interrupt: false,
                interrupted_pc: None,
                line: 1,
                column: 1,
                file: "valid.rs",
                message: None,
            },
            |bytes: &[u8]| {
                panic.extend_from_slice(bytes);
                Ok::<(), ()>(())
            },
        )
        .unwrap();
        lines.push(sequence_of(&panic));
    }
    assert!(lines.is_sorted_by(|one, next| one < next), "{lines:?}");
}
