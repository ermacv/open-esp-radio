use super::*;
use crate::power::HubPort;

fn entry(chip: &str) -> oer_tools_lab_model::Board {
    oer_tools_lab_model::Stand::parse(&format!(
        "schema = 2\n[[board]]\nid = \"b\"\nusb-serial = \"02:00:00:00:00:01\"\n\
         chip = \"{chip}\"\nreset = [\"jtag\", \"power\"]\n"
    ))
    .unwrap()
    .boards
    .remove(0)
}

fn with(chip: &str, power: BoardPower) -> Board {
    Board::with_power(
        oer_tools_os_process::Parent::test_owner(),
        &entry(chip),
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
            port: 2,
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

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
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
    let repository = tempfile::tempdir().unwrap();
    std::fs::create_dir(repository.path().join("chips")).unwrap();
    let refused = powered("esp32c5")
        .profiled(repository.path())
        .unwrap_err()
        .to_string();
    assert!(refused.contains("board `b`"), "{refused}");
    assert!(refused.contains("unsupported chip `esp32c5`"), "{refused}");
    assert!(refused.contains("hub port's power"), "{refused}");
}

#[test]
fn a_chip_with_a_profile_yields_its_profiled_board() {
    let board = powered("esp32s31").profiled(&root()).unwrap();
    assert!(!board.espflash_chip.is_empty());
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
    let board = refused("esp32s31").profiled(&root()).unwrap();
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
    let board = refused("esp32s31").profiled(&root()).unwrap();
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
