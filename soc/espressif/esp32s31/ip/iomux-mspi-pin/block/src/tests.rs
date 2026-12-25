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

/// One point after another over words that hold something else: the strobe's two delays
/// or every other pad's, and nothing beside them.
#[test]
fn a_point_delays_the_strobe_or_every_other_pad() {
    for fill in [0, u32::MAX] {
        let mut log = JournalLog::new(AsWritten);
        let memory = log.block(regions::iomux_mspi_pin::REGION, fill);
        let words = || IomuxMspiPsramPins::new(Block::hooked(&log, memory).expect("the words"));
        let mut pads = PsramPads::new(words());
        assert_eq!(ReadPoint::walk().count(), READ_POINTS);
        for (point, number) in ReadPoint::walk().zip(0..) {
            pads.read_at(point);
            let pins = words();
            let strobe = pins.read_psram_dqs_0_pin0();
            let (delay, others): (u32, u32) = if number < 15 {
                (15 - number, 0)
            } else {
                (0, number - 15)
            };
            assert_eq!(strobe.reg_psram_dqs_0_phase(), RegPsramDqs0Phase::Deg67);
            assert_eq!(strobe.reg_psram_dqs_0_delay_90().get(), delay, "{number}");
            assert_eq!(strobe.reg_psram_dqs_0_delay_270().get(), delay, "{number}");
            assert_eq!(strobe.reg_psram_dqs_0_xpd(), fill != 0);
            for other in [
                pins.read_psram_d_pin0().reg_psram_d_dlc(),
                pins.read_psram_q_pin0().reg_psram_q_dlc(),
                pins.read_psram_wp_pin0().reg_psram_wp_dlc(),
                pins.read_psram_hold_pin0().reg_psram_hold_dlc(),
                pins.read_psram_dq4_pin0().reg_psram_dq4_dlc(),
                pins.read_psram_dq5_pin0().reg_psram_dq5_dlc(),
                pins.read_psram_dq6_pin0().reg_psram_dq6_dlc(),
                pins.read_psram_dq7_pin0().reg_psram_dq7_dlc(),
                pins.read_psram_ck_pin0().reg_psram_ck_dlc(),
                pins.read_psram_cs_pin0().reg_psram_cs_dlc(),
            ] {
                assert_eq!(other.get(), others, "{number}");
            }
            let drive = pins.read_psram_ck_pin0().reg_psram_ck_drv();
            assert_eq!(drive.get(), fill & 7, "the drive is not the point's");
        }
        assert_eq!(ReadPoint::UNDELAYED.number().get(), 15);
    }
}
