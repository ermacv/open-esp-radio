use super::*;
use crate::radio::{clocks::RadioClocks, over_journal::clocks};
use oer_portable_machine_model::JournalPlaces;
use oer_portable_machine_model::{Direction, JournalLog, Unmarked};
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
            &mut RadioClocks<JournalPlaces<'l, FromFacts, Unmarked>>,
        ) -> T,
    ) -> T {
        let log = JournalLog::new(FromFacts);
        log.fill(self.fill());
        let mut radio = clocks(&log);
        let bus = &mut radio.parts.modem_clocks;
        match self.clock {
            RegModemClkEn::Enabled => bus.open_register_bus(),
            RegModemClkEn::Disabled => bus.close_register_bus(),
        }
        run(&log, &mut radio)
    }
}

#[test]
fn the_modem_s_gates_are_read_only_behind_an_open_register_bus() {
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
        let words = bus.over(|_, radio| radio.parts.observe());
        // Its fields kept: the gates are the memory's.
        assert_eq!(words.modem_gates, open.then_some(bus.fill()), "{bus:?}");
        // The tree's word answers whatever the gate.
        assert_eq!(words.modem_conf, bus.fill());
    }
}

#[test]
fn a_snapshot_writes_nothing() {
    let made = Bus::OPEN.over(|log, radio| {
        let begins = log.accesses().len();
        let _ = radio.parts.observe();
        log.accesses().split_off(begins)
    });
    assert!(!made.is_empty(), "the snapshot reads");
    assert!(
        made.iter()
            .all(|access| access.direction == Direction::Read),
        "{made:?}"
    );
}
