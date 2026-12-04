use std::sync::Arc;

use oer_tools_os_durable::Memory;

use super::*;

/// Where the made-up store lies.
const RECEIPTS: &str = "/data/oer/devices";

const MAC: &str = "02:00:00:00:25:64";

fn device() -> DeviceId {
    DeviceId::parse(MAC).unwrap()
}

/// The time a test's write begins at.
fn at() -> SystemTime {
    std::time::UNIX_EPOCH + std::time::Duration::from_millis(1_700_000_000_000)
}

fn receipt(image: &str) -> Receipt {
    Receipt {
        chip: "chip".into(),
        image: image.into(),
        segments: Vec::new(),
        digest: oer_tools_os_durable::sha256_bytes(image.as_bytes()),
        by: "test".into(),
        unix_millis: 0,
    }
}

/// A write of `image` that the store committed as `Written`, as [`write`]
/// leaves it once its transport wrote the flash.
fn written<'a>(store: &'a Store, access: &'a DeviceId, image: &str) -> Written<'a> {
    let generation = store.begin(access, "test", at()).unwrap();
    let receipt = receipt(image);
    store
        .commit(
            access,
            generation,
            |state| matches!(state, State::Writing { .. }),
            State::Written {
                receipt: receipt.clone(),
            },
        )
        .unwrap();
    Written {
        store,
        device: access,
        receipt,
        generation,
        pending: Start::Reset,
    }
}

#[test]
fn a_confirmation_that_a_later_write_overtook_is_a_stale_write() {
    let store = Store::at(Arc::new(Memory::new()), RECEIPTS);
    let access = device();
    let a = written(&store, &access, "a");
    let b = written(&store, &access, "b");
    assert_eq!(b.generation(), a.generation() + 1);
    b.started().unwrap();
    let error = a.started().unwrap_err().to_string();
    assert!(error.contains("stale write"), "{error}");
    assert_eq!(store.started(&access).unwrap(), Some(receipt("b")));
}

#[test]
fn a_write_whose_flash_a_later_write_began_over_commits_nothing() {
    let store = Store::at(Arc::new(Memory::new()), RECEIPTS);
    let access = device();
    let first = store.begin(&access, "first", at()).unwrap();
    let _second = store.begin(&access, "second", at()).unwrap();
    assert!(
        store
            .commit(
                &access,
                first,
                |state| matches!(state, State::Writing { .. }),
                State::Written {
                    receipt: receipt("a"),
                },
            )
            .is_err()
    );
    assert!(matches!(
        store.state(&access).unwrap(),
        Some(State::Writing { by, .. }) if by == "second"
    ));
}

#[test]
fn a_started_write_is_confirmed_once() {
    let store = Store::at(Arc::new(Memory::new()), RECEIPTS);
    let access = device();
    let a = written(&store, &access, "a");
    let generation = a.generation();
    assert_eq!(a.started().unwrap(), receipt("a"));
    // A confirmation replays nothing: the state is no longer `Written`.
    let replay = Written {
        store: &store,
        device: &access,
        receipt: receipt("a"),
        generation,
        pending: Start::Reset,
    };
    assert!(replay.started().is_err());
}

#[test]
fn a_write_replaces_a_receipt_of_another_schema() {
    let access = device();
    let fs = Memory::new();
    let store = Store::at(Arc::new(fs.clone()), RECEIPTS);
    fs.put(&store.path(&access), br#"{"schema":1}"#).unwrap();
    assert!(store.state(&access).is_err());
    assert_eq!(store.begin(&access, "test", at()).unwrap(), 1);
    assert!(matches!(
        store.state(&access).unwrap(),
        Some(State::Writing { .. })
    ));
}

#[test]
fn a_receipt_cut_short_carries_nothing_and_the_next_write_replaces_it() {
    use oer_tools_os_durable::{Errno, Fault, Operation};
    let access = device();
    let fs = Memory::new();
    let store = Store::at(Arc::new(fs.clone()), RECEIPTS);
    written(&store, &access, "image").started().unwrap();
    fs.fail(
        Operation::Write,
        Fault::Short {
            written: 7,
            error: Errno::NOSPC,
        },
    );
    let error = store.begin(&access, "test", at()).unwrap_err().to_string();
    assert!(error.starts_with("write /data/oer/devices/"), "{error}");
    fs.heal();
    // The part left is no receipt: never "unknown, so carried".
    let error = store.started(&access).unwrap_err().to_string();
    assert!(error.contains("unreadable image receipt"), "{error}");
    assert_eq!(store.begin(&access, "test", at()).unwrap(), 1);
    assert!(matches!(
        store.state(&access).unwrap(),
        Some(State::Writing { .. })
    ));
}

#[test]
fn a_write_past_the_store_voids_what_the_board_is_said_to_carry() {
    let store = Store::at(Arc::new(Memory::new()), RECEIPTS);
    let access = device();
    written(&store, &access, "image").started().unwrap();
    assert!(matches!(
        store.state(&access),
        Ok(Some(State::Started { .. }))
    ));
    store.void(&access).unwrap();
    assert!(matches!(store.state(&access), Ok(None)));
    // A board without a receipt has nothing to void.
    store.void(&access).unwrap();
}

#[test]
fn a_held_usb_write_leaves_the_start_to_its_caller_whatever_the_bundle_says() {
    for bundle in [Start::Reset, Start::PowerOn] {
        assert_eq!(usb_start(true, bundle), Start::PowerOn);
        assert_eq!(usb_start(false, bundle), bundle);
    }
    // A held write leaves the chip in its loader: no writer reset.
    assert_eq!(
        After::of(usb_start(true, Start::Reset)),
        After::StayInBootloader
    );
    assert_eq!(After::of(usb_start(false, Start::Reset)), After::HardReset);
}

#[test]
fn a_clock_that_names_no_time_replaces_no_receipt() {
    let store = Store::at(Arc::new(Memory::new()), RECEIPTS);
    let access = device();
    written(&store, &access, "a").started().unwrap();
    let before = store.fs.0.read(&store.path(&access)).unwrap();
    let unnamed = std::time::UNIX_EPOCH - std::time::Duration::from_secs(1);
    let error = store.begin(&access, "test", unnamed).unwrap_err();
    assert_eq!(
        *error
            .downcast::<oer_tools_os_durable::ClockError>()
            .unwrap(),
        oer_tools_os_durable::ClockError::BeforeEpoch(std::time::Duration::from_secs(1))
    );
    assert_eq!(store.fs.0.read(&store.path(&access)).unwrap(), before);
    assert_eq!(store.started(&access).unwrap(), Some(receipt("a")));
}
