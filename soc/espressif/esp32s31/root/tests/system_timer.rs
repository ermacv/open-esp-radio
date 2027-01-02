use oer_portable_machine_mmio::InterruptSource;
use oer_soc_espressif_esp32s31_pac::Interrupt;
use oer_soc_espressif_esp32s31_root::system_timer::{
    SystimerAlarm0, SystimerAlarm1, SystimerAlarm2,
};

#[test]
fn each_comparator_s_interrupt_is_its_own_source() {
    assert_eq!(
        [
            <SystimerAlarm0 as InterruptSource>::SOURCE,
            <SystimerAlarm1 as InterruptSource>::SOURCE,
            <SystimerAlarm2 as InterruptSource>::SOURCE,
        ],
        [
            Interrupt::SYSTIMER_TARGET0.source(),
            Interrupt::SYSTIMER_TARGET1.source(),
            Interrupt::SYSTIMER_TARGET2.source(),
        ]
    );
}
