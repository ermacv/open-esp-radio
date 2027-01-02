//! Where production code names an ordinary waker's cell. Its type does not say who
//! may interrupt whom, so each file is listed with its mentions, and a new one is
//! looked at: an end that may interrupt the one that tells it takes no such cell
//! (`QueueNotify` of `portable/memory/hand-over`).
//!
//! It counts words in the chip's roots and `hil/`, tests aside. It does not see a
//! cell that a default type parameter names (a `WakingSpscQueue`, an `Exchange` or a
//! `Line` without its notifies), an alias, a task moved to another level, or a crate
//! from outside.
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
        } else {
            // Not a production source.
        }
    }
    Ok(())
}

#[test]
fn raw_atomic_wakers_stay_within_the_reviewed_inventory() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut files = Vec::new();
    for directory in [
        "portable",
        "ip",
        "protocols",
        "soc",
        "oer",
        "examples",
        "hil",
    ] {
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
    // The link (`link.rs`), the pair's hand-over (`own_run.rs`) and the network image's
    // channel say who tells whom; the other files name the type alone. Counting uses
    // also catches another raw field added to a previously reviewed file.
    let expected = [
        ("hil/echo/src/link.rs", 1),
        ("hil/images/network/src/channel.rs", 2),
        ("hil/probes/esp32s31-hart-1/src/harts.rs", 3),
        // Hart 0's task asks hart 1: neither interrupts the other.
        ("soc/espressif/esp32s31/composition/src/secondary.rs", 2),
        ("hil/probes/esp32s31-hart-1/src/image.rs", 2),
        ("hil/probes/esp32s31-last-boot/src/image.rs", 2),
        ("hil/probes/esp32s31-light-sleep/src/image.rs", 2),
        // A task of hart 0 and one of hart 1 tell each other: neither interrupts the other.
        ("hil/probes/esp32s31-light-sleep/src/second.rs", 2),
        // The console's root and the network's ask each other, both on the application's level. The session waits there
        // too, and the radio's level, above it, tells it of a nap.
        ("hil/probes/esp32s31-port/src/image.rs", 4),
        // The same nap's types.
        ("hil/probes/esp32s31-port/src/nap.rs", 4),
        // The network waits on the application's level; the radio's, above it, tells.
        ("hil/probes/esp32s31-port/src/memory.rs", 2),
        // The root that ends the program is told by the console's, both on the application's level.
        ("hil/probes/esp32s31-port/src/owner.rs", 3),
        ("soc/espressif/esp32s31/drivers/radio/session/src/lib.rs", 2),
        // The controller and the network wait on the application's level; the radio's, above it, tells.
        ("soc/espressif/esp32s31/ieee80211/src/access_point.rs", 2),
        ("soc/espressif/esp32s31/ieee80211/src/port.rs", 15),
        (
            "soc/espressif/esp32s31/ieee80211/src/station_and_access_point.rs",
            2,
        ),
        ("soc/espressif/esp32s31/ieee80211/src/station.rs", 2),
        (
            "soc/espressif/esp32s31/drivers/radio/ieee80211/src/link.rs",
            12,
        ),
        // A question's asker is a task of the application's; a worker on another level is told by
        // its line's pend.
        ("protocols/hil/agent/src/lent.rs", 10),
        ("portable/memory/hand-over/src/exchange.rs", 13),
        ("portable/memory/hand-over/src/exchange/line.rs", 3),
        ("portable/memory/hand-over/src/lib.rs", 1),
        ("portable/memory/hand-over/src/lossy.rs", 5),
        ("portable/memory/hand-over/src/waking.rs", 16),
        ("portable/memory/waker/src/lib.rs", 7),
        ("portable/memory/waker/src/model.rs", 3),
        // Its waiter may interrupt who tells it: it registers only where nobody holds the cell.
        ("portable/memory/waker/src/waiter.rs", 4),
    ]
    .into_iter()
    .map(|(path, count)| (String::from(path), count))
    .collect::<BTreeMap<_, _>>();
    assert_eq!(
        actual, expected,
        "look at the cell: an end that may interrupt the one that tells it takes none"
    );
}
