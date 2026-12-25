//! What the probe reads of the words that the comparators share: their enables, which the
//! timer's start writes once. The comparators themselves the program is given.

use oer_soc_espressif_esp32s31_pac::systimer::{
    SystimerGroup, SystimerGroupClaim, conf,
    dictionaries::{ComparatorInterrupt, ComparatorWork},
};

/// The shared words, read alone.
pub(crate) struct Shared(SystimerGroup);

impl Shared {
    pub(crate) fn claim() -> Self {
        #[expect(
            unsafe_code,
            clippy::disallowed_methods,
            reason = "the probe's second claim of the comparators' shared words, which it reads alone"
        )]
        // SAFETY: the words are the root's, which the timer's start takes, writes once and
        // lets go; the letter of `assume_owned`'s contract is not kept. This claim stores
        // nothing: its methods read. The block is volatile accesses at fixed addresses with
        // no reference to memory.
        let words = unsafe { oer_portable_machine_mmio::assume_owned::<SystimerGroupClaim>() };
        Self(SystimerGroup::new(words))
    }

    /// `CONF`, but for the bits that the manual names no field of.
    pub(crate) fn conf(&self) -> u32 {
        let word = self.0.read_conf();
        let works = |value| matches!(value, ComparatorWork::Enabled);
        [
            (word.etm_en(), conf::ETM_EN_MASK),
            (works(word.target2_work_en()), conf::TARGET2_WORK_EN_MASK),
            (works(word.target1_work_en()), conf::TARGET1_WORK_EN_MASK),
            (works(word.target0_work_en()), conf::TARGET0_WORK_EN_MASK),
            (
                word.timer_unit1_core1_stall_en(),
                conf::TIMER_UNIT1_CORE1_STALL_EN_MASK,
            ),
            (
                word.timer_unit1_core0_stall_en(),
                conf::TIMER_UNIT1_CORE0_STALL_EN_MASK,
            ),
            (
                word.timer_unit0_core1_stall_en(),
                conf::TIMER_UNIT0_CORE1_STALL_EN_MASK,
            ),
            (
                word.timer_unit0_core0_stall_en(),
                conf::TIMER_UNIT0_CORE0_STALL_EN_MASK,
            ),
            (word.timer_unit1_work_en(), conf::TIMER_UNIT1_WORK_EN_MASK),
            (word.timer_unit0_work_en(), conf::TIMER_UNIT0_WORK_EN_MASK),
            (word.clk_en(), conf::CLK_EN_MASK),
        ]
        .into_iter()
        .filter(|(set, _)| *set)
        .fold(0, |all, (_, mask)| all | mask)
    }

    /// Every comparator's enable and interrupt enable.
    pub(crate) fn enables(&self) -> ([bool; 3], [bool; 3]) {
        let conf = self.0.read_conf();
        let enable = self.0.read_int_ena();
        let work = |value| matches!(value, ComparatorWork::Enabled);
        let interrupt = |value| matches!(value, ComparatorInterrupt::Enabled);
        (
            [
                work(conf.target0_work_en()),
                work(conf.target1_work_en()),
                work(conf.target2_work_en()),
            ],
            [
                interrupt(enable.target0_int_ena()),
                interrupt(enable.target1_int_ena()),
                interrupt(enable.target2_int_ena()),
            ],
        )
    }
}
