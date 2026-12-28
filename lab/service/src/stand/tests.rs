use oer_os_files::{Errno, Fault, FileSystem as _, Memory};

use super::*;

#[test]
fn operations_on_one_board_take_turns_in_the_order_they_asked() {
    let owner = std::sync::Arc::new(BoardOwner::default());
    let never = AtomicBool::new(false);
    let first = owner.take(&never).unwrap();
    // Another board is not held up.
    drop(
        std::sync::Arc::new(BoardOwner::default())
            .take(&never)
            .unwrap(),
    );
    let order = std::sync::Arc::new(Mutex::new(Vec::new()));
    let waiters = (1..=2)
        .map(|waiter| {
            let (asking, order) = (owner.clone(), order.clone());
            let waiting = std::thread::spawn(move || {
                let _turn = asking.take(&AtomicBool::new(false)).unwrap();
                lock(&order).push(waiter);
            });
            // The second asks only once the first waits in the queue.
            while lock(&owner.queue).1.len() != waiter + 1 {
                std::thread::yield_now();
            }
            waiting
        })
        .collect::<Vec<_>>();
    assert!(lock(&order).is_empty());
    drop(first);
    for waiting in waiters {
        waiting.join().unwrap();
    }
    assert_eq!(*lock(&order), vec![1, 2]);
}

#[test]
fn a_stopped_operation_leaves_the_queue_without_its_turn() {
    let owner = std::sync::Arc::new(BoardOwner::default());
    let _first = owner.take(&AtomicBool::new(false)).unwrap();
    let refused = owner.take(&AtomicBool::new(true)).err().unwrap();
    assert!(refused.contains("stopped"), "{refused}");
    assert_eq!(lock(&owner.queue).1.len(), 1);
}

#[test]
fn only_a_router_operation_that_sends_needs_the_air() {
    use oer_lab_records::router::{CAPTURE_OCTETS, CaptureWidth, RouterOperation};
    let board = || "02:00:00:00:00:01".to_owned();
    let alone = [Claim::board(&board()), Claim::shared(ROUTER)];
    let router = Operation::Router {
        request: RouterOperation::StopAccessPoint,
    };
    assert!(air_refusal(&router, &alone).is_some());
    assert!(air_refusal(&router, &[Claim::shared(ROUTER), Claim::shared(AIR)]).is_none());
    // A capture only listens, and a board's radio works only on its image's command.
    for operation in [
        Operation::Router {
            request: RouterOperation::MonitorCapture {
                channel: 13,
                width: CaptureWidth::Ht20,
                octets: CAPTURE_OCTETS,
            },
        },
        Operation::Flash {
            board: board(),
            bundle: "bundle".to_owned(),
            image: oer_lab_records::journal::ImageIdentity {
                name: "aes".to_owned(),
                sha256: String::new(),
                commit: None,
                dirty: None,
                origin: "test".to_owned(),
            },
            owner: "ann".to_owned(),
            skip_carried: false,
        },
        Operation::FlashConsole {
            board: board(),
            bundle: "bundle".to_owned(),
            image: oer_lab_records::journal::ImageIdentity {
                name: "aes".to_owned(),
                sha256: String::new(),
                commit: None,
                dirty: None,
                origin: "test".to_owned(),
            },
            owner: "ann".to_owned(),
        },
        Operation::Reset {
            board: board(),
            path: None,
        },
        Operation::Console {
            board: board(),
            reset: true,
        },
        Operation::PowerCycle { board: board() },
    ] {
        assert!(air_refusal(&operation, &alone).is_none(), "{operation:?}");
    }
}

/// A write into a console on a host seam: every stage logs itself and
/// fails when told; its console logs when it is released.
struct Steps {
    log: std::rc::Rc<std::cell::RefCell<Vec<&'static str>>>,
    fails: Option<&'static str>,
}

struct HeldConsole(std::rc::Rc<std::cell::RefCell<Vec<&'static str>>>);

impl Drop for HeldConsole {
    fn drop(&mut self) {
        self.0.borrow_mut().push("console released");
    }
}

impl Steps {
    fn step(&self, stage: &'static str) -> Result<()> {
        self.log.borrow_mut().push(stage);
        if self.fails == Some(stage) {
            Err(format!("{stage} refused"))
        } else {
            Ok(())
        }
    }
}

impl IntoConsole for Steps {
    type Written = &'static str;
    type Console = HeldConsole;

    fn write(&mut self) -> Result<&'static str> {
        self.step("write").map(|()| "digest-of-the-bundle")
    }

    fn receipt(&self, written: &&'static str) -> serde_json::Value {
        serde_json::json!({ "digest": written })
    }

    fn open(&mut self) -> Result<HeldConsole> {
        self.step("open").map(|()| HeldConsole(self.log.clone()))
    }

    fn start(&mut self, _: &mut HeldConsole) -> Result<()> {
        self.step("start")
    }

    fn confirm(&mut self, _: &'static str) -> Result<()> {
        self.step("confirm")
    }

    fn journal(&mut self) -> Result<()> {
        self.step("journal")
    }

    fn stream(&mut self, console: HeldConsole) -> Result<()> {
        let streamed = self.step("stream");
        drop(console);
        streamed
    }
}

fn into_console_failing(
    fails: Option<&'static str>,
) -> (Result<serde_json::Value>, Vec<&'static str>) {
    let log = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let result = into_console(&mut Steps {
        log: log.clone(),
        fails,
    });
    let log = log.borrow().clone();
    (result, log)
}

#[test]
fn a_write_into_a_console_runs_its_stages_in_order_and_answers_its_receipt() {
    let (result, log) = into_console_failing(None);
    assert_eq!(
        result,
        Ok(serde_json::json!({ "written": true, "receipt": { "digest": "digest-of-the-bundle" } }))
    );
    assert_eq!(
        log,
        [
            "write",
            "open",
            "start",
            "confirm",
            "journal",
            "stream",
            "console released"
        ]
    );
}

#[test]
fn every_failure_after_the_write_keeps_its_stage_and_the_receipt() {
    let (refused, log) = into_console_failing(Some("write"));
    let refused = refused.unwrap_err();
    assert!(
        refused.contains("the write failed") && !refused.contains("receipt"),
        "{refused}"
    );
    assert_eq!(log, ["write"]);
    let all = ["write", "open", "start", "confirm", "journal", "stream"];
    for (stage, named, reached) in [
        // Before any reset line moves: not started, exactly.
        (
            "open",
            "the console's opening failed",
            "written, not started",
        ),
        // The reset's failure may follow its edge: unconfirmed.
        (
            "start",
            "the start's reset failed",
            "the reset may have started the image, its start unconfirmed",
        ),
        (
            "confirm",
            "the start's confirmation failed",
            "its start unconfirmed",
        ),
        (
            "journal",
            "the journal failed",
            "written and started, not journaled",
        ),
        (
            "stream",
            "the console failed",
            "written, started and journaled",
        ),
    ] {
        let (result, log) = into_console_failing(Some(stage));
        let error = result.unwrap_err();
        assert!(
            error.contains(named)
                && error.contains(reached)
                && error.contains("digest-of-the-bundle"),
            "{stage}: {error}"
        );
        // Nothing after the failed stage runs; an opened console is released.
        let ran = all.iter().position(|step| *step == stage).unwrap() + 1;
        let mut expected: Vec<&str> = all[..ran].to_vec();
        if stage != "open" {
            expected.push("console released");
        }
        assert_eq!(log, expected, "{stage}");
    }
}

#[test]
fn the_owners_reset_failure_after_the_edge_is_never_not_started() {
    let (result, _) = into_console_failing(Some("start"));
    let error = result.unwrap_err();
    assert!(!error.contains("not started"), "{error}");
    assert!(
        error.contains("unconfirmed") && error.contains("receipt"),
        "{error}"
    );
}

/// Where the made-up sysfs lies.
const DEVICES: &str = "/sys/bus/usb/devices";

fn attached(location: &str, mac: &str) -> oer_board_device::boards::Attached {
    oer_board_device::boards::Attached {
        location: location.to_owned(),
        mac: mac.to_owned(),
        tty: None,
    }
}

#[test]
fn a_hub_report_that_could_not_be_read_is_every_attached_board_s_power_cause() {
    let stand = Stand::parse(
        "schema = 2\n[[board]]\nid = \"b\"\nusb-serial = \"02:00:00:00:01:D0\"\nchip = \"esp32s31\"\n",
    )
    .unwrap();
    let boards = [
        attached("3-8.3.4.4", "02:00:00:00:01:D0"),
        attached("3-9.1", "02:00:00:00:03:00"),
    ];
    let cause = "uhubctl's report line 3 `x` is neither a hub's header nor a port";
    let listed = inventory(
        &Memory::new(),
        Some(&stand),
        Err(cause),
        Path::new(DEVICES),
        &boards,
    );
    assert_eq!(listed.len(), 2);
    for board in &listed {
        assert_eq!(board.power, Err(cause.to_owned()), "{board:?}");
    }
    // The rest of each board is as without a report.
    assert_eq!(listed[0].id.as_deref(), Some("b"));
    assert_eq!(listed[0].hub_port.as_deref(), Some("3-8.3.4:4"));
    assert_eq!(listed[1].id, None);
    assert_eq!(listed[1].hub_port.as_deref(), Some("3-9:1"));
}

#[test]
fn a_read_hub_report_answers_each_board_s_power_by_its_own_port() {
    let report = oer_lab_model::hubs::parse(
        "Current status for hub 3-9 [1a40:0101 Hub, USB 2.00, 4 ports, nops]\n\
         \x20 Port 1: 0103 power enable connect [303a:1001 x 02:00:00:00:03:00]\n",
    )
    .unwrap();
    let listed = inventory(
        &Memory::new(),
        None,
        Ok(&report),
        Path::new(DEVICES),
        &[
            attached("3-9.1", "02:00:00:00:03:00"),
            attached("3-7.1", "02:00:00:00:01:D0"),
        ],
    );
    assert_eq!(
        listed
            .iter()
            .map(|board| board.power.clone())
            .collect::<Vec<_>>(),
        [
            Err("hub 3-9 does not switch power per port".to_owned()),
            Err("uhubctl reports no hub 3-7".to_owned()),
        ]
    );
}

#[test]
fn no_attached_board_lists_nothing_whatever_the_report() {
    assert_eq!(
        inventory(&Memory::new(), None, Err("unread"), Path::new(DEVICES), &[]),
        []
    );
}

#[test]
fn a_sysfs_that_could_not_be_read_is_the_board_s_power_cause_with_its_next_step() {
    let report = oer_lab_model::hubs::parse(
        "Current status for hub 3-9 [1a40:0101 Hub, USB 2.00, 4 ports, ppps]\n\
         \x20 Port 1: 0103 power enable connect [303a:1001 x 02:00:00:00:03:00]\n",
    )
    .unwrap();
    // The hub's node is a file: what hangs on its port is unknown.
    let fs = Memory::new();
    let hub = Path::new(DEVICES).join("3-9");
    fs.put(&hub, b"").unwrap();
    let listed = inventory(
        &fs,
        None,
        Ok(&report),
        Path::new(DEVICES),
        &[attached("3-9.1", "02:00:00:00:03:00")],
    );
    let why = listed[0].power.clone().unwrap_err();
    assert!(
        why.contains(&format!("{} could not be read", hub.display())),
        "{why}"
    );
    assert!(why.ends_with("then ask again"), "{why}");
}

#[test]
fn a_lease_s_end_resets_over_rts_where_the_ladder_lists_it_wherever_it_stands() {
    let stand = |reset: &str| {
        Stand::parse(&format!(
            "schema = 2\n[[board]]\nid = \"b\"\nusb-serial = \"02:00:00:00:01:D0\"\n\
             chip = \"esp32s31\"\nreset = {reset}\n"
        ))
        .unwrap()
    };
    let mac = "02:00:00:00:01:D0";
    for (reset, path) in [
        (r#"["usb-jtag-rts", "jtag", "power"]"#, Some(ResetPath::Rts)),
        // Not through the ladder's first rung: RTS itself.
        (r#"["power", "usb-jtag-rts"]"#, Some(ResetPath::Rts)),
        (r#"["jtag", "usb-jtag-rts"]"#, Some(ResetPath::Rts)),
        (r#"["jtag", "power"]"#, None),
        ("[]", None),
    ] {
        assert_eq!(settling(&stand(reset), mac), Ok(path), "{reset}");
    }
    // A board the stand file does not name is the error, never "no reset".
    let error = settling(&stand("[]"), "02:00:00:00:09:09").unwrap_err();
    assert!(!error.is_empty());
}

/// The stand's drivers on `fs`, its stand file at [`STAND_FILE`].
fn drivers(fs: &Memory) -> StandDrivers {
    let fs: Arc<dyn oer_os_files::FileSystem> = Arc::new(fs.clone());
    StandDrivers::new(
        oer_os_process::Parent::test_owner(),
        Arc::clone(&fs),
        PathBuf::from("/repository"),
        PathBuf::from(STAND_FILE),
        Journal::at(fs, "/state/journal.jsonl"),
        PathBuf::from("/state/phone.json"),
    )
}

const STAND_FILE: &str = "/config/stand.toml";

#[test]
fn a_stand_file_that_cannot_be_looked_at_refuses_the_resources() {
    let fs = Memory::new();
    // No stand file yet: no resource.
    assert_eq!(Drivers::resources(&drivers(&fs)), Ok(Vec::new()));
    // The stand file holds credentials: it is the user's alone.
    fs.create_dir(Path::new("/config")).unwrap();
    fs.create_new(Path::new(STAND_FILE), 0o600)
        .unwrap()
        .write_all(
            b"schema = 2\n[[board]]\nid = \"b\"\nusb-serial = \"02:00:00:00:01:D0\"\nchip = \"esp32s31\"\n",
        )
        .unwrap();
    assert_eq!(
        Drivers::resources(&drivers(&fs)),
        Ok(vec!["board:02:00:00:00:01:D0".to_owned()])
    );
    // One that cannot be looked at is no missing stand file.
    fs.fail(
        oer_os_files::Operation::Metadata,
        Fault::Refuse(Errno::ACCESS),
    );
    let refusal = Drivers::resources(&drivers(&fs)).unwrap_err();
    assert!(refusal.contains(STAND_FILE), "{refusal}");
    assert!(refusal.contains("ermission denied"), "{refusal}");
}

#[test]
fn an_examination_names_each_hart_s_registers_or_why_it_was_not_read() {
    use oer_board_device::openocd::{HartState, HartView};
    let examination = oer_lab_board::stand::BoardExamination {
        harts: vec![
            HartView {
                target: String::from("chip.cpu0"),
                state: HartState::Examined(vec![
                    (String::from("pc"), Some(0x2f81_f5a2)),
                    (String::from("mtval"), None),
                ]),
            },
            HartView {
                target: String::from("chip.cpu1"),
                state: HartState::Unexamined(String::from("Target not examined yet")),
            },
        ],
        reset_cause: Some(3),
        boot_stage: Some(oer_lab_board::stand::BootStageRead {
            word: RUNTIME_ENTERED,
            stage: oer_soc_espressif_family_contracts_layout::boot_stage::BootStage::read(
                RUNTIME_ENTERED,
            ),
        }),
    };
    assert_eq!(
        super::examination_json(&examination),
        serde_json::json!({
            "harts": [
                {"target": "chip.cpu0", "registers": {"pc": 0x2f81_f5a2_u32, "mtval": null}},
                {"target": "chip.cpu1", "unexamined": "Target not examined yet"},
            ],
            "reset_cause": 3,
            "boot_stage": {"word": "0xb0070009", "stage": "RUNTIME"},
        })
    );
    // A word that records no stage keeps its raw value; an unread word is
    // null.
    let garbage = oer_lab_board::stand::BoardExamination {
        harts: Vec::new(),
        reset_cause: None,
        boot_stage: Some(oer_lab_board::stand::BootStageRead {
            word: 0xdead_beef,
            stage: None,
        }),
    };
    assert_eq!(
        super::examination_json(&garbage)["boot_stage"],
        serde_json::json!({"word": "0xdeadbeef", "stage": null})
    );
    let unread = oer_lab_board::stand::BoardExamination {
        boot_stage: None,
        ..garbage
    };
    assert!(super::examination_json(&unread)["boot_stage"].is_null());
}

/// The word of the runtime's entry (`BootStage::RuntimeEntered`).
const RUNTIME_ENTERED: u32 = 0xb007_0009;

#[test]
fn a_port_stays_off_no_longer_than_the_bound_and_no_shorter_than_a_second() {
    let drivers = drivers(&Memory::new());
    let port = PortNumber::new(1).unwrap();
    for off in [
        Duration::ZERO,
        LONGEST_OFF + Duration::from_secs(1),
        Duration::from_secs(u64::MAX),
    ] {
        let refused = drivers.hub_port("top", port, off, &[]).unwrap_err();
        assert!(refused.contains("60 s at most"), "{refused}");
    }
    let unknown = drivers.hub_port("top", port, LONGEST_OFF, &[]).unwrap_err();
    assert!(!unknown.contains("at most"), "{unknown}");
}

/// A stand file with a phone, which nothing here ever asks: `adb` is not run.
fn with_a_phone(fs: &Memory) {
    fs.create_dir(Path::new("/config")).unwrap();
    fs.create_dir(Path::new("/state")).unwrap();
    fs.create_new(Path::new(STAND_FILE), 0o600)
        .unwrap()
        .write_all(b"schema = 2\n[phone]\nkind = \"slate\"\nadb-serial = \"0a1b2c3d\"\n")
        .unwrap();
}

#[test]
fn the_phone_is_a_resource_that_a_lease_of_the_whole_stand_does_not_need() {
    let fs = Memory::new();
    with_a_phone(&fs);
    let drivers = drivers(&fs);
    assert_eq!(Drivers::resources(&drivers), Ok(vec![PHONE.to_owned()]));
    assert_eq!(drivers.prepare(PHONE, &[Claim::stand()]), Ok(()));
    // One that names it hears why it cannot be had, and not its serial number.
    let refused = drivers
        .prepare(PHONE, &[Claim::exclusive(PHONE)])
        .unwrap_err();
    assert!(refused.contains("slate"), "{refused}");
    let stand = format!("{:?}", drivers.stand().unwrap());
    assert!(!stand.contains("0a1b2c3d"), "{stand}");
}

#[test]
fn a_phone_operation_needs_the_phone_and_the_air_where_it_sends() {
    use oer_lab_records::router::EchoCount;
    let ping = Operation::Phone {
        request: PhoneOperation::Ping {
            address: std::net::Ipv4Addr::LOCALHOST,
            count: EchoCount::Ten,
        },
    };
    let state = Operation::Phone {
        request: PhoneOperation::State,
    };
    let phone = Claim::exclusive(PHONE);
    assert!(air_refusal(&ping, std::slice::from_ref(&phone)).is_some());
    assert!(air_refusal(&ping, &[phone.clone(), Claim::shared(AIR)]).is_none());
    assert!(air_refusal(&state, &[phone]).is_none());
}

/// A laptop whose stand file names an interface that is none: nothing of the host is asked.
#[test]
fn the_laptop_s_radio_is_a_resource_that_a_lease_of_the_whole_stand_does_not_need() {
    let fs = Memory::new();
    fs.create_dir(Path::new("/config")).unwrap();
    let write = |text: &[u8]| {
        oer_os_files::write(&fs, Path::new(STAND_FILE), text, 0o600).unwrap();
    };
    write(b"schema = 2\n[local_station]\ncountry = \"DE\"\n");
    assert_eq!(Drivers::resources(&drivers(&fs)), Ok(Vec::new()));
    write(b"schema = 2\n[local_station]\ninterface = \"no such name\"\n");
    let drivers = drivers(&fs);
    assert_eq!(Drivers::resources(&drivers), Ok(vec![LAPTOP.to_owned()]));
    assert_eq!(drivers.prepare(LAPTOP, &[Claim::stand()]), Ok(()));
    assert!(
        drivers
            .prepare(LAPTOP, &[Claim::exclusive(LAPTOP)])
            .is_err()
    );
}
