//! The HAL holds atoms: no wait, no sequence, no decision.

use crate::source::{count_differences, marker_counts};
use crate::tree::{TREE, crate_roots, packages, read_to_string, root, tree};
use oer_os_files::{FileSystem, Host, Memory};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Whether an identifier in HAL production code marks waiting or
/// sequencing: an asynchronous item, task polling, an unconditional `loop`,
/// a spin, a deadline, a boot wait or a time instant. `while` is not a
/// marker: const functions iterate with it.
fn hal_sequence_marker(word: &str) -> bool {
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

/// The HAL production files that still hold driver code, with their exact
/// marker counts. The list only shrinks: a lower count lowers its entry, and
/// a file without markers leaves it. No new file belongs here.
const HAL_SEQUENCES: &[(&str, usize)] = &[
    ("soc/espressif/esp32s31/hal/src/system/boot.rs", 4),
    ("soc/espressif/esp32s31/hal/src/radio/ieee80211/init.rs", 5),
    (
        "soc/espressif/esp32s31/hal/src/radio/ieee80211/init/cold/handshake.rs",
        8,
    ),
];

/// The change that moves the driver code out of each HAL module, by path
/// prefix below `soc/espressif/esp32s31/hal/src/`.
pub(crate) const HAL_SEQUENCE_REMOVAL: &[(&str, &str)] = &[
    ("system/boot", "715/9"),
    ("radio/ieee80211", "734/29"),
    ("phy", "762/5"),
];

/// HAL files whose markers a review found to be atoms, not waits or
/// sequences, with the exact count and what each marker is. A changed count
/// fails like a sequence; a new file never joins without that review.
const HAL_MARKERS_IN_ATOMS: &[(&str, usize, &str)] = &[
    (
        "soc/espressif/esp32s31/hal/src/system/cores.rs",
        4,
        "a terminal halt after the fatal path requested reset",
    ),
    (
        "soc/espressif/esp32s31/hal/src/radio/ieee80211/client.rs",
        2,
        "the scope of Wi-Fi's level: it awaits its caller's body and waits for nothing itself",
    ),
];

#[test]
fn hal_production_code_gains_no_waits_or_sequences() {
    let root = root();
    let package = "soc/espressif/esp32s31/hal";
    let manifest = packages(&root)
        .remove(package)
        .expect("the HAL is a workspace member");
    let mut found = BTreeMap::new();
    for crate_root in crate_roots(&root.join(package), &manifest) {
        found.extend(marker_counts(
            &Host,
            &root,
            &crate_root,
            &hal_sequence_marker,
        ));
    }
    let known = HAL_SEQUENCES
        .iter()
        .copied()
        .chain(
            HAL_MARKERS_IN_ATOMS
                .iter()
                .map(|(file, count, _)| (*file, *count)),
        )
        .collect::<Vec<_>>();
    let files = known.iter().map(|(file, _)| *file).collect::<BTreeSet<_>>();
    assert_eq!(files.len(), known.len(), "a HAL file is listed twice");
    let differences = count_differences(&found, &known);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
    let unassigned = HAL_SEQUENCES
        .iter()
        .map(|(file, _)| *file)
        .filter(|file| {
            !HAL_SEQUENCE_REMOVAL.iter().any(|(prefix, _)| {
                file.strip_prefix("soc/espressif/esp32s31/hal/src/")
                    .is_some_and(|below| below.starts_with(prefix))
            })
        })
        .collect::<Vec<_>>();
    assert!(unassigned.is_empty(), "no removing series: {unassigned:?}");
}

/// The transmit installation's atoms over its placed buffers: they stay the
/// HAL's, and their order is the S31 port's transmit device's.
const TX_INSTALLATION_ATOMS: &str =
    "the transmit installation's atoms, which stay; the S31 port's transmit device has their order";

/// HAL production code that decides (state machines, error policy,
/// quarantine) beside its owners and atoms, by path below
/// `soc/espressif/esp32s31/hal/src/`: a file, or a directory (`…/`) whose production
/// files count together, each with its lines and the change that removes
/// it. The list only shrinks; under [`HAL_DECISION_FILE_ROOTS`] every
/// production file has an entry of its own, so no new file joins there.
const HAL_DECISIONS: &[(&str, usize, &str)] = &[
    ("radio/ieee80211/dma/descriptor.rs", 235, "734/28"),
    ("radio/ieee80211/dma/receive.rs", 747, "734/27"),
    (
        "radio/ieee80211/dma/transmit.rs",
        330,
        TX_INSTALLATION_ATOMS,
    ),
    ("radio/phy/i2c.rs", 206, "762/5"),
    ("radio/phy/i2c/commands.rs", 521, "762/5"),
];

/// Directories below the HAL's sources whose every production file is an
/// entry of [`HAL_DECISIONS`] by itself.
const HAL_DECISION_FILE_ROOTS: &[&str] = &["radio/ieee80211/dma/"];

/// The production files reachable from `crate_root`, by path below `root`:
/// every module the production tree follows, its test modules skipped.
pub(crate) fn production_files(root: &Path, crate_root: &Path) -> BTreeSet<String> {
    marker_counts(&Host, root, crate_root, &|_: &str| true)
        .into_keys()
        .collect()
}

/// Lines of each entry of `known`, from the production `files` (paths below
/// `prefix`) and the file system below `root`: a file's own lines, a
/// directory's production files summed; and each production file below a
/// file root that has no entry of its own, by itself.
fn decision_lines(
    fs: &dyn FileSystem,
    root: &Path,
    prefix: &str,
    files: &BTreeSet<String>,
    known: &[(&str, usize, &str)],
    file_roots: &[&str],
) -> BTreeMap<String, usize> {
    let lines = |file: &str| {
        read_to_string(fs, &root.join(file)).map_or(0, |source| source.lines().count())
    };
    let mut found = BTreeMap::new();
    for (entry, _, _) in known {
        let total = if entry.ends_with('/') {
            files
                .iter()
                .filter(|file| {
                    file.strip_prefix(prefix)
                        .is_some_and(|below| below.starts_with(entry))
                })
                .map(|file| lines(file))
                .sum()
        } else if files.contains(&format!("{prefix}{entry}")) {
            lines(&format!("{prefix}{entry}"))
        } else {
            0
        };
        if total != 0 {
            found.insert((*entry).to_owned(), total);
        }
    }
    for file in files {
        let Some(below) = file.strip_prefix(prefix) else {
            continue;
        };
        if file_roots.iter().any(|root| below.starts_with(root)) && !found.contains_key(below) {
            found.insert(below.to_owned(), lines(file));
        }
    }
    found
}

#[test]
fn hal_code_that_decides_is_listed_and_only_shrinks() {
    let root = root();
    let package = "soc/espressif/esp32s31/hal";
    let manifest = packages(&root)
        .remove(package)
        .expect("the HAL is a workspace member");
    let mut files = BTreeSet::new();
    for crate_root in crate_roots(&root.join(package), &manifest) {
        files.extend(production_files(&root, &crate_root));
    }
    let found = decision_lines(
        &Host,
        &root,
        "soc/espressif/esp32s31/hal/src/",
        &files,
        HAL_DECISIONS,
        HAL_DECISION_FILE_ROOTS,
    );
    let known = HAL_DECISIONS
        .iter()
        .map(|(entry, lines, _)| (*entry, *lines))
        .collect::<Vec<_>>();
    let differences = count_differences(&found, &known);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn the_decision_list_takes_directories_whole_and_refuses_a_new_file_under_a_file_root() {
    let fs = Memory::new();
    let root = Path::new(TREE);
    for (file, lines) in [
        ("src/dma/ring.rs", 3),
        ("src/dma/new.rs", 2),
        ("src/engine/a.rs", 4),
        ("src/engine/b/c.rs", 5),
        ("src/other.rs", 7),
    ] {
        fs.put(&root.join(file), "x\n".repeat(lines).as_bytes())
            .expect("file");
    }
    let files = [
        "src/dma/ring.rs",
        "src/dma/new.rs",
        "src/engine/a.rs",
        "src/engine/b/c.rs",
        "src/other.rs",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<BTreeSet<_>>();
    let known: &[(&str, usize, &str)] = &[("dma/ring.rs", 3, "x"), ("engine/", 9, "y")];
    let found = decision_lines(&fs, root, "src/", &files, known, &["dma/"]);
    let known = known
        .iter()
        .map(|(entry, lines, _)| (*entry, *lines))
        .collect::<Vec<_>>();
    // A directory counts its files together; a new file under a file root
    // is its own new entry; a file outside both is not taken.
    assert_eq!(count_differences(&found, &known), ["new: dma/new.rs (2)"]);
}

#[test]
fn hal_markers_name_waits_and_leave_settles_and_const_iteration() {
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
        assert!(hal_sequence_marker(word), "{word}");
    }
    for word in [
        "while", "for", "settle", "Settle", "write", "modify", "Timer",
    ] {
        assert!(!hal_sequence_marker(word), "{word}");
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
        marker_counts(&fs, root, &root.join("src/lib.rs"), &hal_sequence_marker),
        BTreeMap::from([("src/boot.rs".into(), 3), ("src/boot/wait.rs".into(), 2)])
    );
}

#[test]
fn the_hal_ratchet_fails_on_a_new_file_a_changed_count_and_a_gone_entry() {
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
