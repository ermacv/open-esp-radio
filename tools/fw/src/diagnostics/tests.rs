use super::*;
use oer_portable_records_contracts_observer::{Channel, Kind};
use oer_portable_records_diagnostics::{Console, PreviousPanic};

fn write(bytes: &mut Vec<u8>) -> impl FnMut(&[u8]) -> Result<(), ()> + '_ {
    |chunk| {
        bytes.extend_from_slice(chunk);
        Ok(())
    }
}

fn rendered(bytes: &[u8]) -> oer_build_image_build::Result<String> {
    let mut output = Vec::new();
    render_stream(&mut std::io::Cursor::new(bytes), &mut output)?;
    Ok(String::from_utf8(output).unwrap())
}

#[test]
fn boot_failure_notes_remain_complete_console_lines() {
    let mut bytes = Vec::new();
    Console::new(write(&mut bytes))
        .note(&oer_portable_records_diagnostics::Note::runtime_fail(
            oer_portable_records_diagnostics::name!("refused"),
        ))
        .unwrap();
    assert_eq!(
        rendered(&bytes).unwrap().trim(),
        "OPEN_RADIO_HIL runtime=FAIL reason=refused"
    );
}

#[test]
fn human_panic_text_preserves_static_formatted_empty_and_interrupt_fields() {
    let mut bytes = Vec::new();
    {
        let mut console = Console::new(write(&mut bytes));
        let mut panic = PreviousPanic {
            hart: 0,
            in_interrupt: false,
            interrupted_pc: None,
            file: "src/main.rs",
            line: 42,
            column: 7,
            message: Some("test panic"),
        };
        console.previous_panic(&panic).unwrap();
        panic.message = None;
        console.previous_panic(&panic).unwrap();
        panic.message = Some("");
        console.previous_panic(&panic).unwrap();
        panic.hart = 1;
        panic.in_interrupt = true;
        panic.interrupted_pc = Some(0x500123ab);
        console.previous_panic(&panic).unwrap();
    }
    let lines = rendered(&bytes)
        .unwrap()
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    assert_eq!(
        lines,
        [
            "OER-PANIC previous src/main.rs:42:7 on hart 0: test panic",
            "OER-PANIC previous src/main.rs:42:7 on hart 0 (formatted message not kept)",
            "OER-PANIC previous src/main.rs:42:7 on hart 0: ",
            "OER-PANIC previous src/main.rs:42:7 on hart 1 in an interrupt of 0x500123ab: ",
        ]
    );
}

#[test]
fn boot_verdict_cannot_hide_lost_panic_or_partial_tail() {
    let mut bytes = Vec::new();
    {
        let mut console = Console::new(write(&mut bytes));
        console
            .previous_panic(&PreviousPanic {
                hart: 0,
                in_interrupt: false,
                interrupted_pc: None,
                file: "panic.rs",
                line: 1,
                column: 2,
                message: None,
            })
            .unwrap();
        console.event(&BootSmokePassed).unwrap();
    }
    assert!(
        rendered(&bytes)
            .unwrap()
            .contains("OER-RESULT: pass boot-smoke")
    );
    let last = bytes
        .windows(oer_portable_records_diagnostics::PREFIX.len())
        .rposition(|part| part == oer_portable_records_diagnostics::PREFIX)
        .unwrap();
    assert!(
        rendered(&bytes[last..])
            .unwrap_err()
            .to_string()
            .contains("loss/order")
    );
    for end in last + oer_portable_records_diagnostics::PREFIX.len()..bytes.len() - 1 {
        assert!(rendered(&bytes[..end]).is_err(), "cut {end}");
    }
}

#[test]
fn unknown_event_is_a_handled_error_and_rom_reset_restarts_sequence() {
    struct Unknown;
    impl Event for Unknown {
        const KIND: Kind = Kind::new(
            oer_portable_records_contracts_observer::Domain::Platform,
            255,
        );
        const CHANNEL: Channel = BootSmokePassed::CHANNEL;
        fn encode(&self) -> [u32; 2] {
            [0, 0]
        }
        fn decode(_: [u32; 2]) -> Option<Self> {
            None
        }
    }
    let mut bytes = Vec::new();
    Console::new(write(&mut bytes)).event(&Unknown).unwrap();
    assert!(
        rendered(&bytes)
            .unwrap_err()
            .to_string()
            .contains("unknown boot diagnostic")
    );
    bytes.clear();
    Console::new(write(&mut bytes))
        .event(&BootSmokePassed)
        .unwrap();
    let mut repeated = bytes.clone();
    repeated.extend_from_slice(&bytes);
    assert!(rendered(&repeated).is_err());
    let mut reset = bytes.clone();
    reset.extend_from_slice(b"rst:0x0 boot:0x0\r\n");
    reset.extend_from_slice(&bytes);
    assert_eq!(
        rendered(&reset)
            .unwrap()
            .matches("OER-RESULT: pass boot-smoke")
            .count(),
        2
    );
}

#[test]
fn arbitrary_read_boundaries_preserve_the_rendered_records() {
    let mut bytes = b"ROM banner\r\n".to_vec();
    Console::new(write(&mut bytes))
        .event(&BootSmokePassed)
        .unwrap();
    for capacity in [1, 2, 7, 64] {
        let mut reader = std::io::BufReader::with_capacity(capacity, std::io::Cursor::new(&bytes));
        let mut output = Vec::new();
        render_stream(&mut reader, &mut output).unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "ROM banner\n\nOER-RESULT: pass boot-smoke\n"
        );
    }
}

/// The records that went out while the board was off USB are lost, and those after are in order.
#[test]
fn a_console_opened_again_goes_on_from_the_first_record_it_hears() {
    let note = |sequence| {
        let mut bytes = Vec::new();
        Console::starting_at(write(&mut bytes), sequence)
            .note(&oer_portable_records_diagnostics::Note::runtime_fail(
                oer_portable_records_diagnostics::name!("refused"),
            ))
            .unwrap();
        bytes
    };
    let reopened = format!("{}\r\n", crate::console::REOPENED).into_bytes();
    let bytes = [note(0), reopened.clone(), note(2), note(3)].concat();
    let text = rendered(&bytes).unwrap();
    assert_eq!(text.matches("reason=refused").count(), 3, "{text}");
    assert!(text.contains(crate::console::REOPENED));
    // Without it, and after it, a missing record is an error.
    for lost in [
        [note(0), note(2)].concat(),
        [note(0), reopened, note(2), note(4)].concat(),
    ] {
        assert!(rendered(&lost).is_err());
    }
}
