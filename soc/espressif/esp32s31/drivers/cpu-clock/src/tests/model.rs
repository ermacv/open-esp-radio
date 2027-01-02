//! The CPU clock's four blocks as device models for the journal of
//! register accesses. The models put their handshakes into the words, and
//! note what the hardware saw, in order: each update started with the root
//! and the dividers staged at its start, the CPU PLL's pair, its ties, its
//! gate, its active-state power, and its calibration's start and stop.
//!
//! It asks nothing of the code under test: it reads the blocks' words by the PAC's names, and says itself
//! what a field makes of the clock ([`Staged`]), so that a driver that reads and writes a field alike and
//! wrong is seen.
//!
//! The handshakes, each with the lever a test turns:
//!
//! - `ROOT_CLK_CTRL0.REG_SOC_CLK_UPDATE` reads set while an update runs. No update was seen running on
//!   the board: a border of its length is known, not the length;
//! - `ANA_PLL_CTRL0.REG_CPU_PLL_CAL_END` reads set once the calibration has ended
//!   ([`PllCalibration`]), which its stop bit's clearing began.
//!
//! Every other word reads as written.

use core::cell::{Cell, RefCell};
use std::vec::Vec;

use oer_portable_machine_model::{
    Answers, BlockWords, Read, Region, RunInstant, Write, host_idle::HostIdle, offset,
};
use oer_portable_time_values::Duration;
use oer_portable_values_address_space::Offset;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::{
    hp_alive_sys::HpAliveSysPllClock,
    hp_sys_clkrst::soc_clk_sel::RegSocClkSel,
    hp_sys_clkrst::{HpSysClkrstBootClock, ana_pll_ctrl0, root_clk_ctrl0, soc_clk_sel},
    instances,
    lp_aonclkrst::LpAonClkrstCpll,
    pmu::{PmuActiveCkPower, imm_hp_ck_power_1},
};
use oer_soc_espressif_esp32s31_testing_models::pll::{Pll, PllCalibration};

pub const HP_SYS_CLKRST: Region = Region::of::<instances::HpSysClkrst>();
pub const LP_AON_CLKRST: Region = Region::of::<instances::LpAonClkrst>();
pub const HP_ALIVE_SYS: Region = Region::of::<instances::HpAliveSys>();
pub const PMU: Region = Region::of::<instances::Pmu>();

const ROOT_CLK_CTRL0: Offset = offset!(root_clk_ctrl0::OFFSET);
const ANA_PLL_CTRL0: Offset = offset!(ana_pll_ctrl0::OFFSET);
const SOC_CLK_SEL: Offset = offset!(soc_clk_sel::OFFSET);
const IMM_HP_CK_POWER_1: Offset = offset!(imm_hp_ck_power_1::OFFSET);

/// The clock that the words stage, as the hardware makes it: the root's code, and by how much each branch
/// divides what feeds it. The CPU's divides the root, the memory's and the system's the CPU's, the APB's the
/// system's; a divider's code is the divisor less one, the memory's one bit of it.
///
/// SOURCE: ESP-IDF 4d80c1b2 `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:613-632` (the root's
/// codes) and `:664-762` (the dividers).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Staged {
    pub root: RegSocClkSel,
    pub cpu: u32,
    pub mem: u32,
    pub sys: u32,
    pub apb: u32,
}

/// The CPU PLL's pair, its feedback over its reference.
///
/// SOURCE: ESP-IDF 4d80c1b2 `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:422-440`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Pair {
    pub feedback: u8,
    pub reference: u8,
}

/// How the root selector behaves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Selector {
    /// It reads as written.
    Follows,
    /// It reads the crystal whatever is written: the update never takes
    /// another root.
    StuckAtCrystal,
    /// It reads the CPU PLL whatever is written.
    StuckAtPll,
}

/// A PLL power tie of `IMM_HP_CK_POWER_1`.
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
    Update(Staged),
    /// A write of the CPU PLL's pair, with the pair it leaves.
    Pair(Pair),
    /// One of the CPU PLL's ties raised.
    CpuTie(Tie),
    /// One of the CPU PLL's ties lowered, with the root of the last update then.
    CpuUntied(Tie, Option<RegSocClkSel>),
    /// One of another PLL's ties raised or lowered.
    OtherTie,
    /// The CPU PLL's 300-MHz gate written open, which a reset leaves open too.
    CpllGate,
    /// The same gate written shut.
    CpllGateShut,
    /// The CPU PLL powered in the active state.
    CpllActive,
    /// The CPU PLL no longer powered in it.
    CpllReleased,
    /// The calibration was let run (a write that leaves its stop bit
    /// clear), with the CPU on this root then.
    CalibrationStarted(RegSocClkSel),
    /// The calibration was stopped this long after its end was first read.
    CalibrationStopped(Duration),
}

/// The four blocks.
pub struct ClockTree {
    /// How an update that the code under test started ends.
    update: HostIdle,
    /// How the one that an earlier stage started does, by the run's time.
    earlier: HostIdle,
    pub calibration: PllCalibration,
    selector: Selector,
    /// When the last update started; none before the first.
    updated: Cell<Option<RunInstant>>,
    /// The root that the last update staged; none before the first.
    root: Cell<Option<RegSocClkSel>>,
    /// When the calibration's end was first read.
    ended_at: Cell<Option<RunInstant>>,
    seen: RefCell<Vec<Seen>>,
}

impl ClockTree {
    /// The blocks with no handshake under way, an update and a calibration ending as said of a command.
    pub fn new(update: HostIdle, calibration: HostIdle, selector: Selector) -> Self {
        Self {
            update,
            earlier: HostIdle::AtFirstRead,
            calibration: PllCalibration::new(Pll::Cpu, calibration),
            selector,
            updated: Cell::new(None),
            root: Cell::new(None),
            ended_at: Cell::new(None),
            seen: RefCell::new(Vec::new()),
        }
    }

    /// The same as an earlier stage's update runs, which ends as `earlier` says by the run's time.
    pub fn under_an_update(self, earlier: HostIdle) -> Self {
        Self { earlier, ..self }
    }

    /// What the hardware saw so far.
    pub fn seen(&self) -> Vec<Seen> {
        self.seen.borrow().clone()
    }

    fn note(&self, seen: Seen) {
        self.seen.borrow_mut().push(seen);
    }

    /// The clock that the `words` of `HP_SYS_CLKRST` stage.
    fn staged(mut words: Vec<u32>) -> Staged {
        let clocks = HpSysClkrstBootClock::host(&mut words).expect("the copy holds the block");
        let (cpu, sys, apb) = (
            clocks.read_cpu_freq_ctrl0(),
            clocks.read_sys_freq_ctrl0(),
            clocks.read_apb_freq_ctrl0(),
        );
        assert_eq!(
            (
                cpu.reg_cpu_clk_div_numerator().get(),
                sys.reg_sys_clk_div_numerator().get(),
                apb.reg_apb_clk_div_numerator().get(),
            ),
            (0, 0, 0),
            "a stage leaves no fractional part"
        );
        Staged {
            root: clocks.read_soc_clk_sel().reg_soc_clk_sel(),
            cpu: u32::from(cpu.reg_cpu_clk_div_num()) + 1,
            mem: u32::from(clocks.read_mem_freq_ctrl0().reg_mem_clk_div_num()) + 1,
            sys: u32::from(sys.reg_sys_clk_div_num()) + 1,
            apb: u32::from(apb.reg_apb_clk_div_num()) + 1,
        }
    }

    /// The pair in the `words` of `LP_AON_CLKRST`.
    fn pair(mut words: Vec<u32>) -> Pair {
        let word = LpAonClkrstCpll::host(&mut words)
            .expect("the copy holds the block")
            .read_cpll_div();
        Pair {
            feedback: word.cpll_fb_div(),
            reference: word.cpll_ref_div().to_u8(),
        }
    }

    /// Whether the gate is open in the `words` of `HP_ALIVE_SYS`.
    fn cpll_gate(mut words: Vec<u32>) -> bool {
        HpAliveSysPllClock::host(&mut words)
            .expect("the copy holds the block")
            .read_hp_clk_ctrl()
            .hp_cpll_300m_clk_en()
            == oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate::Enabled
    }

    /// Whether the PLL is powered in the `words` of `PMU`.
    fn cpll_active(mut words: Vec<u32>) -> bool {
        let word = PmuActiveCkPower::host(&mut words)
            .expect("the copy holds the block")
            .read_hp_active_hp_ck_power();
        word.hp_active_xpd_cpll() && word.hp_active_xpd_cpll_i2c()
    }

    fn told(&self, block: &BlockWords<'_>, write: &Write) {
        // What `holds` was of the block's words before the write, and is behind it.
        let turns = |holds: fn(Vec<u32>) -> bool| {
            let mut before = block.image();
            before[write.offset.get() as usize / 4] = write.before;
            (holds(before), holds(block.image()))
        };
        let rises = |holds| turns(holds) == (false, true);
        let falls = |holds| turns(holds) == (true, false);
        if write.region == HP_SYS_CLKRST && write.offset == ROOT_CLK_CTRL0 {
            if update_bit(write.value) {
                self.updated.set(Some(write.now));
                let staged = Self::staged(block.image());
                self.root.set(Some(staged.root));
                self.note(Seen::Update(staged));
            }
        } else if write.region == HP_SYS_CLKRST && write.offset == ANA_PLL_CTRL0 {
            if self.calibration.lets_run(write) {
                self.calibration.begins(write.now);
                self.note(Seen::CalibrationStarted(Self::staged(block.image()).root));
            } else {
                let settled = self
                    .ended_at
                    .get()
                    .and_then(|end| write.now.checked_duration_since(end))
                    .map_or(Duration::ZERO, |settled| {
                        Duration::from_micros(settled.as_micros())
                    });
                self.note(Seen::CalibrationStopped(settled));
            }
        } else if write.region == LP_AON_CLKRST {
            self.note(Seen::Pair(Self::pair(block.image())));
        } else if write.region == HP_ALIVE_SYS {
            self.note(if Self::cpll_gate(block.image()) {
                Seen::CpllGate
            } else {
                Seen::CpllGateShut
            });
        } else if write.region == PMU && write.offset == IMM_HP_CK_POWER_1 {
            use imm_hp_ck_power_1::{
                TIE_HIGH_GLOBAL_APLL_ICG_MASK, TIE_HIGH_GLOBAL_BBPLL_ICG_MASK,
                TIE_HIGH_GLOBAL_CPLL_ICG_MASK, TIE_HIGH_GLOBAL_MPLL_ICG_MASK,
                TIE_HIGH_XPD_APLL_I2C_MASK, TIE_HIGH_XPD_APLL_MASK, TIE_HIGH_XPD_BBPLL_I2C_MASK,
                TIE_HIGH_XPD_BBPLL_MASK, TIE_HIGH_XPD_CPLL_I2C_MASK, TIE_HIGH_XPD_CPLL_MASK,
                TIE_HIGH_XPD_MPLL_I2C_MASK, TIE_HIGH_XPD_MPLL_MASK, TIE_LOW_GLOBAL_APLL_ICG_MASK,
                TIE_LOW_GLOBAL_BBPLL_ICG_MASK, TIE_LOW_GLOBAL_CPLL_ICG_MASK,
                TIE_LOW_GLOBAL_MPLL_ICG_MASK, TIE_LOW_XPD_APLL_I2C_MASK, TIE_LOW_XPD_APLL_MASK,
                TIE_LOW_XPD_BBPLL_I2C_MASK, TIE_LOW_XPD_BBPLL_MASK, TIE_LOW_XPD_CPLL_I2C_MASK,
                TIE_LOW_XPD_CPLL_MASK, TIE_LOW_XPD_MPLL_I2C_MASK, TIE_LOW_XPD_MPLL_MASK,
            };
            const OTHERS: u32 = TIE_HIGH_XPD_BBPLL_MASK
                | TIE_HIGH_XPD_APLL_MASK
                | TIE_HIGH_XPD_MPLL_MASK
                | TIE_HIGH_XPD_BBPLL_I2C_MASK
                | TIE_HIGH_XPD_APLL_I2C_MASK
                | TIE_HIGH_XPD_MPLL_I2C_MASK
                | TIE_HIGH_GLOBAL_BBPLL_ICG_MASK
                | TIE_HIGH_GLOBAL_APLL_ICG_MASK
                | TIE_HIGH_GLOBAL_MPLL_ICG_MASK
                | TIE_LOW_XPD_BBPLL_MASK
                | TIE_LOW_XPD_APLL_MASK
                | TIE_LOW_XPD_MPLL_MASK
                | TIE_LOW_XPD_BBPLL_I2C_MASK
                | TIE_LOW_XPD_APLL_I2C_MASK
                | TIE_LOW_XPD_MPLL_I2C_MASK
                | TIE_LOW_GLOBAL_BBPLL_ICG_MASK
                | TIE_LOW_GLOBAL_APLL_ICG_MASK
                | TIE_LOW_GLOBAL_MPLL_ICG_MASK;
            for (high, low, tie) in [
                (TIE_HIGH_XPD_CPLL_MASK, TIE_LOW_XPD_CPLL_MASK, Tie::Power),
                (
                    TIE_HIGH_XPD_CPLL_I2C_MASK,
                    TIE_LOW_XPD_CPLL_I2C_MASK,
                    Tie::AnalogI2c,
                ),
                (
                    TIE_HIGH_GLOBAL_CPLL_ICG_MASK,
                    TIE_LOW_GLOBAL_CPLL_ICG_MASK,
                    Tie::ClockGate,
                ),
            ] {
                if write.value & high != 0 {
                    self.note(Seen::CpuTie(tie));
                }
                if write.value & low != 0 {
                    self.note(Seen::CpuUntied(tie, self.root.get()));
                }
            }
            if write.value & OTHERS != 0 {
                self.note(Seen::OtherTie);
            }
        } else if write.region == PMU && rises(Self::cpll_active) {
            self.note(Seen::CpllActive);
        } else if write.region == PMU && falls(Self::cpll_active) {
            self.note(Seen::CpllReleased);
        } else {
            // Every other write changes nothing the tests look at.
        }
    }

    fn update_word(&self, read: &Read) -> u32 {
        let ended =
            self.earlier.idle(read.now, None) && self.update.idle(read.now, self.updated.get());
        if ended {
            without_update(read.word)
        } else {
            with_update(read.word)
        }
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
            offset if offset == ANA_PLL_CTRL0 => {
                if self.calibration.is_ended(read.now) && self.ended_at.get().is_none() {
                    self.ended_at.set(Some(read.now));
                }
                return self.calibration.read(block, read);
            }
            offset if offset == SOC_CLK_SEL => {
                let root = match self.selector {
                    Selector::Follows => return,
                    Selector::StuckAtCrystal => RegSocClkSel::Xtal,
                    Selector::StuckAtPll => RegSocClkSel::Cpll,
                };
                root.bits()
                    .place::<{ soc_clk_sel::REG_SOC_CLK_SEL_START }>(read.word)
            }
            _ => return,
        };
        block.set(read.offset, word);
    }

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        self.told(block, write);
    }
}
