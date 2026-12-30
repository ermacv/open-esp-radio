//! The CPU clock's four blocks as device models for the journal of
//! register accesses. The models put their handshakes into the words, and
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

use oer_portable_machine_model::{Answers, BlockWords, Read, Region, RunInstant, Write};
use oer_portable_time_values::Duration;
use oer_portable_values_address_space::Offset;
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

pub const HP_SYS_CLKRST: Region = Region::of::<instances::HpSysClkrst>();
pub const LP_AON_CLKRST: Region = Region::of::<instances::LpAonClkrst>();
pub const HP_ALIVE_SYS: Region = Region::of::<instances::HpAliveSys>();
pub const PMU: Region = Region::of::<instances::Pmu>();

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
    /// The CPU PLL's 300-MHz gate written open, which a reset leaves open too.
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
    seen: RefCell<Vec<Seen>>,
}

impl ClockTree {
    /// The blocks with no handshake under way but the earlier stage's update.
    pub fn new(update: Update, calibration: Calibration, selector: Selector) -> Self {
        Self {
            update,
            calibration,
            selector,
            running: Cell::new(match update {
                Update::RunsFor(reads) => reads,
                Update::Completes | Update::NeverEnds => 0,
            }),
            ended_at: Cell::new(None),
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

    /// The root and the dividers in the `words` of `HP_SYS_CLKRST`.
    fn staged(mut words: Vec<u32>) -> (CpuRoot, BusDividers) {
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

    /// The pair in the `words` of `LP_AON_CLKRST`.
    fn pair(mut words: Vec<u32>) -> CpllDividers {
        CpllDivider::new(LpAonClkrstCpll::host(&mut words).expect("the copy holds the block"))
            .dividers()
    }

    /// Whether the gate is open in the `words` of `HP_ALIVE_SYS`.
    fn cpll_gate(mut words: Vec<u32>) -> bool {
        HpAliveSysPllClock::host(&mut words)
            .expect("the copy holds the block")
            .read_hp_clk_ctrl()
            .hp_cpll_300m_clk_en()
    }

    /// Whether the PLL is powered in the `words` of `PMU`.
    fn cpll_active(mut words: Vec<u32>) -> bool {
        let word = PmuActiveCkPower::host(&mut words)
            .expect("the copy holds the block")
            .read_hp_active_hp_ck_power();
        word.hp_active_xpd_cpll() && word.hp_active_xpd_cpll_i2c()
    }

    fn calibration_stopped(word: u32) -> bool {
        let mut words = vec![0; HP_SYS_CLKRST.words().count()];
        words[ANA_PLL_CTRL0.get() as usize / 4] = word;
        HpSysClkrstBootClock::host(&mut words)
            .expect("the copy holds the block")
            .read_ana_pll_ctrl0()
            .reg_cpu_pll_cal_stop()
    }

    fn told(&self, block: &BlockWords<'_>, write: &Write) {
        // Whether the write is what makes `holds` true of the block's words.
        let rises = |holds: fn(Vec<u32>) -> bool| {
            let mut before = block.image();
            before[write.offset.get() as usize / 4] = write.before;
            holds(block.image()) && !holds(before)
        };
        if write.region == HP_SYS_CLKRST && write.offset == ROOT_CLK_CTRL0 {
            if update_bit(write.value) {
                let (root, dividers) = Self::staged(block.image());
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
                self.note(Seen::CalibrationStarted(Self::staged(block.image()).0));
            }
        } else if write.region == LP_AON_CLKRST {
            self.note(Seen::Pair(Self::pair(block.image())));
        } else if write.region == HP_ALIVE_SYS && Self::cpll_gate(block.image()) {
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
        } else if write.region == PMU && rises(Self::cpll_active) {
            self.note(Seen::CpllActive);
        } else {
            // Every other write changes nothing the tests look at.
        }
    }

    fn update_word(&self, read: &Read) -> u32 {
        let running = self.running.get();
        if running > 0 {
            self.running.set(running - 1);
            return with_update(read.word);
        }
        match self.update {
            Update::RunsFor(_) => without_update(read.word),
            Update::Completes | Update::NeverEnds => read.word,
        }
    }

    fn calibration_word(&self, read: &Read) -> u32 {
        let word = without_calibration_end(read.word);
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
    fn facts(
        &self,
        region: oer_portable_machine_model::Region,
    ) -> Option<&'static oer_portable_machine_model::BlockFacts> {
        oer_soc_espressif_esp32s31_testing_models::facts::of(region)
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        if read.region != HP_SYS_CLKRST {
            return;
        }
        let word = match read.offset {
            offset if offset == ROOT_CLK_CTRL0 => self.update_word(read),
            offset if offset == ANA_PLL_CTRL0 => self.calibration_word(read),
            offset if offset == SOC_CLK_SEL && self.selector == Selector::StuckAtCrystal => {
                U32::<{ soc_clk_sel::REG_SOC_CLK_SEL_WIDTH }>::ZERO
                    .place::<{ soc_clk_sel::REG_SOC_CLK_SEL_START }>(read.word)
            }
            _ => return,
        };
        block.set(read.offset, word);
    }

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        if write.region == HP_SYS_CLKRST
            && write.offset == ROOT_CLK_CTRL0
            && self.update != Update::NeverEnds
        {
            block.set(write.offset, without_update(write.word));
        }
        self.told(block, write);
    }
}
