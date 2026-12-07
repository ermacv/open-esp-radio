//! The board journal, `board.jsonl` in the stand's state directory: what each
//! board of the stand carries and what happened to it — flashed firmware,
//! the host-owned startup artifact (which carries the PHY calibration
//! cache), recoveries, quarantine releases and reset soaks. Boards are named
//! by their MAC.
//!
//! The journal is history: it never decides what a board carries. That is
//! the devices layer's receipt (`oer_tools_lab_board::image`), which every write of a
//! board's flash publishes, `cargo fw` included. [`Journal::record_flash`]
//! is the only writer of a flash event: the LAB service's flash operations
//! (`Flash`, `FlashConsole`) call it after the write they receipted,
//! `FlashConsole` after the image's start too, and `cargo stand lease
//! --flashed` for a flash a leased command made. Every
//! other change is recorded by [`Journal::record_by`], which refuses a
//! flash. The records themselves are `oer_tools_lab_records::journal`'s.
//! [`Journal::latest_flash`] reads the newest flash back strictly, as a
//! hint (a source commit beside a receipt's digest).
//!
//! A record is committed by its newline, and the board journal's append is
//! synced before it answers: a record whose newline never reached the disk
//! was never acknowledged, so the strict reader leaves such a torn tail out
//! and the older flash it then returns is the acknowledged one. The next
//! append cuts the tail off and keeps it beside the journal, and every
//! writer of the journal answers what it cut ([`Repair`]).
#![forbid(unsafe_code)]

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use oer_tools_lab_records::journal::{BoardEvent, BoardEventKind, ImageIdentity};
pub use oer_tools_os_durable::jsonl::{Kept, Repair};
use oer_tools_os_durable::{FileSystem, jsonl::Durability};
use oer_tools_os_process::lock::{FileLock, Mode, Moved, Released};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// A journal larger than this keeps only its newest records.
const MAX_BYTES: u64 = 1 << 20;
const RETAINED_RECORDS: usize = 2000;

/// An event appended to the journal: the cut of a torn tail its write
/// found, what the trim after it did, and what the release of the
/// journal's lock answered. The append is the acceptance point: the event
/// stands whatever the trim and the release did, and a caller that reports
/// the cut reports a failed trim and a failed release beside it.
#[must_use = "a cut, a failed trim and a failed release are reported where a person reads them"]
#[derive(Debug)]
pub struct Appended {
    pub repair: Repair,
    pub trim: Trim,
    pub released: Released,
}

/// What the trim after an append did to a journal past its size.
#[derive(Debug)]
pub enum Trim {
    /// The journal was within its size.
    NotNeeded,
    /// The journal keeps its newest lines; the trim's own cut of a torn
    /// tail (none after a clean append).
    Done(Repair),
    /// The size read or the trim failed; the journal holds the event and
    /// stays as long as it was.
    Failed(Box<dyn std::error::Error + Send + Sync>),
}

/// The board journal at one path of a file system.
#[derive(Clone)]
pub struct Journal {
    fs: Arc<dyn FileSystem>,
    path: PathBuf,
}

impl std::fmt::Debug for Journal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Journal")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

/// The newest flash of every board, in order of first appearance, and the
/// newest recorded event of every startup-artifact host file. The artifact
/// was a host file belonging to a checkout, not to a board; no current image
/// uploads or writes it, so only earlier records name one.
pub fn latest(events: &[BoardEvent]) -> (Vec<&BoardEvent>, Vec<&BoardEvent>) {
    let flashes = newest_per_key(events, |event| match &event.kind {
        BoardEventKind::Flashed { .. } => Some(event.device.as_deref()),
        _ => None,
    });
    let artifacts = newest_per_key(events, |event| event.artifact_path().map(Some));
    (flashes, artifacts)
}

/// The newest event of every key, in order of first appearance; `key`
/// excludes an event by returning `None`.
fn newest_per_key(
    events: &[BoardEvent],
    key: impl Fn(&BoardEvent) -> Option<Option<&str>>,
) -> Vec<&BoardEvent> {
    let mut newest: Vec<&BoardEvent> = Vec::new();
    for event in events {
        let Some(this) = key(event) else { continue };
        match newest.iter_mut().find(|known| key(known) == Some(this)) {
            Some(known) => *known = event,
            None => newest.push(event),
        }
    }
    newest
}

/// The stand file's label of a board, its MAC, or `unidentified board`.
pub fn device_label(device: Option<&str>, stand: Option<&oer_tools_lab_model::Stand>) -> String {
    match (device, stand) {
        (Some(mac), Some(stand)) => stand.label(mac),
        (Some(mac), None) => mac.to_owned(),
        (None, _) => String::from("unidentified board"),
    }
}

impl Journal {
    /// The journal in `path` of `fs`.
    pub fn at(fs: Arc<dyn FileSystem>, path: impl Into<PathBuf>) -> Self {
        Self {
            fs,
            path: path.into(),
        }
    }

    /// The stand's journal, `board.jsonl` in its state directory of `fs`.
    pub fn open(fs: Arc<dyn FileSystem>) -> Result<Self> {
        Ok(Self::at(
            fs,
            oer_tools_lab_model::paths::arbiter()?.join("board.jsonl"),
        ))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Every readable event, for history views (`cargo stand board`, the
    /// lease report): lines another version cannot parse are skipped.
    pub fn events(&self) -> Result<Vec<BoardEvent>> {
        oer_tools_os_durable::jsonl::read_lossy(&*self.fs, &self.path)
    }

    /// The newest journaled flash of the board with `mac`, read strictly: an
    /// unreadable committed line is an error, not an older flash; a torn
    /// tail is no record (the module's note).
    pub fn latest_flash(&self, mac: &str) -> Result<Option<BoardEvent>> {
        let events = oer_tools_os_durable::jsonl::read_strict::<BoardEvent>(&*self.fs, &self.path)?;
        Ok(events.into_iter().rev().find(|event| {
            event.device.as_deref() == Some(mac)
                && matches!(event.kind, BoardEventKind::Flashed { .. })
        }))
    }

    /// Journal that `owner` wrote `image` into the board with `mac`: the
    /// only writer of a flash.
    pub fn record_flash(
        &self,
        owner: String,
        mac: &oer_tools_lab_model::device_id::DeviceId,
        image: &ImageIdentity,
    ) -> Result<Appended> {
        let kind = flash(image)?;
        self.append(owner, Some(mac.to_string()), kind)
    }

    /// Journal a change of the board with MAC `device` (the device under
    /// test when unknown), attributed to `owner`. A flash is journaled by
    /// [`Self::record_flash`] only.
    pub fn record_by(
        &self,
        owner: String,
        device: Option<String>,
        kind: BoardEventKind,
    ) -> Result<Appended> {
        not_a_flash(&kind)?;
        self.append(owner, device, kind)
    }

    /// Append the event under the journal's lock: the lock excludes every
    /// other writer of the journal (each goes through this function) for
    /// [`Self::write`]. The event's time, its checkout and the lock are the
    /// host's.
    fn append(
        &self,
        owner: String,
        device: Option<String>,
        kind: BoardEventKind,
    ) -> Result<Appended> {
        let event = BoardEvent {
            unix: oer_tools_os_durable::unix_seconds()?,
            owner,
            checkout: std::env::current_dir()
                .ok()
                .map(|directory| directory.display().to_string()),
            device,
            kind,
        };
        if let Some(parent) = self.path.parent() {
            oer_tools_os_durable::create_directories(&*self.fs, parent, Durability::Synced)?;
        }
        let lock = FileLock::acquire(
            &self.path.with_extension("lock"),
            Mode::Exclusive,
            Moved::Variables(&oer_tools_lab_model::paths::ARBITER_VARIABLES),
        )?;
        let (repair, trim) = self.write(&event, SystemTime::now())?;
        Ok(Appended {
            repair,
            trim,
            released: lock.release_beside(),
        })
    }

    /// Append `event`, synced, and keep the journal bounded; a torn tail
    /// is kept under `now`. The append is the acceptance point: only its
    /// failure is this call's, and the trim's answer travels beside its cut.
    /// The caller holds the journal's lock.
    fn write(&self, event: &BoardEvent, now: SystemTime) -> Result<(Repair, Trim)> {
        let appended = oer_tools_os_durable::jsonl::append(
            &*self.fs,
            &self.path,
            event,
            Durability::Synced,
            now,
        )?;
        Ok((appended, self.trim(now)))
    }

    /// Keep the newest [`RETAINED_RECORDS`] lines of a journal past
    /// [`MAX_BYTES`], every line byte for byte.
    fn trim(&self, now: SystemTime) -> Trim {
        match self.fs.metadata(&self.path) {
            Ok(metadata) if metadata.len <= MAX_BYTES => Trim::NotNeeded,
            Ok(_) => match oer_tools_os_durable::jsonl::retain_newest(
                &*self.fs,
                &self.path,
                RETAINED_RECORDS,
                now,
            ) {
                Ok(repair) => Trim::Done(repair),
                Err(error) => Trim::Failed(error),
            },
            Err(error) => Trim::Failed(error.into()),
        }
    }
}

/// The journal's flash event of `image`; a digest that is no SHA-256 is
/// refused.
fn flash(image: &ImageIdentity) -> Result<BoardEventKind> {
    if image.sha256.len() != 64 || !image.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(format!("`{}` is not a SHA-256", image.sha256).into());
    }
    Ok(BoardEventKind::Flashed {
        image: image.name.clone(),
        application_sha256: image.sha256.to_ascii_lowercase(),
        commit: image.commit.clone(),
        dirty: image.dirty,
        origin: image.origin.clone(),
    })
}

/// Refuse a flash to every writer but [`Journal::record_flash`].
fn not_a_flash(kind: &BoardEventKind) -> Result<()> {
    if matches!(kind, BoardEventKind::Flashed { .. }) {
        return Err("a flash is journaled by the flash operation (record_flash) only".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_tools_lab_records::journal::{AirtimeChange, AirtimePhase};

    #[test]
    fn a_router_airtime_change_names_no_board_and_is_not_a_flash() {
        let event = BoardEvent {
            unix: 5,
            owner: "lab".into(),
            checkout: None,
            device: None,
            kind: BoardEventKind::RouterAirtimeLimit {
                phase: AirtimePhase::Unconfirmed,
                changes: vec![AirtimeChange {
                    ac: "be".into(),
                    before: [5000, 12000],
                    after: [5000, 18000],
                }],
                station: true,
                restored: false,
                reason: Some("ssh broke".into()),
            },
        };
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["kind"], "router-airtime-limit");
        assert_eq!(json["phase"], "unconfirmed");
        assert_eq!(serde_json::from_value::<BoardEvent>(json).unwrap(), event);
        assert_eq!(
            event.to_string(),
            "lab setting the router's airtime limits (be 5000/12000 -> 5000/18000 us, the \
             station's own too): Unconfirmed, ssh broke"
        );
        let (flashes, artifacts) = latest(std::slice::from_ref(&event));
        assert!(flashes.is_empty() && artifacts.is_empty());
    }

    #[test]
    fn events_serialize_flat_and_render_their_origin() {
        let event = BoardEvent {
            unix: 5,
            owner: "wifi".into(),
            checkout: Some("/src/wifi".into()),
            device: Some("02:00:00:00:F6:D0".into()),
            kind: BoardEventKind::Flashed {
                image: "system-watchdog".into(),
                application_sha256: "0123456789abcdef".into(),
                commit: Some("fedcba9876543210".into()),
                dirty: Some(true),
                origin: "run r1".into(),
            },
        };
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["kind"], "flashed");
        assert_eq!(serde_json::from_value::<BoardEvent>(json).unwrap(), event);
        assert_eq!(
            event.to_string(),
            "wifi (/src/wifi) flashed system-watchdog fedcba987654+dirty app 0123456789ab (run r1)"
        );
        let artifact = BoardEvent {
            kind: BoardEventKind::StartupArtifactWritten {
                path: "/a".into(),
                sha256: "aa".into(),
                disposition: "Created".into(),
            },
            ..event.clone()
        };
        let peer = BoardEvent {
            device: Some("02:00:00:00:25:64".into()),
            unix: 6,
            ..event.clone()
        };
        let newer = BoardEvent {
            unix: 7,
            ..event.clone()
        };
        let other_checkout = BoardEvent {
            kind: BoardEventKind::StartupArtifactUploaded {
                path: "/b".into(),
                sha256: "bb".into(),
            },
            ..event.clone()
        };
        let events = [
            event.clone(),
            artifact.clone(),
            peer.clone(),
            other_checkout.clone(),
            newer.clone(),
        ];
        let (flashes, artifacts) = latest(&events);
        assert_eq!(flashes, [&newer, &peer]);
        assert_eq!(artifacts, [&artifact, &other_checkout]);
        let stand = oer_tools_lab_model::Stand::parse(
            "schema = 2\n[stand]\nid = \"t\"\nair = \"exclusive\"\n\
             [[hub]]\nid = \"h\"\nusb2 = \"1-1\"\n\
             [[board]]\nid = \"peer-a\"\nusb-serial = \"02:00:00:00:25:64\"\nchip = \"chip-b\"\n\
             radios = [\"ble\"]\nroles = [\"peer\"]\nport = { hub = \"h\", port = 1 }\nreset = [\"jtag\"]\n",
        )
        .unwrap();
        assert_eq!(
            device_label(Some("02:00:00:00:25:64"), Some(&stand)),
            "peer-a (chip-b)"
        );
        assert_eq!(device_label(Some("AA"), Some(&stand)), "AA");
        assert_eq!(device_label(None, Some(&stand)), "unidentified board");
    }

    fn sha(byte: char) -> String {
        std::iter::repeat_n(byte, 64).collect()
    }

    fn at() -> SystemTime {
        std::time::UNIX_EPOCH + std::time::Duration::from_millis(1_700_000_000_000)
    }

    /// The event `owner` journals with `kind` on the board with `mac`.
    fn event(owner: &str, mac: &str, kind: BoardEventKind) -> BoardEvent {
        BoardEvent {
            unix: 7,
            owner: owner.into(),
            checkout: None,
            device: Some(mac.into()),
            kind,
        }
    }

    fn image(name: &str, byte: char) -> ImageIdentity {
        ImageIdentity {
            name: name.into(),
            sha256: sha(byte),
            commit: None,
            dirty: None,
            origin: "test".into(),
        }
    }

    #[test]
    fn a_flash_is_journaled_by_record_flash_alone() {
        const MAC: &str = "02:00:00:00:25:64";
        let fs = Arc::new(oer_tools_os_durable::Memory::new());
        let journal = Journal::at(fs.clone(), "/arbiter/board.jsonl");
        let mut image = image("wifi-injector-peer", 'a');
        image.commit = Some("c0ffee".into());
        image.dirty = Some(false);
        assert!(journal.latest_flash(MAC).unwrap().is_none());
        let kind = flash(&image).unwrap();
        assert_eq!(
            kind,
            BoardEventKind::Flashed {
                image: "wifi-injector-peer".into(),
                application_sha256: sha('a'),
                commit: Some("c0ffee".into()),
                dirty: Some(false),
                origin: "test".into(),
            }
        );
        // Every other writer is refused a flash.
        let error = not_a_flash(&kind).unwrap_err().to_string();
        assert!(error.contains("record_flash"), "{error}");
        not_a_flash(&BoardEventKind::StartupArtifactUploaded {
            path: "/a".into(),
            sha256: sha('b'),
        })
        .unwrap();
        // A digest that is none is refused; one in capitals is kept in
        // lower case.
        let mut bad = image.clone();
        bad.sha256 = "zz".into();
        assert!(flash(&bad).is_err());
        let mut upper = image.clone();
        upper.sha256 = sha('A');
        assert!(matches!(
            flash(&upper).unwrap(),
            BoardEventKind::Flashed { application_sha256, .. } if application_sha256 == sha('a')
        ));
        journal.write(&event("peer", MAC, kind), at()).unwrap();
        let latest = journal.latest_flash(MAC).unwrap().unwrap();
        assert_eq!(latest.owner, "peer");
        assert_eq!(latest.device.as_deref(), Some(MAC));
        // An unreadable line fails the strict reader, not the history view.
        oer_tools_os_durable::jsonl::append(
            &*fs,
            &journal.path,
            &serde_json::json!({"broken": true}),
            oer_tools_os_durable::jsonl::Durability::Cached,
            at(),
        )
        .unwrap();
        assert!(journal.latest_flash(MAC).is_err());
        assert_eq!(journal.events().unwrap().len(), 1);
    }

    #[test]
    fn a_journal_with_a_torn_tail_is_read_at_the_start_and_written_again_without_loss() {
        const MAC: &str = "02:00:00:00:25:64";
        let fs = Arc::new(oer_tools_os_durable::Memory::new());
        let journal = crate::Arbiter::at(fs.clone(), "/arbiter")
            .unwrap()
            .journal();
        let flashed =
            |owner: &str, name: &str, byte| event(owner, MAC, flash(&image(name, byte)).unwrap());
        journal.write(&flashed("a", "first", 'a'), at()).unwrap();
        journal.write(&flashed("b", "second", 'b'), at()).unwrap();
        let committed = fs.read(journal.path()).unwrap();
        // A crash in the middle of the next append leaves a part of its line.
        let torn = b"{\"unix\":7,\"owner\":\"c\",\"dev";
        let mut bytes = committed.clone();
        bytes.extend_from_slice(torn);
        fs.put(journal.path(), &bytes).unwrap();
        // The service's start reads both views: the committed records only.
        let latest = journal.latest_flash(MAC).unwrap().unwrap();
        assert_eq!(latest.owner, "b");
        assert_eq!(journal.events().unwrap().len(), 2);
        // Its next write cuts the tail off, keeps it beside and loses nothing.
        let (Repair::Cut(kept), Trim::NotNeeded) =
            journal.write(&flashed("c", "third", 'c'), at()).unwrap()
        else {
            panic!("the torn tail was not cut");
        };
        assert_eq!(kept.bytes, torn.len());
        assert_eq!(fs.read(&kept.path).unwrap(), torn);
        assert_eq!(kept.path.parent(), journal.path().parent());
        let after = fs.read(journal.path()).unwrap();
        assert!(after.starts_with(&committed));
        let owners: Vec<_> = journal
            .events()
            .unwrap()
            .into_iter()
            .map(|event| event.owner)
            .collect();
        assert_eq!(owners, ["a", "b", "c"]);
        assert_eq!(journal.latest_flash(MAC).unwrap().unwrap().owner, "c");
        // The next write finds a clean journal.
        assert_eq!(
            journal.write(&flashed("d", "fourth", 'd'), at()).unwrap().0,
            Repair::Clean
        );
    }

    /// A journal at `path` of `fs` filled with `event` past its size.
    fn filled(fs: &oer_tools_os_durable::Memory, path: &Path, event: &BoardEvent) {
        while fs.metadata(path).map_or(0, |metadata| metadata.len) <= MAX_BYTES {
            oer_tools_os_durable::jsonl::append(fs, path, event, Durability::Cached, at()).unwrap();
        }
    }

    #[test]
    fn a_journal_at_its_size_is_kept_whole_and_one_byte_more_is_trimmed() {
        const MAC: &str = "02:00:00:00:25:64";
        let event = event("a", MAC, flash(&image("first", 'a')).unwrap());
        let mut line = serde_json::to_vec(&event).unwrap();
        line.push(b'\n');
        let size = usize::try_from(MAX_BYTES).unwrap();
        // Whole records, blank lines to the byte, and room for the write's
        // own record.
        let records = (size - line.len()) / line.len();
        for extra in [0, 1] {
            let fs = Arc::new(oer_tools_os_durable::Memory::new());
            let journal = Journal::at(fs.clone(), "/arbiter/board.jsonl");
            let mut text = line.repeat(records);
            text.resize(size - line.len() + extra, b'\n');
            fs.put(journal.path(), &text).unwrap();
            let (repair, trim) = journal.write(&event, at()).unwrap();
            assert_eq!(repair, Repair::Clean);
            let length = fs.metadata(journal.path()).unwrap().len;
            if extra == 0 {
                // Exactly at its size: nothing is cut.
                assert!(matches!(trim, Trim::NotNeeded), "{trim:?}");
                assert_eq!(length, MAX_BYTES);
                assert_eq!(journal.events().unwrap().len(), records + 1);
            } else {
                // One byte past it: the newest records stay.
                assert!(matches!(trim, Trim::Done(Repair::Clean)), "{trim:?}");
                assert!(length < MAX_BYTES, "{length}");
                assert_eq!(journal.events().unwrap().len(), RETAINED_RECORDS);
            }
        }
    }

    #[test]
    fn a_journal_past_its_size_keeps_its_newest_records() {
        const MAC: &str = "02:00:00:00:25:64";
        let fs = Arc::new(oer_tools_os_durable::Memory::new());
        let journal = Journal::at(fs.clone(), "/arbiter/board.jsonl");
        let event = event("a", MAC, flash(&image("first", 'a')).unwrap());
        filled(&fs, journal.path(), &event);
        assert!(matches!(
            journal.write(&event, at()).unwrap(),
            (Repair::Clean, Trim::Done(Repair::Clean))
        ));
        assert_eq!(journal.events().unwrap().len(), RETAINED_RECORDS);
    }

    #[test]
    fn an_appended_flash_stands_when_the_trim_after_it_fails() {
        const MAC: &str = "02:00:00:00:25:64";
        use oer_tools_os_durable::{Errno, Fault, Operation};
        for operation in [Operation::Metadata, Operation::Rename] {
            let fs = Arc::new(oer_tools_os_durable::Memory::new());
            let journal = Journal::at(fs.clone(), "/arbiter/board.jsonl");
            filled(
                &fs,
                journal.path(),
                &event("a", MAC, flash(&image("first", 'a')).unwrap()),
            );
            let length = fs.metadata(journal.path()).unwrap().len;
            // The append reads its directory's metadata once; the trim's
            // size read is the next.
            let passes = usize::from(operation == Operation::Metadata);
            fs.fail_after(operation, passes, Fault::Refuse(Errno::IO));
            let (repair, trim) = journal
                .write(
                    &event("b", MAC, flash(&image("second", 'b')).unwrap()),
                    at(),
                )
                .unwrap();
            assert_eq!(repair, Repair::Clean);
            let Trim::Failed(error) = trim else {
                panic!("{operation:?}: the trim's failure is not answered: {trim:?}");
            };
            let error = error.downcast_ref::<std::io::Error>().unwrap();
            assert_eq!(error.raw_os_error(), Some(Errno::IO.raw_os_error()));
            fs.heal();
            if operation == Operation::Metadata {
                // The refused read is the trim's, of the journal itself.
                assert_eq!(
                    fs.asked(operation).last().map(PathBuf::as_path),
                    Some(journal.path())
                );
            }
            // The journal holds the event, untrimmed.
            assert!(fs.metadata(journal.path()).unwrap().len > length);
            assert_eq!(journal.latest_flash(MAC).unwrap().unwrap().owner, "b");
        }
    }

    #[test]
    fn a_line_of_another_shape_survives_the_trim_and_the_strict_read_still_refuses_it() {
        const MAC: &str = "02:00:00:00:25:64";
        let fs = Arc::new(oer_tools_os_durable::Memory::new());
        let journal = Journal::at(fs.clone(), "/arbiter/board.jsonl");
        let older = event("a", MAC, flash(&image("first", 'a')).unwrap());
        filled(&fs, journal.path(), &older);
        let foreign = br#"{"unix":8,"owner":"newer","kind":"a-kind-of-a-newer-build"}"#;
        let mut bytes = fs.read(journal.path()).unwrap();
        bytes.extend_from_slice(foreign);
        bytes.push(b'\n');
        fs.put(journal.path(), &bytes).unwrap();
        assert!(journal.latest_flash(MAC).is_err());
        let (_, trim) = journal
            .write(
                &event("b", MAC, flash(&image("second", 'b')).unwrap()),
                at(),
            )
            .unwrap();
        assert!(matches!(trim, Trim::Done(Repair::Clean)), "{trim:?}");
        let after = fs.read(journal.path()).unwrap();
        assert!(
            after.windows(foreign.len()).any(|window| window == foreign),
            "the line of another shape left the journal"
        );
        assert!(journal.latest_flash(MAC).is_err());
        assert_eq!(journal.events().unwrap().len(), RETAINED_RECORDS - 1);
    }
}
