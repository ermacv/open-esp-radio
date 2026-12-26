use super::*;
use oer_portable_records_diagnostics::{Console, PreviousPanic};

fn write(bytes: &mut Vec<u8>) -> impl FnMut(&[u8]) -> std::result::Result<(), ()> + '_ {
    |chunk| {
        bytes.extend_from_slice(chunk);
        Ok(())
    }
}

/// The line an application ends its run by.
fn passed() -> oer_portable_records_diagnostics::Line {
    oer_portable_records_diagnostics::typed_line!("OER-RESULT: pass example")
}

/// What a replay shows of `bytes`, and whether it is whole.
fn replayed(bytes: &[u8]) -> (String, bool) {
    let mut output = Vec::new();
    let held = Held {
        texts: &[],
        looked: "no file",
    };
    let whole = show(&mut std::io::Cursor::new(bytes), &held, &mut output).is_ok();
    (String::from_utf8(output).unwrap(), whole)
}

fn rendered(bytes: &[u8]) -> String {
    let (text, whole) = replayed(bytes);
    assert!(whole, "{text}");
    text
}

#[test]
fn boot_failure_notes_remain_complete_console_lines() {
    let mut bytes = Vec::new();
    Console::new(write(&mut bytes))
        .note(&oer_portable_records_diagnostics::Note::fatal_fail(
            0,
            oer_portable_records_diagnostics::name!("refused"),
        ))
        .unwrap();
    assert_eq!(
        rendered(&bytes).trim(),
        "OPEN_RADIO_HIL runtime=FAIL boot=previous hart=0 reason=refused"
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

/// A loss is told with all that came, and is the replay's end too: a verdict behind it hides
/// nothing.
#[test]
fn a_verdict_does_not_hide_that_something_before_it_is_lost() {
    let mut records = Vec::new();
    let mut console = Console::new(|chunk: &[u8]| {
        records.extend_from_slice(chunk);
        Ok::<_, ()>(())
    });
    for _ in 0..2 {
        console.note(&passed().note()).unwrap();
    }
    let second = records.len() / 2;
    let (first, second) = records.split_at(second);
    let reset = b"rst:0x1 (POWERON),boot:0x7f\r\n";
    let whole = [&reset[..], first, second].concat();
    assert_eq!(
        rendered(&whole),
        "rst:0x1 (POWERON),boot:0x7f\nOER-RESULT: pass example\nOER-RESULT: pass example\n"
    );
    let (text, is_whole) = replayed(&[&reset[..], second].concat());
    assert!(
        !is_whole && text.contains("OER-RESULT: pass example"),
        "{text}"
    );
}
