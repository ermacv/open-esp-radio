//! The pads' atom over the journal, read back through the PAC's view.

use oer_portable_machine_mmio::Block;
use oer_portable_machine_model::{AsWritten, Direction, JournalLog};
use oer_soc_espressif_esp32s31_pac::iomux_mspi_pin::IomuxMspiPsramPins;
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::*;

#[test]
fn every_psram_pad_drives_at_two_and_the_strobe_is_powered() {
    for fill in [0, u32::MAX] {
        let mut log = JournalLog::new(AsWritten);
        let memory = log.block(regions::iomux_mspi_pin::REGION, fill);
        PsramPads::new(IomuxMspiPsramPins::new(
            Block::hooked(&log, memory).expect("the words"),
        ))
        .configure();
        let writes = log
            .accesses()
            .iter()
            .filter(|access| access.direction == Direction::Write)
            .count();
        assert_eq!(writes, 11, "one store a pad");
        let pins = IomuxMspiPsramPins::new(Block::hooked(&log, memory).expect("the words"));
        let drives = [
            pins.read_psram_d_pin0().reg_psram_d_drv(),
            pins.read_psram_q_pin0().reg_psram_q_drv(),
            pins.read_psram_wp_pin0().reg_psram_wp_drv(),
            pins.read_psram_hold_pin0().reg_psram_hold_drv(),
            pins.read_psram_dq4_pin0().reg_psram_dq4_drv(),
            pins.read_psram_dq5_pin0().reg_psram_dq5_drv(),
            pins.read_psram_dq6_pin0().reg_psram_dq6_drv(),
            pins.read_psram_dq7_pin0().reg_psram_dq7_drv(),
            pins.read_psram_dqs_0_pin0().reg_psram_dqs_0_drv(),
            pins.read_psram_ck_pin0().reg_psram_ck_drv(),
            pins.read_psram_cs_pin0().reg_psram_cs_drv(),
        ];
        assert!(drives.iter().all(|drive| drive.get() == 2));
        assert!(pins.read_psram_dqs_0_pin0().reg_psram_dqs_0_xpd());
    }
}
