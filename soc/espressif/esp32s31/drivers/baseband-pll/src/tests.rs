//! The PLL's three operations over a journal of register accesses: their writes, in order, beside
//! the vendor's by the PAC's names, and what a calibration without an end leaves.

use std::vec::Vec;

use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{
    Access, Answers, BlockFacts, BlockWords, Direction, JournalLog, Read, Region, Write,
    host_idle::HostIdle,
};
use oer_portable_time_contracts_clock::Clock as _;
use oer_portable_time_values::{DomainInstant, Duration};
use oer_soc_espressif_esp32s31_ip_hp_alive_sys_block::PllGates;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{BootClocks, Trunk};
use oer_soc_espressif_esp32s31_ip_pmu_block::{ActivePower, BootPower};
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::ClockGate,
    hp_alive_sys::HpAliveSysPllClock,
    hp_sys_clkrst::HpSysClkrstBootClock,
    instances,
    pmu::{PmuActiveCkPower, PmuBootClock},
};
use oer_soc_espressif_esp32s31_testing_models::{
    facts,
    pll::{Pll, PllCalibration},
};
use oer_soc_espressif_family_boot::wait::{Boot, BootBudget, BootDeadline, WaitFailure};

use super::{Devices, Tries, bring_back, bring_up, take_down};

/// The blocks with the PLL's calibration behind them.
struct Tree(PllCalibration);

impl Answers for Tree {
    fn facts(&self, region: Region) -> Option<&'static BlockFacts> {
        facts::of(region)
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        self.0.read(block, read);
    }

    fn written(&self, _: &mut BlockWords<'_>, write: &Write) {
        if self.0.lets_run(write) {
            self.0.begins(write.now);
        }
    }
}

type Log = JournalLog<Tree>;
type At<'l, I> = Hooked<'l, Log, I>;

fn log(calibration: HostIdle) -> Log {
    let log = JournalLog::new(Tree(PllCalibration::new(Pll::Baseband, calibration)));
    log.begins_at_the_reset();
    log
}

/// A calibration of some length: none was measured.
const ENDS: HostIdle = HostIdle::AfterEachCommand(Duration::from_micros(12));

/// The four devices over `log`, lent to `operate`.
fn over<'l, T>(
    log: &'l Log,
    operate: impl FnOnce(
        Devices<
            '_,
            At<'l, instances::HpSysClkrst>,
            At<'l, instances::HpAliveSys>,
            At<'l, instances::Pmu>,
            At<'l, instances::Pmu>,
        >,
    ) -> T,
) -> T {
    operate(Devices {
        clocks: &mut BootClocks::new(HpSysClkrstBootClock::new(Block::hooked_at(
            log,
            instances::HpSysClkrst,
        ))),
        gates: &mut PllGates::new(HpAliveSysPllClock::new(Block::hooked_at(
            log,
            instances::HpAliveSys,
        ))),
        power: &mut BootPower::new(PmuBootClock::new(Block::hooked_at(log, instances::Pmu))),
        active: &mut ActivePower::new(PmuActiveCkPower::new(Block::hooked_at(log, instances::Pmu))),
    })
}

/// The bring-up under a boot's budget: whether it ended.
fn up(log: &Log) -> Result<(), WaitFailure> {
    let ticking = log.read_time();
    let budget = BootBudget::below(Duration::from_millis(10), Duration::from_secs(9))
        .expect("below the watchdog");
    let deadline = BootDeadline::<_, Boot>::start(&ticking, budget);
    over(log, |devices| bring_up(devices, &deadline)).map(|_open| ())
}

fn writes(log: &Log) -> Vec<Access> {
    log.accesses()
        .into_iter()
        .filter(|access| access.direction == Direction::Write)
        .collect()
}

/// The vendor's steps by the PAC's names, each a store of its own.
struct Vendor<'l>(&'l Log);

impl Vendor<'_> {
    fn ties(&self) -> PmuBootClock<At<'_, instances::Pmu>> {
        PmuBootClock::new(Block::hooked_at(self.0, instances::Pmu))
    }

    fn clocks(&self) -> HpSysClkrstBootClock<At<'_, instances::HpSysClkrst>> {
        HpSysClkrstBootClock::new(Block::hooked_at(self.0, instances::HpSysClkrst))
    }

    /// `clk_ll_bbpll_enable`, the ties one by one.
    fn enable(&self) {
        let mut ties = self.ties();
        ties.trigger_imm_hp_ck_power_1_tie_high_xpd_bbpll();
        ties.trigger_imm_hp_ck_power_1_tie_high_xpd_bbpll_i2c();
        ties.trigger_imm_hp_ck_power_1_tie_high_global_bbpll_icg();
        HpAliveSysPllClock::new(Block::hooked_at(self.0, instances::HpAliveSys))
            .modify_hp_clk_ctrl(|w| {
                w.set_hp_spll_480m_clk_en(ClockGate::Enabled);
            });
        PmuActiveCkPower::new(Block::hooked_at(self.0, instances::Pmu))
            .modify_hp_active_hp_ck_power(|w| {
                w.set_hp_active_xpd_bbpll().set_hp_active_xpd_bbpll_i2c();
            });
    }

    /// `clk_ll_bbpll_disable`, the ties one by one.
    fn disable(&self) {
        let mut ties = self.ties();
        ties.trigger_imm_hp_ck_power_1_tie_low_global_bbpll_icg();
        ties.trigger_imm_hp_ck_power_1_tie_low_xpd_bbpll();
        ties.trigger_imm_hp_ck_power_1_tie_low_xpd_bbpll_i2c();
        HpAliveSysPllClock::new(Block::hooked_at(self.0, instances::HpAliveSys))
            .modify_hp_clk_ctrl(|w| {
                w.set_hp_spll_480m_clk_en(ClockGate::Disabled);
            });
        PmuActiveCkPower::new(Block::hooked_at(self.0, instances::Pmu))
            .modify_hp_active_hp_ck_power(|w| {
                w.clear_hp_active_xpd_bbpll()
                    .clear_hp_active_xpd_bbpll_i2c();
            });
    }

    /// The calibration let run, waited for and stopped.
    fn calibrate(&self) {
        self.clocks().modify_ana_pll_ctrl0(|w| {
            w.clear_reg_bbpll_cal_stop();
        });
        let ticking = self.0.read_time();
        let ends = |_| {
            let _later: DomainInstant<Boot> = ticking.now();
            self.clocks().read_ana_pll_ctrl0().reg_bbpll_cal_end()
        };
        assert!((0..1_000).any(ends), "the calibration ends");
        self.clocks().modify_ana_pll_ctrl0(|w| {
            w.set_reg_bbpll_cal_stop();
        });
    }

    fn reference(&self, gate: ClockGate) {
        self.clocks().modify_ref_160m_ctrl0(|w| {
            w.set_reg_ref_160m_clk_en(gate);
        });
    }
}

/// What a start finds makes no difference to what it writes: the PLL as the reset leaves it, and one whose
/// calibration a program held stopped. The reference opens last, so who runs from it starts behind the PLL.
#[test]
fn a_start_brings_it_on_by_the_same_steps_whatever_it_finds() {
    for stopped in [false, true] {
        let of = |operate: &dyn Fn(&Log)| {
            let log = log(ENDS);
            if stopped {
                HpSysClkrstBootClock::new(Block::hooked_at(&log, instances::HpSysClkrst))
                    .modify_ana_pll_ctrl0(|w| {
                        w.set_reg_bbpll_cal_stop();
                    });
            }
            let found = writes(&log).len();
            operate(&log);
            writes(&log).split_off(found)
        };
        let ours = of(&|log| assert_eq!(up(log), Ok(())));
        let vendor = of(&|log| {
            Vendor(log).enable();
            Vendor(log).calibrate();
            Vendor(log).reference(ClockGate::Enabled);
        });
        assert_eq!(ours, vendor, "{stopped}");
    }
}

/// The reference is shut as the last share comes back, before the PLL loses anything. The way back
/// calibrates, and opens the reference last; the second turn is as the first.
#[test]
fn it_goes_off_behind_its_reference_and_comes_back_calibrated() {
    let ours = log(ENDS);
    let vendor = log(ENDS);
    for _ in 0..2 {
        let words = HpSysClkrstBootClock::new(Block::hooked_at(&ours, instances::HpSysClkrst));
        let (trunk, shares) = Trunk::handed_over(words);
        let _clocks = trunk.rejoin(shares);
        over(&ours, take_down);
        assert_eq!(up(&ours), Ok(()));

        Vendor(&vendor).reference(ClockGate::Disabled);
        Vendor(&vendor).disable();
        Vendor(&vendor).enable();
        Vendor(&vendor).calibrate();
        Vendor(&vendor).reference(ClockGate::Enabled);
    }
    assert_eq!(writes(&ours), writes(&vendor));
}

/// Nobody has a share of a PLL that did not calibrate: its reference stays shut.
#[test]
fn a_calibration_that_never_ends_leaves_the_reference_shut() {
    let ours = log(HostIdle::NeverAfterCommand);
    let words = || HpSysClkrstBootClock::new(Block::hooked_at(&ours, instances::HpSysClkrst));
    let (trunk, shares) = Trunk::handed_over(words());
    let _clocks = trunk.rejoin(shares);
    over(&ours, take_down);
    assert_eq!(up(&ours), Err(WaitFailure::TimedOut("bbpll-calibration")));
    assert_eq!(
        words().read_ref_160m_ctrl0().reg_ref_160m_clk_en(),
        ClockGate::Disabled
    );
    assert!(!words().read_ana_pll_ctrl0().reg_bbpll_cal_stop());
}

/// A PLL whose first calibration is lost is back at the second try; one that never calibrates is told after the last, and
/// has no reference.
#[test]
fn a_pll_comes_back_at_a_later_try_or_is_told() {
    const TRIES: Tries = Tries {
        times: core::num::NonZeroU8::MIN.saturating_add(2),
        each: match BootBudget::below(Duration::from_millis(50), Duration::from_secs(1)) {
            Some(budget) => budget,
            None => panic!("below its watchdog"),
        },
    };
    for (lost, comes) in [(1, true), (2, true), (3, false)] {
        let log = log(ENDS);
        over(&log, take_down);
        log.answers().0.loses(lost);
        let ticking = log.read_time();
        let back = over(&log, |devices| bring_back(devices, TRIES, &ticking)).map(|_open| ());
        let expected = if comes {
            Ok(())
        } else {
            Err(WaitFailure::TimedOut("bbpll-calibration"))
        };
        assert_eq!(back, expected, "{lost} lost");
    }
}
