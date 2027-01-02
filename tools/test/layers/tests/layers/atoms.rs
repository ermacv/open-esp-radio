//! The root and the platform below it hold atoms: no wait, no sequence, no decision.

use crate::source::{count_differences, marker_counts};
use crate::tree::{TREE, crate_roots, packages, root, tree};
use oer_host_os_files::Host;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Whether an identifier in their production code marks waiting or
/// sequencing: an asynchronous item, task polling, an unconditional `loop`,
/// a spin, a deadline, a boot wait or a time instant. `while` is not a
/// marker: const functions iterate with it.
fn sequence_marker(word: &str) -> bool {
    [
        "async",
        "await",
        "Poll",
        "Waker",
        "poll_fn",
        "loop",
        "spin_loop",
        "Instant",
        "BootWait",
    ]
    .contains(&word)
        || word.to_ascii_lowercase().contains("deadline")
}

/// Files of theirs whose markers a review found to be atoms, not waits or
/// sequences, with the exact count and what each marker is. A changed count
/// fails like a sequence; a new file never joins without that review.
const MARKERS_IN_ATOMS: &[(&str, usize, &str)] = &[(
    "soc/espressif/esp32s31/platform/src/cores.rs",
    4,
    "a terminal halt after the fatal path requested reset",
)];

#[test]
fn the_root_and_the_platform_gain_no_waits_or_sequences() {
    let root = root();
    let mut packages = packages(&root);
    let mut found = BTreeMap::new();
    for package in [
        "soc/espressif/esp32s31/root",
        "soc/espressif/esp32s31/platform",
    ] {
        let manifest = packages.remove(package).expect("a workspace member");
        for crate_root in crate_roots(&root.join(package), &manifest) {
            found.extend(marker_counts(&Host, &root, &crate_root, &sequence_marker));
        }
    }
    let known = MARKERS_IN_ATOMS
        .iter()
        .map(|(file, count, _)| (*file, *count))
        .collect::<Vec<_>>();
    let files = known.iter().map(|(file, _)| *file).collect::<BTreeSet<_>>();
    assert_eq!(files.len(), known.len(), "a file is listed twice");
    let differences = count_differences(&found, &known);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

/// The production files reachable from `crate_root`, by path below `root`:
/// every module the production tree follows, its test modules skipped.
pub(crate) fn production_files(root: &Path, crate_root: &Path) -> BTreeSet<String> {
    marker_counts(&Host, root, crate_root, &|_: &str| true)
        .into_keys()
        .collect()
}

#[test]
fn markers_name_waits_and_leave_settles_and_const_iteration() {
    for word in [
        "async",
        "await",
        "Poll",
        "poll_fn",
        "loop",
        "spin_loop",
        "Instant",
        "BootWait",
        "BootDeadline",
        "deadline",
        "DeadlineLease",
    ] {
        assert!(sequence_marker(word), "{word}");
    }
    for word in [
        "while", "for", "settle", "Settle", "write", "modify", "Timer",
    ] {
        assert!(!sequence_marker(word), "{word}");
    }
    let fs = tree(&[
        (
            "src/lib.rs",
            "pub mod boot;\npub mod atoms;\n#[cfg(test)]\nmod tests;\n",
        ),
        (
            "src/boot.rs",
            "pub mod wait;\npub fn select(deadline: &BootDeadline) { loop {} }\n",
        ),
        (
            "src/boot/wait.rs",
            "pub async fn ready() { poll().await }\n",
        ),
        (
            "src/atoms.rs",
            "pub const fn mask(v: &[u8]) { let mut i = 0; while i < v.len() { i += 1; } }\n",
        ),
        ("src/tests.rs", "async fn fixture() {}"),
    ]);
    let root = Path::new(TREE);
    assert_eq!(
        marker_counts(&fs, root, &root.join("src/lib.rs"), &sequence_marker),
        BTreeMap::from([("src/boot.rs".into(), 3), ("src/boot/wait.rs".into(), 2)])
    );
}

#[test]
fn the_ratchet_fails_on_a_new_file_a_changed_count_and_a_gone_entry() {
    let found = BTreeMap::from([
        ("same.rs".to_owned(), 2),
        ("grown.rs".to_owned(), 3),
        ("lowered.rs".to_owned(), 1),
        ("new.rs".to_owned(), 1),
    ]);
    let known = [
        ("same.rs", 2),
        ("grown.rs", 2),
        ("lowered.rs", 4),
        ("gone.rs", 1),
    ];
    assert_eq!(
        count_differences(&found, &known),
        [
            "grew: grown.rs (2 -> 3)",
            "lower the entry: lowered.rs (4 -> 1)",
            "new: new.rs (1)",
            "gone, drop the entry: gone.rs",
        ]
    );
    assert!(
        count_differences(
            &found,
            &[
                ("same.rs", 2),
                ("grown.rs", 3),
                ("lowered.rs", 1),
                ("new.rs", 1)
            ]
        )
        .is_empty()
    );
}
