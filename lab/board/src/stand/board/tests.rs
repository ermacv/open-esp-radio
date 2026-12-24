use oer_os_files::Memory;

use super::*;
use crate::power::HubPort;

fn entry(chip: &str, reset: &str) -> oer_lab_model::Board {
    oer_lab_model::Stand::parse(&format!(
        "schema = 2\n[[board]]\nid = \"b\"\nusb-serial = \"02:00:00:00:00:01\"\n\
         chip = \"{chip}\"\nreset = {reset}\n"
    ))
    .unwrap()
    .boards
    .remove(0)
}

fn with(chip: &str, power: BoardPower) -> Board {
    with_ladder(chip, "[\"jtag\", \"power\"]", power)
}

fn with_ladder(chip: &str, reset: &str, power: BoardPower) -> Board {
    Board::with_power(
        oer_os_process::Parent::test_owner(),
        Arc::new(Memory::new()),
        &entry(chip, reset),
        PathBuf::from("/dev/serial/by-id/none"),
        power,
    )
    .unwrap()
}

fn powered(chip: &str) -> Board {
    with(
        chip,
        BoardPower::Port(HubPower::new(HubPort {
            location: "1-1".to_owned(),
            port: oer_lab_model::hubs::PortNumber::new(2).unwrap(),
        })),
    )
}

/// A board whose ladder lists `power` on a port the hub's policy refuses.
fn refused(chip: &str) -> Board {
    with(
        chip,
        BoardPower::Unknown(crate::power::PortUnknown::Refused(
            "port 2 of hub bottom is protected in the stand file".to_owned(),
        )),
    )
}

/// The second stage of `chip` this build compiled in.
fn stage(chip: &str) -> oer_build_chip_boot_chain::Result<SecondStage> {
    oer_build_chip_boot_chain::tracked::second_stage(chip).map(|(stage, _)| stage)
}

/// `board` with the profile of `chip` this build compiled in, without a
/// reset cause.
fn profiled(board: Board, chip: &str) -> ProfiledBoard {
    board
        .with_profile(
            oer_build_chip_profile::Profile::tracked(chip),
            stage(chip),
            None,
        )
        .unwrap()
}

#[test]
fn a_board_without_a_chip_profile_keeps_its_hub_power() {
    let board = powered("esp32c5");
    assert!(board.has_power());
    assert_eq!(board.chip(), "esp32c5");
    assert!(board.require_power().is_ok());
}

#[test]
fn only_chip_dependent_operations_need_the_profile() {
    let refused = powered("esp32c5")
        .with_profile(
            oer_build_chip_profile::Profile::tracked("esp32c5"),
            stage("esp32c5"),
            None,
        )
        .unwrap_err()
        .to_string();
    assert!(refused.contains("board `b`"), "{refused}");
    assert!(refused.contains("esp32c5"), "{refused}");
    assert!(refused.contains("hub port's power"), "{refused}");
}

#[test]
fn a_chip_with_a_profile_yields_its_profiled_board() {
    let board = profiled(powered("esp32s31"), "esp32s31");
    assert!(!board.espflash_chip.is_empty());
    // The boot's stage word, below the second stage's retained reserve.
    assert_eq!(board.boot_stage_word, Some(STAGE));
    assert!(board.has_power());
    let steps = board
        .rungs()
        .iter()
        .map(|rung| rung.step())
        .collect::<Vec<_>>();
    assert_eq!(steps, [RecoveryStep::JtagReset, RecoveryStep::PowerCycle]);
}

#[test]
fn a_power_step_whose_port_is_unknown_answers_its_cause_where_power_is_asked() {
    let board = refused("esp32s31");
    assert!(!board.has_power());
    for refusal in [
        board.require_power().unwrap_err().to_string(),
        board.power_reset().unwrap_err().to_string(),
        board.power_cycle_observed().unwrap_err().to_string(),
    ] {
        assert!(refusal.contains("resets by power"), "{refusal}");
        assert!(refusal.contains("is protected"), "{refusal}");
        assert!(refusal.contains("hub's policy"), "{refusal}");
    }
    // Without `power` in its ladder the board is told to add it.
    let refusal = with("esp32s31", BoardPower::NotInLadder)
        .require_power()
        .unwrap_err()
        .to_string();
    assert!(refusal.contains("add `power`"), "{refusal}");
}

#[test]
fn the_power_rung_stays_in_the_ladder_and_fails_with_its_cause() {
    let board = profiled(refused("esp32s31"), "esp32s31");
    let rungs = board.rungs();
    assert_eq!(
        rungs.iter().map(|rung| rung.step()).collect::<Vec<_>>(),
        [RecoveryStep::JtagReset, RecoveryStep::PowerCycle]
    );
    let refusal = rungs[1].reset().unwrap_err().to_string();
    assert!(refusal.contains("is protected"), "{refusal}");
}

#[test]
fn a_power_on_start_on_an_unknown_port_is_refused_with_the_image_written() {
    let board = profiled(refused("esp32s31"), "esp32s31");
    let refusal = board.start(Start::PowerOn).unwrap_err().to_string();
    assert!(
        refusal.contains("board `b`: the image is written and not started"),
        "{refusal}"
    );
    assert!(refusal.contains("is protected"), "{refusal}");
    assert!(refusal.contains("hub's policy"), "{refusal}");
    // The writer's own reset needs no power.
    board.start(Start::Reset).unwrap();
}

/// A rung whose reset answers `answer`, its console or its error, and
/// counts its resets.
struct Fake {
    resets: std::cell::Cell<u32>,
    answer: Result<&'static str, &'static str>,
}

impl Fake {
    fn new(answer: Result<&'static str, &'static str>) -> Self {
        Self {
            resets: std::cell::Cell::new(0),
            answer,
        }
    }
}

impl Rung for Fake {
    fn step(&self) -> RecoveryStep {
        RecoveryStep::JtagReset
    }

    fn reset(&self) -> crate::stand::Result<Option<String>> {
        self.resets.set(self.resets.get() + 1);
        match self.answer {
            Ok(console) => Ok(Some(console.to_owned())),
            Err(error) => Err(error.into()),
        }
    }
}

#[test]
fn a_first_rung_that_fails_before_it_acts_is_the_failure_by_its_name() {
    let failing = Fake::new(Err("OpenOCD is not installed"));
    let failure = first_rung(ResetStep::Jtag, &failing).unwrap_err();
    assert_eq!(
        failure,
        RestartFailed::FirstRung {
            step: ResetStep::Jtag,
            why: "OpenOCD is not installed".to_owned(),
        }
    );
    let text = failure.to_string();
    assert!(
        text.contains("first reset, `jtag`, failed: OpenOCD is not installed"),
        "{text}"
    );
    assert!(text.contains("no other reset was tried"), "{text}");
    assert!(text.ends_with(failure.fix()), "{text}");
    assert_eq!(failing.resets.get(), 1);
    // A rung that ran answers what its reset read.
    let running = Fake::new(Ok("rst:0x1 boot:0x8"));
    assert_eq!(
        first_rung(ResetStep::Jtag, &running),
        Ok(Some("rst:0x1 boot:0x8".to_owned()))
    );
}

#[test]
fn a_first_rung_that_fails_after_it_acted_is_a_failure_naming_the_act_not_a_refusal() {
    // A power rung's fault after its port was switched off and on: the
    // board was touched, and the failure carries the rung's error as it
    // came, which says so.
    let cycled = "the port was switched off and on again, but whether the board left USB and \
                  returned could not be read: the serial ports could not be enumerated: no udev";
    let rung = Fake::new(Err(cycled));
    let failure = first_rung(ResetStep::Power, &rung).unwrap_err();
    assert_eq!(
        failure,
        RestartFailed::FirstRung {
            step: ResetStep::Power,
            why: cycled.to_owned(),
        }
    );
    let text = failure.to_string();
    assert!(
        text.contains(&format!("first reset, `power`, failed: {cycled}")),
        "{text}"
    );
    assert!(!text.contains("could not be taken"), "{text}");
    assert!(!text.contains("refused"), "{text}");
    assert!(
        failure.fix().contains("says whether the board was touched"),
        "{text}"
    );
    // Taken once: a reset of unknown result is not repeated.
    assert_eq!(rung.resets.get(), 1);
}

#[test]
fn a_restart_takes_only_the_first_rung_and_fails_with_it() {
    // A first rung of `power` on a port the hub's policy refuses: nothing is
    // switched (no port is known to switch) and the later `usb-jtag-rts` is
    // not tried.
    let board = profiled(
        with_ladder(
            "esp32s31",
            "[\"power\", \"usb-jtag-rts\"]",
            BoardPower::Unknown(crate::power::PortUnknown::Refused(
                "port 2 of hub bottom is protected in the stand file".to_owned(),
            )),
        ),
        "esp32s31",
    );
    let failure = board.restart().unwrap_err();
    let failure = failure.downcast_ref::<RestartFailed>().unwrap();
    let RestartFailed::FirstRung { step, why } = failure else {
        panic!("{failure:?}");
    };
    assert_eq!(*step, ResetStep::Power);
    assert!(why.contains("is protected"), "{why}");
    // A ladder without a reset.
    let board = profiled(
        with_ladder("esp32s31", "[]", BoardPower::NotInLadder),
        "esp32s31",
    );
    let refusal = board.restart().unwrap_err();
    assert_eq!(
        refusal.downcast_ref::<RestartFailed>(),
        Some(&RestartFailed::NoReset)
    );
}

#[test]
fn a_port_that_cannot_be_read_refuses_before_any_power_or_reset() {
    let fs = Memory::new();
    let port = PathBuf::from("/dev/serial/by-id/usb-Espressif_02:00:00:00:00:01-if00");
    fs.symlink(&port, &port).unwrap();
    let board = Board::with_power(
        oer_os_process::Parent::test_owner(),
        Arc::new(fs),
        &entry("esp32s31", "[\"usb-jtag-rts\", \"power\"]"),
        port.clone(),
        BoardPower::Port(HubPower::new(HubPort {
            location: "1-1".to_owned(),
            port: oer_lab_model::hubs::PortNumber::new(2).unwrap(),
        })),
    )
    .unwrap();
    let board = profiled(board, "esp32s31");
    // Not "off USB": no download entry by power, no RTS pulse, no console.
    for refusal in [
        board.flashable_port().unwrap_err().to_string(),
        board.console(Duration::ZERO).unwrap_err().to_string(),
        board.rungs()[0].reset().unwrap_err().to_string(),
        board.reset(ResetPath::Rts).unwrap_err().to_string(),
    ] {
        assert!(refusal.contains(&port.display().to_string()), "{refusal}");
        assert!(refusal.contains("could not be read"), "{refusal}");
    }
}

/// A made-up reset-cause field: its values are never read, because the
/// proof refuses before it reaches the board.
const RESET_CAUSE: ResetCauseField = ResetCauseField {
    address: 0x6000_8000,
    bit_offset: oer_portable_values_bounded::Index::constant::<0>(),
    bit_width: oer_portable_values_bounded::Length::constant::<6>(),
    power_on: 1,
};

#[test]
fn a_power_loss_is_proven_only_with_the_profile_s_reset_cause_and_a_port() {
    // No reset cause: refused for it, whatever the board's power.
    let refusal = profiled(powered("esp32s31"), "esp32s31")
        .prove_power_loss()
        .unwrap_err()
        .to_string();
    assert!(refusal.contains("names no reset cause"), "{refusal}");
    // A reset cause: the proof goes on to the board's power, which the hub's
    // policy refuses here before anything is switched.
    let refusal = refused("esp32s31")
        .with_profile(
            oer_build_chip_profile::Profile::tracked("esp32s31"),
            stage("esp32s31"),
            Some(RESET_CAUSE),
        )
        .unwrap()
        .prove_power_loss()
        .unwrap_err()
        .to_string();
    assert!(!refusal.contains("reset cause"), "{refusal}");
    assert!(refusal.contains("is protected"), "{refusal}");
}

/// The reset cause's word and the boot's stage word of one examination.
const CAUSE: u32 = 0x2070_1030;
const STAGE: u32 = 0x2e00_7fe4;

#[test]
fn a_stage_word_that_records_no_stage_is_kept_with_no_stage() {
    use oer_soc_espressif_family_contracts_layout::boot_stage::BootStage;
    for word in [
        0,
        0xdead_beef,
        0xb007_ffff,
        BootStage::RuntimeEntered.word() ^ 0x0100_0000,
    ] {
        assert_eq!(
            boot_stage_at(&[(CAUSE, Some(3)), (STAGE, Some(word))], STAGE),
            Some(BootStageRead { word, stage: None }),
            "{word:#x}"
        );
    }
}

#[test]
fn the_stage_is_read_at_its_own_address_never_at_the_reset_cause_s() {
    use oer_soc_espressif_family_contracts_layout::boot_stage::BootStage;
    let (start, runtime) = (BootStage::Start.word(), BootStage::RuntimeEntered.word());
    for (cause, stage, expected) in [
        (runtime, start, BootStage::Start),
        (start, runtime, BootStage::RuntimeEntered),
    ] {
        for words in [
            [(CAUSE, Some(cause)), (STAGE, Some(stage))],
            [(STAGE, Some(stage)), (CAUSE, Some(cause))],
        ] {
            assert_eq!(
                boot_stage_at(&words, STAGE),
                Some(BootStageRead {
                    word: stage,
                    stage: Some(expected),
                })
            );
        }
    }
    assert_eq!(
        boot_stage_at(&[(CAUSE, Some(runtime)), (STAGE, None)], STAGE),
        None
    );
    assert_eq!(boot_stage_at(&[(CAUSE, Some(runtime))], STAGE), None);
}
