#![forbid(unsafe_code)]

use std::{fs, path::Path, process::Command};

#[test]
fn field_geometry_is_checked_even_for_ordinary_runtime_calls() {
    let scratch = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let helper = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/encoding/fixed.rs");
    let source = scratch.path().join("field.rs");
    for (offset, width, accepted) in [
        (0, 4, true),
        (2, 2, true),
        (4, 0, true),
        (3, 2, false),
        (5, 0, false),
        (usize::MAX, 1, false),
    ] {
        // Include the production helper itself. Calls remain ordinary runtime
        // calls, so rustc must reach monomorphization, not merely cargo check.
        fs::write(&source, format!(
            "include!({helper:?});\nfn main() {{ let mut bytes = [0; 4]; write_array::<{offset}, _, _>(&mut bytes, &[7; {width}]); }}\n"
        )).unwrap();
        let output = Command::new("rustc")
            .args(["--edition=2024", "--crate-name=fixed_field", "--emit=obj"])
            .arg(&source)
            .arg("-o")
            .arg(scratch.path().join("field.o"))
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            output.status.success(),
            accepted,
            "{offset}/{width}: {stderr}"
        );
        if !accepted {
            assert!(stderr.contains("error[E0080]"), "{stderr}");
            assert!(
                stderr.contains("fixed field exceeds its wire object"),
                "{stderr}"
            );
        }
    }
}

/// A new number takes the field's place and leaves the rest; too short a frame has no such field.
#[test]
fn a_sequence_number_is_written_over_another() {
    use oer_protocols_ieee80211_wire::frame::set_sequence_number;
    use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
    let number = SequenceNumber::new(0x123).unwrap();
    let mut mpdu = [0xff; 26];
    set_sequence_number(&mut mpdu, number);
    let mut expected = [0xff; 26];
    expected[22] = 0x30;
    expected[23] = 0x12;
    assert_eq!(mpdu, expected);
    let mut short = [0xff; 23];
    set_sequence_number(&mut short, number);
    assert_eq!(short, [0xff; 23]);
}
