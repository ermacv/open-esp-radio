use super::*;
use crate::radio::over_journal::with_hardware;
use oer_portable_machine_model::JournalPlaces;
use oer_portable_machine_model::{Direction, JournalLog, Unmarked};
use oer_soc_espressif_esp32s31_pac::instances;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

/// What the two words of the modem register bus say: their fields' bits, the APB clock's the lowest
/// of `MODEM_CONF` and the reset's beside it.
#[derive(Clone, Copy, Debug)]
struct Bus {
    clock: RegModemClkEn,
    apb: u32,
    reset: u32,
}

impl Bus {
    const OPEN: Self = Self {
        clock: RegModemClkEn::Enabled,
        apb: 1,
        reset: 0,
    };

    /// The value of every word of the memory: the lanes of no gate's field alternate.
    const fn fill(self) -> u32 {
        0x5a5a_5a58 | self.reset << 1 | self.apb
    }

    /// `run` over a memory whose words say this.
    fn over<T>(
        self,
        run: impl for<'l> FnOnce(
            &JournalLog<FromFacts>,
            &mut RadioPhyRegisters<JournalPlaces<'l, FromFacts, Unmarked>>,
        ) -> T,
    ) -> T {
        let log = JournalLog::new(FromFacts);
        log.fill(self.fill());
        with_hardware(&log, |hardware| {
            let registers = &mut *hardware.registers;
            match self.clock {
                RegModemClkEn::Enabled => registers.peripherals.modem_clocks.open_register_bus(),
                RegModemClkEn::Disabled => registers.peripherals.modem_clocks.close_register_bus(),
            }
            run(&log, registers)
        })
    }
}

#[test]
fn the_modem_words_are_read_only_behind_an_open_register_bus() {
    for (bus, open) in [
        (Bus::OPEN, true),
        (
            Bus {
                clock: RegModemClkEn::Disabled,
                ..Bus::OPEN
            },
            false,
        ),
        (
            Bus {
                apb: 0,
                ..Bus::OPEN
            },
            false,
        ),
        (
            Bus {
                reset: 1,
                ..Bus::OPEN
            },
            false,
        ),
    ] {
        let (words, modem) = bus.over(|_, registers| {
            let (words, bus) = registers.observe_power();
            let modem = match bus {
                ModemBus::Open { words, .. } => Some(words),
                ModemBus::Closed => None,
            };
            (words, modem)
        });
        assert_eq!(modem.is_some(), open, "{bus:?}");
        // The PMU's words answer whatever the gate: as the memory holds them.
        assert_eq!(
            [
                words.pmu_hp_active_icg_modem,
                words.pmu_hp_active_hp_ck_power,
                words.pmu_rf_pwc,
            ],
            [bus.fill(); 3]
        );
        if let Some(modem) = modem {
            assert_eq!(modem.syscon_clk_conf, bus.fill());
            assert_eq!(modem.lpcon_clk_conf, bus.fill());
            assert_eq!(modem.lpcon_tick_conf, bus.fill());
        }
    }
}

#[test]
fn a_snapshot_writes_nothing() {
    let made = Bus::OPEN.over(|log, registers| {
        let begins = log.accesses().len();
        let _ = registers.observe_power();
        log.accesses().split_off(begins)
    });
    assert!(!made.is_empty(), "the snapshot reads");
    assert!(
        made.iter()
            .all(|access| access.direction == Direction::Read),
        "{made:?}"
    );
}

use oer_soc_espressif_esp32s31_pac::dictionaries::{ClockGate, Reset};

/// One of the ten `CLK_CONF1` gates the baseband's observation asks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Gate {
    Wifibb22m,
    Wifibb40m,
    Wifibb44m,
    Wifibb80m,
    Wifibb40x,
    Wifibb80x,
    Wifibb40x1,
    Wifibb80x1,
    Wifibb160x1,
    WifiApb,
}

static GATES: [Gate; 10] = [
    Gate::Wifibb22m,
    Gate::Wifibb40m,
    Gate::Wifibb44m,
    Gate::Wifibb80m,
    Gate::Wifibb40x,
    Gate::Wifibb80x,
    Gate::Wifibb40x1,
    Gate::Wifibb80x1,
    Gate::Wifibb160x1,
    Gate::WifiApb,
];

/// `gate` closed in `syscon`'s `CLK_CONF1`, its other fields kept.
fn close<P: oer_portable_machine_mmio::Placement>(
    syscon: &mut oer_soc_espressif_esp32s31_pac::modem_syscon::ModemSysconClocks<P>,
    gate: Gate,
) {
    let off = ClockGate::Disabled;
    syscon.modify_clk_conf1(|w| {
        match gate {
            Gate::Wifibb22m => w.set_clk_wifibb_22m_en(off),
            Gate::Wifibb40m => w.set_clk_wifibb_40m_en(off),
            Gate::Wifibb44m => w.set_clk_wifibb_44m_en(off),
            Gate::Wifibb80m => w.set_clk_wifibb_80m_en(off),
            Gate::Wifibb40x => w.set_clk_wifibb_40x_en(off),
            Gate::Wifibb80x => w.set_clk_wifibb_80x_en(off),
            Gate::Wifibb40x1 => w.set_clk_wifibb_40x1_en(off),
            Gate::Wifibb80x1 => w.set_clk_wifibb_80x1_en(off),
            Gate::Wifibb160x1 => w.set_clk_wifibb_160x1_en(off),
            Gate::WifiApb => w.set_clk_wifi_apb_en(off),
        };
    });
}

/// The baseband as one case leaves it: every gate opened through the HAL's
/// own operations, then the gates `closed` closed one field each, and its
/// reset.
#[derive(Clone, Copy, Debug)]
struct Baseband {
    closed: &'static [Gate],
    reset: Reset,
}

const OPEN: Baseband = Baseband {
    closed: &[],
    reset: Reset::Released,
};

/// What `observe_baseband` answers over a journal whose memory holds what
/// was written, the modem register bus open and the baseband as `baseband`
/// says, with the AGC's word read only behind its proof; and the journal's
/// accesses to `WIFI_BB` and its writes from the observation on.
fn observed(baseband: Baseband) -> (Result<(), BasebandClosed>, usize, usize) {
    use oer_portable_machine_mmio::Block;
    use oer_soc_espressif_esp32s31_ip_modem_syscon_block::Gates;
    use oer_soc_espressif_esp32s31_pac::modem_syscon::{ModemSysconClocks, ModemSysconResets};
    let log = JournalLog::new(FromFacts);
    log.begins_at_the_reset();
    let (answer, first) = with_hardware(&log, |hardware| {
        let registers = &mut *hardware.registers;
        let parts = &mut registers.peripherals;
        parts.modem_clocks.open_register_bus();
        // The modem's APB clock, which the chip's reset leaves on and no operation writes.
        oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::HpSysClkrstRadio::new(Block::hooked_at(
            &log,
            instances::HpSysClkrst,
        ))
        .modify_modem_conf(|w| {
            w.set_modem_apb_clk_en();
        });
        parts
            .modem_syscon_clocks
            .open_wifi_baseband(&mut parts.modem_syscon_resets);
        for gates in [
            Gates::WifiBaseband44m,
            Gates::WifiBaseband80x1,
            Gates::WifiApb,
        ] {
            parts.modem_syscon_clocks.set(gates, ClockGate::Enabled);
        }
        // What no operation makes: one gate closed alone, and the reset held.
        let mut clocks = ModemSysconClocks::new(Block::hooked_at(&log, instances::ModemSyscon));
        for &gate in baseband.closed {
            close(&mut clocks, gate);
        }
        let mut resets = ModemSysconResets::new(Block::hooked_at(&log, instances::ModemSyscon));
        resets.modify_modem_rst_conf(|w| {
            w.set_rst_wifibb(baseband.reset);
        });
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
    });
    let after = &log.accesses()[first..];
    let wifi_bb = after
        .iter()
        .filter(|access| {
            access.region == oer_soc_espressif_esp32s31_testing_models::regions::wifi_bb::REGION
        })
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
    // Each of the ten gates closed alone: the baseband is gated, no
    // `WIFI_BB` word is touched and nothing is written.
    for closed in GATES.chunks(1) {
        let (answer, wifi_bb, writes) = observed(Baseband { closed, ..OPEN });
        assert!(
            matches!(answer, Err(BasebandClosed::Gated { .. })),
            "{closed:?}: {answer:?}"
        );
        assert_eq!((wifi_bb, writes), (0, 0), "{closed:?}");
    }
    // The reset alone: in reset.
    assert_eq!(
        observed(Baseband {
            reset: Reset::Asserted,
            ..OPEN
        }),
        (Err(BasebandClosed::InReset), 0, 0)
    );
    // Every gate closed and the reset asserted: both.
    let (answer, wifi_bb, writes) = observed(Baseband {
        closed: &GATES,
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
        closed: &[Gate::WifiApb],
        ..OPEN
    });
    let (one_off, all_off) = {
        let Err(BasebandClosed::Gated { clk_conf1 }) = answer else {
            panic!("{answer:?}");
        };
        let (every_gate_off, _, _) = observed(Baseband {
            closed: &GATES,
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
