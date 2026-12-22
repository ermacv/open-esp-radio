#![expect(
    clippy::else_if_without_else,
    reason = "host tool: the rule covers the code an image reaches"
)]
//! Grep gate for the notification audit in docs/execution-wakes.md.
use std::{collections::BTreeMap, path::Path};

fn visit(directory: &Path, files: &mut Vec<std::path::PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if path.is_dir() {
            if ![
                "target",
                "tests",
                "examples",
                "vendor",
                "registers",
                "pac-raw",
            ]
            .contains(&name.as_ref())
            {
                visit(&path, files)?;
            }
        } else if path.extension().is_some_and(|extension| extension == "rs")
            && !name.starts_with("test")
        {
            files.push(path);
        }
    }
    Ok(())
}

#[test]
fn raw_atomic_wakers_stay_within_the_reviewed_inventory() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut files = Vec::new();
    for directory in ["soc", "portable", "protocols", "oer", "examples", "hil"] {
        visit(&root.join(directory), &mut files).expect("source inventory is readable");
    }
    let actual = files
        .into_iter()
        .filter_map(|path| {
            let text = std::fs::read_to_string(&path).expect("source is readable");
            let count = text.matches("AtomicWaker").count() + text.matches("atomic_waker").count();
            (count != 0).then(|| {
                (
                    path.strip_prefix(&root)
                        .expect("source is below root")
                        .to_string_lossy()
                        .into_owned(),
                    count,
                )
            })
        })
        .collect::<BTreeMap<_, _>>();
    // Each exception has a direction and a reason in the audit. Counting uses
    // also catches another raw field added to a previously reviewed file.
    let expected = [
        ("soc/espressif/esp32s31/entry/src/lib.rs", 2),
        ("soc/espressif/family/entry/src/channel.rs", 3),
        ("hil/probes/esp32s31-case-c-sender/src/radio.rs", 6),
        ("soc/espressif/esp32s31/drivers/radio/session/src/lib.rs", 2),
        (
            "soc/espressif/esp32s31/drivers/radio/ieee80211/port/src/link.rs",
            11,
        ),
        ("protocols/hil/agent/src/line.rs", 3),
        ("portable/hand-over/src/exchange.rs", 13),
        ("portable/hand-over/src/lib.rs", 1),
        ("portable/hand-over/src/waking.rs", 14),
        ("portable/sync/src/lib.rs", 5),
        ("portable/waker/src/lib.rs", 7),
        ("portable/waker/src/model.rs", 3),
        ("protocols/network/runtime/src/local.rs", 3),
        ("protocols/network/runtime/src/returns.rs", 3),
        ("protocols/network/runtime/src/socket.rs", 5),
        ("protocols/network/runtime/src/socket/lent.rs", 3),
        ("protocols/network/runtime/src/watch.rs", 3),
    ]
    .into_iter()
    .map(|(path, count)| (String::from(path), count))
    .collect::<BTreeMap<_, _>>();
    assert_eq!(
        actual, expected,
        "review raw waker additions against docs/execution-wakes.md"
    );
}
