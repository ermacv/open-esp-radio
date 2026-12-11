use super::*;
use crate::radio::phy::registers::host::with_registers_memory;

/// A word no gate field of the host memory decides: every lane the same.
const FILL: u32 = 0x5a5a_5a5a;

/// The modem register bus set as `open` says: clock, APB clock and reset
/// through their own fields, every other bit as the fill left it.
fn gate<P: RadioPlacement>(
    registers: &mut RadioPhyRegisters<P>,
    clock: bool,
    apb: bool,
    reset: bool,
) {
    let parts = &mut registers.peripherals;
    parts.hp_sys_clkrst_radio.modify_modem_ctrl0(|w| {
        w.set_reg_modem_clk_en(if clock {
            RegModemClkEn::Enabled
        } else {
            RegModemClkEn::Disabled
        });
    });
    parts.hp_sys_clkrst_radio.modify_modem_conf(|w| {
        w.assign_modem_apb_clk_en(apb).assign_modem_rst_en(reset);
    });
}

#[test]
fn the_modem_words_are_read_only_behind_an_open_register_bus() {
    for (clock, apb, reset, open) in [
        (true, true, false, true),
        (false, true, false, false),
        (true, false, false, false),
        (true, true, true, false),
    ] {
        let ((words, modem), _) = with_registers_memory(FILL, |registers| {
            gate(registers, clock, apb, reset);
            let (words, bus) = registers.observe_power();
            let modem = match bus {
                ModemBus::Open { words, .. } => Some(words),
                ModemBus::Closed => None,
            };
            (words, modem)
        });
        assert_eq!(
            modem.is_some(),
            open,
            "clock {clock}, apb {apb}, reset {reset}"
        );
        // The PMU's words answer whatever the gate: as the memory holds them.
        assert_eq!(
            [
                words.pmu_hp_active_icg_modem,
                words.pmu_hp_active_hp_ck_power,
                words.pmu_rf_pwc,
                words.pmu_ana_peri_pwr_ctrl,
            ],
            [FILL; 4]
        );
        if let Some(modem) = modem {
            assert_eq!(modem.syscon_clk_conf, FILL);
            assert_eq!(modem.lpcon_tick_conf, FILL);
        }
    }
}

#[test]
fn a_snapshot_writes_nothing() {
    let (before, after) = {
        let (_, before) =
            with_registers_memory(FILL, |registers| gate(registers, true, true, false));
        let (_, after) = with_registers_memory(FILL, |registers| {
            gate(registers, true, true, false);
            let _ = registers.observe_power();
        });
        (before, after)
    };
    assert_eq!(before, after, "every part's memory as the gate left it");
}

/// The baseband's gates as one case sets them, each through the HAL's own
/// operation: the 22M..160x1 group, the 44M gate, the 80x1 gate, the Wi-Fi
/// APB gate, and its reset.
#[derive(Clone, Copy, Debug)]
struct Baseband {
    group: ClockGate,
    gate_44m: ClockGate,
    gate_80x1: ClockGate,
    apb: ClockGate,
    reset: Reset,
}

use oer_chips_esp32s31_pac::dictionaries::{ClockGate, Reset};

const OPEN: Baseband = Baseband {
    group: ClockGate::Enabled,
    gate_44m: ClockGate::Enabled,
    gate_80x1: ClockGate::Enabled,
    apb: ClockGate::Enabled,
    reset: Reset::Released,
};

/// What `observe_baseband` answers over a journal whose memory holds what
/// was written, the modem register bus open and the baseband as `baseband`
/// says, with the AGC's word read only behind its proof; and the journal's
/// accesses to `WIFI_BB` and its writes from the observation on.
fn observed(baseband: Baseband) -> (Result<(), BasebandClosed>, usize, usize) {
    use crate::radio::modem::ops;
    use crate::radio::phy::registers::journal::{RadioMemories, with_hardware};
    use oer_tools_test_journal::{AsWritten, Direction, JournalLog};
    let mut log = JournalLog::new(AsWritten);
    let memories = RadioMemories::new(&mut log, 0);
    let (answer, first) = with_hardware(&log, memories, |hardware| {
        let registers = &mut *hardware.registers;
        gate(registers, true, true, false);
        let syscon = &mut registers.peripherals.modem_syscon_clock_reset;
        ops::set_modem_wifi_baseband_clocks(syscon, baseband.group);
        ops::set_modem_wifi_baseband_44m_clock(syscon, baseband.gate_44m);
        ops::set_bluetooth_wifi_baseband_80x1_clock(syscon, baseband.gate_80x1);
        ops::set_modem_wifi_apb_clock(syscon, baseband.apb);
        ops::set_wifi_baseband_reset(syscon, baseband.reset);
        let first = log.accesses().len();
        let registers = &*registers;
        let (_, bus) = registers.observe_power();
        let ModemBus::Open { proof, .. } = bus else {
            panic!("the modem register bus is set open");
        };
        let answer = registers.observe_baseband(&proof).map(|open| {
            let _ = registers.observe_agc_antenna_control(&open);
        });
        (answer, first)
    })
    .expect("each memory holds its block's window");
    let after = &log.accesses()[first..];
    let wifi_bb = after
        .iter()
        .filter(|access| access.region == crate::regions::wifi_bb::REGION)
        .count();
    let writes = after
        .iter()
        .filter(|access| access.direction == Direction::Write)
        .count();
    (answer, wifi_bb, writes)
}

#[test]
fn the_baseband_opens_only_with_every_gate_on_and_its_reset_released() {
    // Open: the AGC's word is read, once, and nothing is written.
    assert_eq!(observed(OPEN), (Ok(()), 1, 0));
    // Each gate off alone, then the reset alone, then all closed: no
    // `WIFI_BB` word is touched and nothing is written.
    let off = ClockGate::Disabled;
    for (case, closed) in [
        ("group", Baseband { group: off, ..OPEN }),
        (
            "44m",
            Baseband {
                gate_44m: off,
                ..OPEN
            },
        ),
        (
            "80x1",
            Baseband {
                gate_80x1: off,
                ..OPEN
            },
        ),
        ("apb", Baseband { apb: off, ..OPEN }),
    ] {
        let (answer, wifi_bb, writes) = observed(closed);
        assert!(
            matches!(answer, Err(BasebandClosed::Gated { .. })),
            "{case}: {answer:?}"
        );
        assert_eq!((wifi_bb, writes), (0, 0), "{case}");
    }
    assert_eq!(
        observed(Baseband {
            reset: Reset::Asserted,
            ..OPEN
        }),
        (Err(BasebandClosed::InReset), 0, 0)
    );
    let (answer, wifi_bb, writes) = observed(Baseband {
        group: off,
        gate_44m: off,
        gate_80x1: off,
        apb: off,
        reset: Reset::Asserted,
    });
    assert!(
        matches!(answer, Err(BasebandClosed::GatedInReset { .. })),
        "{answer:?}"
    );
    assert_eq!((wifi_bb, writes), (0, 0));
}

#[test]
fn a_closed_baseband_names_the_gates_word_as_read() {
    let (answer, _, _) = observed(Baseband {
        apb: ClockGate::Disabled,
        ..OPEN
    });
    let (one_off, all_off) = {
        let Err(BasebandClosed::Gated { clk_conf1 }) = answer else {
            panic!("{answer:?}");
        };
        let (every_gate_off, _, _) = observed(Baseband {
            group: ClockGate::Disabled,
            gate_44m: ClockGate::Disabled,
            gate_80x1: ClockGate::Disabled,
            apb: ClockGate::Disabled,
            reset: Reset::Released,
        });
        let Err(BasebandClosed::Gated { clk_conf1: none }) = every_gate_off else {
            panic!("{every_gate_off:?}");
        };
        (clk_conf1, none)
    };
    // The word of one gate off differs from the word of all off: it is the
    // word as the memory holds it, not a constant.
    assert_ne!(one_off, all_off);
    assert_eq!(all_off, 0);
}
