use super::{MIN_STRING, matches, string_at, strings};
use oer_portable_address_space::Offset;
use oer_tools_analysis_riscv_model::Work;

#[test]
fn a_pattern_without_a_star_matches_a_substring_and_a_star_globs_the_whole_name() {
    assert!(matches("rx_gain", "dev_set_rx_gain_table"));
    assert!(!matches("tx_gain", "dev_set_rx_gain_table"));
    assert!(matches("dev_*_table", "dev_set_rx_gain_table"));
    assert!(!matches("dev_*_tab", "dev_set_rx_gain_table"));
    assert!(matches("*gain*", "init_rx_gain"));
    assert!(matches("*", "anything"));
    assert!(
        !matches("ab*ba", "aba"),
        "prefix and suffix must not overlap"
    );
}

#[test]
fn strings_are_terminated_text_runs_with_exact_escapes() {
    let bytes = b"0x%x,0x%x\0ab\0line\n\ttab\0caf\xc3\xa9\xff\0\x01\x02bad\0tail";
    assert_eq!(
        strings(bytes, MIN_STRING),
        [
            (0, "0x%x,0x%x".to_string()),
            (13, "line\\n\\ttab".to_string()),
            (23, "caf\\xc3\\xa9\\xff".to_string()),
        ],
        "short, control-byte and unterminated runs are not strings"
    );
    assert_eq!(
        string_at(bytes, Offset::new(0)).as_deref(),
        Some("0x%x,0x%x")
    );
    assert_eq!(string_at(bytes, Offset::new(10)).as_deref(), Some("ab"));
    assert_eq!(
        string_at(bytes, Offset::new(30)),
        None,
        "control bytes are not text"
    );
    assert_eq!(string_at(bytes, Offset::new(40)), None, "no terminator");
    assert_eq!(string_at(bytes, Offset::new(400)), None);
}

/// A GNU archive of one member, `phy.o`, holding the bytes of an empty
/// RISC-V object.
fn archive() -> crate::in_process::Executable {
    let member = object::write::Object::new(
        object::BinaryFormat::Elf,
        object::Architecture::Riscv32,
        object::Endianness::Little,
    )
    .write()
    .unwrap();
    let mut bytes = b"!<arch>\n".to_vec();
    bytes.extend_from_slice(
        format!(
            "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
            "phy.o/",
            0,
            0,
            0,
            644,
            member.len()
        )
        .as_bytes(),
    );
    bytes.extend_from_slice(&member);
    if member.len() % 2 == 1 {
        bytes.push(b'\n');
    }
    crate::in_process::Executable::new(bytes)
}

#[test]
fn an_absent_member_is_refused_and_a_present_one_answers() {
    let rows = super::string_rows(
        &[archive()],
        Some("phy.o"),
        MIN_STRING,
        &mut Work::new(u64::MAX),
    )
    .expect("a held member");
    assert!(rows.is_empty(), "an empty object holds no strings");
    let error = super::string_rows(
        &[archive()],
        Some("rf.o"),
        MIN_STRING,
        &mut Work::new(u64::MAX),
    )
    .expect_err("an absent member");
    assert_eq!(
        error.code,
        oer_tools_analysis_riscv_model::ErrorCode::NotFound
    );
    assert_eq!(error.message, "--object rf.o: no input holds this member");
}
