//! The CPU clock's four blocks as device models for the journal of
//! register accesses. The models keep a copy of each block's words as the
//! writes leave them, answer the reads of the words with a handshake, and
//! note what the hardware saw, in order: each update started with the root
//! and the dividers staged at its start, the CPU PLL's pair, its ties, its
//! gate, its active-state power, and its calibration's start and stop.
//!
//! The handshakes are made up for the tests, each with the lever a test
//! turns ([`Update`], [`Calibration`], [`Selector`]); they do not come from
//! a run:
//!
//! - `ROOT_CLK_CTRL0.REG_SOC_CLK_UPDATE` clears once its update is done;
//! - `ANA_PLL_CTRL0.REG_CPU_PLL_CAL_END` reads set while the calibration
//!   runs (`REG_CPU_PLL_CAL_STOP` clear) and has ended.
//!
//! Every other word reads as written.

use core::cell::{Cell, RefCell};
use std::{vec, vec::Vec};

use oer_portable_machine_model::{Answers, Read, Region, RunInstant, Write};
use oer_portable_time_values::Duration;
use oer_portable_values_address_space::{Address, Offset};
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{BootClocks, BusDividers, CpuRoot};
use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::{CpllDivider, CpllDividers};
use oer_soc_espressif_esp32s31_pac::{
    hp_alive_sys::HpAliveSysPllClock,
    hp_sys_clkrst::{HpSysClkrstBootClock, ana_pll_ctrl0, root_clk_ctrl0, soc_clk_sel},
    instances,
    lp_aonclkrst::LpAonClkrstCpll,
    pmu::{PmuActiveCkPower, imm_hp_ck_power_1},
};

/// A region of the image's address space: an instance's base and bytes.
const fn region(name: &'static str, base: usize, bytes: usize) -> Region {
    match Address::of_usize(base) {
        Some(base) => match Region::new(name, base, bytes) {
            Some(region) => region,
            None => panic!("an instance ends inside the 32-bit space"),
        },
        None => panic!("an instance's base fits 32 bits"),
    }
}

pub const HP_SYS_CLKRST: Region = region(
    "hp_sys_clkrst",
    instances::hp_sys_clkrst::BASE,
    instances::hp_sys_clkrst::SIZE,
);
pub const LP_AON_CLKRST: Region = region(
    "lp_aon_clkrst",
    instances::lp_aon_clkrst::BASE,
    instances::lp_aon_clkrst::SIZE,
);
pub const HP_ALIVE_SYS: Region = region(
    "hp_alive_sys",
    instances::hp_alive_sys::BASE,
    instances::hp_alive_sys::SIZE,
);
pub const PMU: Region = region("pmu", instances::pmu::BASE, instances::pmu::SIZE);

const fn offset(bytes: usize) -> Offset {
    match Offset::of_usize(bytes) {
        Some(offset) => offset,
        None => panic!("a block's offset fits 32 bits"),
    }
}

const ROOT_CLK_CTRL0: Offset = offset(root_clk_ctrl0::OFFSET);
const ANA_PLL_CTRL0: Offset = offset(ana_pll_ctrl0::OFFSET);
const SOC_CLK_SEL: Offset = offset(soc_clk_sel::OFFSET);
const IMM_HP_CK_POWER_1: Offset = offset(imm_hp_ck_power_1::OFFSET);

/// How the SOC clock update behaves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Update {
    /// A started update is done at once: its bit reads clear.
    Completes,
    /// A started update never ends: its bit reads set from its start on.
    NeverEnds,
    /// An update the earlier stage started runs for this many reads of the
    /// word, then ends; one started after it is done at once.
    RunsFor(u32),
}

/// How the CPU PLL's calibration behaves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Calibration {
    /// It ends as soon as it runs.
    Ends,
    /// It never ends.
    NeverEnds,
}

/// How the root selector behaves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Selector {
    /// It reads as written.
    Follows,
    /// It reads the crystal whatever is written: the update never takes
    /// another root.
    StuckAtCrystal,
}

/// A PLL power tie of `IMM_HP_CK_POWER_1`, tied high.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tie {
    Power,
    AnalogI2c,
    ClockGate,
}

/// What the hardware saw, in order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Seen {
    /// An update started, with the root and the dividers staged then.
    Update(CpuRoot, BusDividers),
    /// A write of the CPU PLL's pair, with the pair it leaves.
    Pair(CpllDividers),
    /// One of the CPU PLL's ties raised.
    CpuTie(Tie),
    /// One of another PLL's ties raised.
    OtherTie,
    /// The CPU PLL's 300-MHz gate opened.
    CpllGate,
    /// The CPU PLL powered in the active state.
    CpllActive,
    /// The calibration was let run (a write that leaves its stop bit
    /// clear), with the CPU on this root then.
    CalibrationStarted(CpuRoot),
    /// The calibration was stopped this long after its end was first read.
    CalibrationStopped(Duration),
}

/// The four blocks.
pub struct ClockTree {
    update: Update,
    calibration: Calibration,
    selector: Selector,
    /// Reads left of the update the earlier stage started.
    running: Cell<u32>,
    /// When the calibration's end was first read.
    ended_at: Cell<Option<RunInstant>>,
    hp: RefCell<Vec<u32>>,
    aon: RefCell<Vec<u32>>,
    alive: RefCell<Vec<u32>>,
    pmu: RefCell<Vec<u32>>,
    seen: RefCell<Vec<Seen>>,
}

impl ClockTree {
    /// The blocks with every word `fill`.
    pub fn new(fill: u32, update: Update, calibration: Calibration, selector: Selector) -> Self {
        let words = |region: Region| vec![fill; region.bytes() / 4];
        Self {
            update,
            calibration,
            selector,
            running: Cell::new(match update {
                Update::RunsFor(reads) => reads,
                Update::Completes | Update::NeverEnds => 0,
            }),
            ended_at: Cell::new(None),
            hp: RefCell::new(words(HP_SYS_CLKRST)),
            aon: RefCell::new(words(LP_AON_CLKRST)),
            alive: RefCell::new(words(HP_ALIVE_SYS)),
            pmu: RefCell::new(words(PMU)),
            seen: RefCell::new(Vec::new()),
        }
    }

    /// What the hardware saw so far.
    pub fn seen(&self) -> Vec<Seen> {
        self.seen.borrow().clone()
    }

    fn note(&self, seen: Seen) {
        self.seen.borrow_mut().push(seen);
    }

    fn staged(&self) -> (CpuRoot, BusDividers) {
        let mut words = self.hp.borrow().clone();
        let clocks = BootClocks::new(
            HpSysClkrstBootClock::host(&mut words).expect("the copy holds the block"),
        );
        (
            clocks.root(),
            clocks
                .dividers()
                .expect("a stage leaves no fractional part"),
        )
    }

    fn pair(&self) -> CpllDividers {
        let mut words = self.aon.borrow().clone();
        CpllDivider::new(LpAonClkrstCpll::host(&mut words).expect("the copy holds the block"))
            .dividers()
    }

    fn cpll_gate(&self) -> bool {
        let mut words = self.alive.borrow().clone();
        HpAliveSysPllClock::host(&mut words)
            .expect("the copy holds the block")
            .read_hp_clk_ctrl()
            .hp_cpll_300m_clk_en()
    }

    fn cpll_active(&self) -> bool {
        let mut words = self.pmu.borrow().clone();
        let word = PmuActiveCkPower::host(&mut words)
            .expect("the copy holds the block")
            .read_hp_active_hp_ck_power();
        word.hp_active_xpd_cpll() && word.hp_active_xpd_cpll_i2c()
    }

    fn calibration_stopped(word: u32) -> bool {
        let mut words = vec![0; HP_SYS_CLKRST.bytes() / 4];
        words[ANA_PLL_CTRL0.get() as usize / 4] = word;
        HpSysClkrstBootClock::host(&mut words)
            .expect("the copy holds the block")
            .read_ana_pll_ctrl0()
            .reg_cpu_pll_cal_stop()
    }

    fn told(&self, write: &Write) {
        let index = write.offset.get() as usize / 4;
        let copy = match write.region {
            region if region == HP_SYS_CLKRST => &self.hp,
            region if region == LP_AON_CLKRST => &self.aon,
            region if region == HP_ALIVE_SYS => &self.alive,
            region if region == PMU => &self.pmu,
            _ => return,
        };
        let before = (self.cpll_gate(), self.cpll_active());
        copy.borrow_mut()[index] = self.kept(write);
        if write.region == HP_SYS_CLKRST && write.offset == ROOT_CLK_CTRL0 {
            if update_bit(write.value) {
                let (root, dividers) = self.staged();
                self.note(Seen::Update(root, dividers));
            }
        } else if write.region == HP_SYS_CLKRST && write.offset == ANA_PLL_CTRL0 {
            if Self::calibration_stopped(write.word) {
                let settled = self
                    .ended_at
                    .get()
                    .and_then(|end| write.now.checked_duration_since(end))
                    .map_or(Duration::ZERO, |settled| {
                        Duration::from_micros(settled.as_micros())
                    });
                self.note(Seen::CalibrationStopped(settled));
            } else {
                self.note(Seen::CalibrationStarted(self.staged().0));
            }
        } else if write.region == LP_AON_CLKRST {
            self.note(Seen::Pair(self.pair()));
        } else if write.region == HP_ALIVE_SYS && self.cpll_gate() && !before.0 {
            self.note(Seen::CpllGate);
        } else if write.region == PMU && write.offset == IMM_HP_CK_POWER_1 {
            use imm_hp_ck_power_1::{
                TIE_HIGH_GLOBAL_PLL_ICG_START, TIE_HIGH_GLOBAL_PLL_ICG_WIDTH,
                TIE_HIGH_XPD_PLL_I2C_START, TIE_HIGH_XPD_PLL_I2C_WIDTH, TIE_HIGH_XPD_PLL_START,
                TIE_HIGH_XPD_PLL_WIDTH,
            };
            for (lanes, tie) in [
                (
                    U32::<TIE_HIGH_XPD_PLL_WIDTH>::field::<TIE_HIGH_XPD_PLL_START>(write.value),
                    Tie::Power,
                ),
                (
                    U32::<TIE_HIGH_XPD_PLL_I2C_WIDTH>::field::<TIE_HIGH_XPD_PLL_I2C_START>(
                        write.value,
                    ),
                    Tie::AnalogI2c,
                ),
                (
                    U32::<TIE_HIGH_GLOBAL_PLL_ICG_WIDTH>::field::<TIE_HIGH_GLOBAL_PLL_ICG_START>(
                        write.value,
                    ),
                    Tie::ClockGate,
                ),
            ] {
                // Lane zero is the CPU's; a lane above it another's.
                if U32::<1>::field::<0>(lanes.get()).get() != 0 {
                    self.note(Seen::CpuTie(tie));
                }
                if lanes.get() > 1 {
                    self.note(Seen::OtherTie);
                }
            }
        } else if write.region == PMU && self.cpll_active() && !before.1 {
            self.note(Seen::CpllActive);
        } else {
            // Every other write changes nothing the tests look at.
        }
    }

    fn update_word(&self, read: &Read) -> u32 {
        let running = self.running.get();
        if running > 0 {
            self.running.set(running - 1);
            return with_update(read.written());
        }
        read.written()
    }

    fn calibration_word(&self, read: &Read) -> u32 {
        let word = without_calibration_end(read.written());
        if self.calibration == Calibration::Ends && !Self::calibration_stopped(word) {
            if self.ended_at.get().is_none() {
                self.ended_at.set(Some(read.now));
            }
            return with_calibration_end(word);
        }
        word
    }
}

/// Whether `word` holds the root's update bit.
const fn update_bit(word: u32) -> bool {
    use root_clk_ctrl0::{REG_SOC_CLK_UPDATE_START, REG_SOC_CLK_UPDATE_WIDTH};
    U32::<REG_SOC_CLK_UPDATE_WIDTH>::field::<REG_SOC_CLK_UPDATE_START>(word).get() != 0
}

/// `word` with the root's update bit set.
const fn with_update(word: u32) -> u32 {
    use root_clk_ctrl0::{REG_SOC_CLK_UPDATE_START, REG_SOC_CLK_UPDATE_WIDTH};
    U32::<REG_SOC_CLK_UPDATE_WIDTH>::ONES.place::<REG_SOC_CLK_UPDATE_START>(word)
}

/// `word` with the root's update bit cleared.
const fn without_update(word: u32) -> u32 {
    use root_clk_ctrl0::{REG_SOC_CLK_UPDATE_START, REG_SOC_CLK_UPDATE_WIDTH};
    U32::<REG_SOC_CLK_UPDATE_WIDTH>::ZERO.place::<REG_SOC_CLK_UPDATE_START>(word)
}

/// `word` with the PLL calibration's end bit set: a read-only bit, which
/// the PAC gives no setter.
const fn with_calibration_end(word: u32) -> u32 {
    use ana_pll_ctrl0::{REG_CPU_PLL_CAL_END_START, REG_CPU_PLL_CAL_END_WIDTH};
    U32::<REG_CPU_PLL_CAL_END_WIDTH>::ONES.place::<REG_CPU_PLL_CAL_END_START>(word)
}

/// `word` with the PLL calibration's end bit cleared.
const fn without_calibration_end(word: u32) -> u32 {
    use ana_pll_ctrl0::{REG_CPU_PLL_CAL_END_START, REG_CPU_PLL_CAL_END_WIDTH};
    U32::<REG_CPU_PLL_CAL_END_WIDTH>::ZERO.place::<REG_CPU_PLL_CAL_END_START>(word)
}

impl Answers for ClockTree {
    fn kept(&self, write: &Write) -> u32 {
        if write.region == HP_SYS_CLKRST
            && write.offset == ROOT_CLK_CTRL0
            && self.update != Update::NeverEnds
        {
            return without_update(write.word);
        }
        write.word
    }

    fn written(&self, write: &Write) {
        self.told(write);
    }

    fn answer(&self, read: &Read) -> u32 {
        if read.region != HP_SYS_CLKRST {
            return read.written();
        }
        match read.offset {
            offset if offset == ROOT_CLK_CTRL0 => self.update_word(read),
            offset if offset == ANA_PLL_CTRL0 => self.calibration_word(read),
            offset if offset == SOC_CLK_SEL && self.selector == Selector::StuckAtCrystal => {
                U32::<{ soc_clk_sel::REG_SOC_CLK_SEL_WIDTH }>::ZERO
                    .place::<{ soc_clk_sel::REG_SOC_CLK_SEL_START }>(read.written())
            }
            _ => read.written(),
        }
    }
}
