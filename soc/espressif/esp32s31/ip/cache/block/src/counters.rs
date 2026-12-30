//! The L1 cache's access counters. No product owner uses them; a HIL load image reads
//! them at its measuring windows' ends.
//!
//! **A field is named by what it counts.** The cache's register header calls the words
//! otherwise (`L1_DBUSn_ACS_*_CNT`, ESP_IDF_4D59230D_SOC_ESP32S31_REGISTER_SOC_CACHE_REG_H).
//! SOURCE: HW_S31_L1_CACHE_COUNTERS_20261226 and HW_S31_DATA_BUS_WAIT_20261230,
//! windows of a known number of accesses to PSRAM on data bus 0:
//!
//! | The header's word | Counts | Here |
//! |---|---|---|
//! | *hit* | every access, one that missed too | [`DataBus::accesses`] |
//! | *miss* | the cycles waited, 112 to 129 a line loaded | [`DataBus::waited`] |
//! | *conflict* | nothing: 0 beside 4 096 lines filled | none |
//! | *next-level read* | the lines filled, so the misses | [`DataBus::lines_filled`] |
//! | *next-level write* | the lines written back | [`DataBus::lines_written_back`] |
//!
//! An instruction bus's count the same (SOURCE: HW_S31_CODE_CACHE_LINE_WAIT_20261227,
//! instruction bus 0 with its code in PSRAM): its *next-level read* the
//! lines filled, its *miss* the cycles waited, some 132 a line, and its
//! *conflict* read 0. What its *hit* counts no run has asked.
//!
//! Bus 1 of either kind is read as bus 0 is: no run has asked it.
//!
//! Each count is 32 bits wide. Overflow of any count of a bus sets that
//! bus's raw overflow bit (`L1_CACHE_ACS_CNT_INT_RAW`); whether a count
//! wraps or stops there is not stated. The overflow interrupt is not
//! enabled: only its raw bit is read.
//!
//! Which hart a bus serves: core 0 fetches through instruction bus 0 and
//! core 1 through instruction bus 1, and the manual draws a data bus for each
//! hart (TRM, figure 5.3-3); ESP-IDF opens data bus 0 for either core
//! and never data bus 1 (SOURCE: ESP_IDF_FFF9895C_S31_CACHE_LL_BUSES). Hart 0's
//! accesses count on data bus 0 and none on 1; hart 1's no run has asked. Only accesses that reach the L1
//! cache count.
//!
//! The counters count only while the L1 cache's trace is on
//! (`TRACE_ENA.L1_CACHE_TRACE_ENA`, "L1-Cache trace for the performance
//! counter and fail tracer"; reset 0). Adopting the owner writes nothing;
//! [`CacheCounters::start`] turns the trace on, clears the selected buses'
//! counters and then enables them.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::Set;
use oer_portable_values_counter::Ticks;
use oer_soc_espressif_esp32s31_pac::cache::CacheAccessCounters;

use crate::Placed;

#[cfg(test)]
mod tests;

oer_portable_values_bounded::members! {
    /// A bus the L1 cache counts.
    #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]    pub enum Bus {
        /// Instruction bus 0: core 0's fetches through L1-ICache0.
        Ibus0,
        /// Instruction bus 1: core 1's fetches through L1-ICache1.
        Ibus1,
        /// Data bus 0 of L1-DCache, the one ESP-IDF opens for either core.
        Dbus0,
        /// Data bus 1 of L1-DCache.
        Dbus1,
    }
}

/// The buses whose counters [`CacheCounters::start`] runs.
pub type Buses = Set<Bus>;

/// The clock whose cycles a bus's wait is counted in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CacheCycles {}

/// An instruction bus's counts since its [`CacheCounters::start`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InstructionBus {
    /// The hits, by the header's word alone: the module's page.
    pub hits: u32,
    /// The cycles its fetches waited.
    pub waited: Ticks<CacheCycles>,
    /// The lines filled for its fetches: its misses.
    pub lines_filled: u32,
    /// A count of the bus overflowed: the counts are not exact.
    pub overflowed: bool,
}

/// A data bus's counts since its [`CacheCounters::start`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DataBus {
    /// Every access, one that missed too.
    pub accesses: u32,
    /// The cycles its accesses waited.
    pub waited: Ticks<CacheCycles>,
    /// The lines filled for its accesses: its misses.
    pub lines_filled: u32,
    /// The lines written back for its accesses.
    pub lines_written_back: u32,
    /// A count of the bus overflowed: the counts are not exact.
    pub overflowed: bool,
}

impl DataBus {
    /// The accesses that the cache answered by itself: those that filled no line. None where a
    /// count that overflowed has more lines than accesses.
    pub const fn hits(&self) -> Option<u32> {
        self.accesses.checked_sub(self.lines_filled)
    }
}

/// Every bus's counts, read one word after another.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Snapshot {
    pub ibus0: InstructionBus,
    pub ibus1: InstructionBus,
    pub dbus0: DataBus,
    pub dbus1: DataBus,
}

/// The access counters of instruction buses 0 and 1 and data buses 0 and
/// 1 with their enable, clear and overflow words and the trace enable.
#[must_use = "dropping the counters permanently loses their register authority"]
pub struct CacheCounters<P: Placement = Placed> {
    words: CacheAccessCounters<P>,
}

impl<P: Placement> CacheCounters<P> {
    /// The device over its part, untouched.
    pub const fn new(words: CacheAccessCounters<P>) -> Self {
        Self { words }
    }

    /// Count from zero on the buses `buses` selects and on no other. Five
    /// steps, in this order, each one typed write:
    ///
    /// 1. set `TRACE_ENA.L1_CACHE_TRACE_ENA`, which the header names the
    ///    L1 cache's trace "for the performance counter and fail tracer"
    ///    (the other lane as read);
    /// 2. stop every bus's counter: every `L1_*_CNT_ENA` zero, no clear;
    /// 3. clear each selected bus's counts (`L1_*_CNT_CLR`), each strobe
    ///    in a write of its own with every enable still zero;
    /// 4. clear the selected buses' overflow bits (`L1_*_OVF_INT_CLR`,
    ///    which the header says also clears the counts);
    /// 5. enable the selected buses in one write that sets no clear lane.
    ///
    /// Every selected bus thus starts counting at the same write, and no
    /// clear lane is set in the word the counters then run under: `CNT_CLR`
    /// is `WT`, and the PAC writes a trigger lane only in its own strobe.
    ///
    /// SOURCE: ESP_IDF_4D59230D_SOC_ESP32S31_REGISTER_SOC_CACHE_REG_H
    /// (`TRACE_ENA`, `L1_CACHE_ACS_CNT_CTRL`, `L1_CACHE_ACS_CNT_INT_CLR`).
    /// The earlier open-esp-radio-rs implementation
    /// (`crates/adapters/esp-hal/esp32s31/soc/src/cache/performance.rs`,
    /// da26f64c3, `enable`) took the same order: trace, clear, then enable.
    pub fn start(&mut self, buses: Buses) {
        self.words.modify_trace_ena(|w| {
            w.set_l1_cache_trace_ena();
        });
        self.words.modify_l1_cache_acs_cnt_ctrl(|w| {
            w.clear_l1_ibus0_cnt_ena()
                .clear_l1_ibus1_cnt_ena()
                .clear_l1_dbus0_cnt_ena()
                .clear_l1_dbus1_cnt_ena();
        });
        if buses.contains(Bus::Ibus0) {
            self.words.trigger_l1_cache_acs_cnt_ctrl_l1_ibus0_cnt_clr();
        }
        if buses.contains(Bus::Ibus1) {
            self.words.trigger_l1_cache_acs_cnt_ctrl_l1_ibus1_cnt_clr();
        }
        if buses.contains(Bus::Dbus0) {
            self.words.trigger_l1_cache_acs_cnt_ctrl_l1_dbus0_cnt_clr();
        }
        if buses.contains(Bus::Dbus1) {
            self.words.trigger_l1_cache_acs_cnt_ctrl_l1_dbus1_cnt_clr();
        }
        self.words.trigger_l1_cache_acs_cnt_int_clr(|t| {
            if buses.contains(Bus::Ibus0) {
                t.l1_ibus0_ovf_int_clr();
            }
            if buses.contains(Bus::Ibus1) {
                t.l1_ibus1_ovf_int_clr();
            }
            if buses.contains(Bus::Dbus0) {
                t.l1_dbus0_ovf_int_clr();
            }
            if buses.contains(Bus::Dbus1) {
                t.l1_dbus1_ovf_int_clr();
            }
        });
        self.words.modify_l1_cache_acs_cnt_ctrl(|w| {
            w.assign_l1_ibus0_cnt_ena(buses.contains(Bus::Ibus0))
                .assign_l1_ibus1_cnt_ena(buses.contains(Bus::Ibus1))
                .assign_l1_dbus0_cnt_ena(buses.contains(Bus::Dbus0))
                .assign_l1_dbus1_cnt_ena(buses.contains(Bus::Dbus1));
        });
    }

    /// Whether the L1 cache's trace for its performance counters is on
    /// (`TRACE_ENA.L1_CACHE_TRACE_ENA`).
    pub fn tracing(&self) -> bool {
        self.words.read_trace_ena().l1_cache_trace_ena()
    }

    /// Whose counters run: each bus's enable bit.
    pub fn enabled(&self) -> Buses {
        let control = self.words.read_l1_cache_acs_cnt_ctrl();
        Set::of_present([
            (control.l1_ibus0_cnt_ena(), Bus::Ibus0),
            (control.l1_ibus1_cnt_ena(), Bus::Ibus1),
            (control.l1_dbus0_cnt_ena(), Bus::Dbus0),
            (control.l1_dbus1_cnt_ena(), Bus::Dbus1),
        ])
    }

    /// MEASURE: the words that no field has: data bus 0's miss word, data bus 1's, both of instruction bus 0's conflict.
    pub fn others(&self) -> [u32; 4] {
        let c = &self.words;
        [
            c.read_l1_dbus0_acs_miss_cnt().l1_dbus0_miss_cnt(),
            c.read_l1_dbus1_acs_miss_cnt().l1_dbus1_miss_cnt(),
            c.read_l1_dbus1_acs_conflict_cnt().l1_dbus1_conflict_cnt(),
            c.read_l1_ibus0_acs_conflict_cnt().l1_ibus0_conflict_cnt(),
        ]
    }

    /// Every bus's counts, then the overflow bits: an overflow while the
    /// counts are read marks its bus.
    pub fn snapshot(&self) -> Snapshot {
        let c = &self.words;
        let ibus0 = [
            c.read_l1_ibus0_acs_hit_cnt().l1_ibus0_hit_cnt(),
            c.read_l1_ibus0_acs_miss_cnt().l1_ibus0_miss_cnt(),
            c.read_l1_ibus0_acs_nxtlvl_rd_cnt().l1_ibus0_nxtlvl_rd_cnt(),
        ];
        let ibus1 = [
            c.read_l1_ibus1_acs_hit_cnt().l1_ibus1_hit_cnt(),
            c.read_l1_ibus1_acs_miss_cnt().l1_ibus1_miss_cnt(),
            c.read_l1_ibus1_acs_nxtlvl_rd_cnt().l1_ibus1_nxtlvl_rd_cnt(),
        ];
        let dbus0 = [
            c.read_l1_dbus0_acs_hit_cnt().l1_dbus0_hit_cnt(),
            c.read_l1_dbus0_acs_miss_cnt().l1_dbus0_miss_cnt(),
            c.read_l1_dbus0_acs_nxtlvl_rd_cnt().l1_dbus0_nxtlvl_rd_cnt(),
            c.read_l1_dbus0_acs_nxtlvl_wr_cnt().l1_dbus0_nxtlvl_wr_cnt(),
        ];
        let dbus1 = [
            c.read_l1_dbus1_acs_hit_cnt().l1_dbus1_hit_cnt(),
            c.read_l1_dbus1_acs_miss_cnt().l1_dbus1_miss_cnt(),
            c.read_l1_dbus1_acs_nxtlvl_rd_cnt().l1_dbus1_nxtlvl_rd_cnt(),
            c.read_l1_dbus1_acs_nxtlvl_wr_cnt().l1_dbus1_nxtlvl_wr_cnt(),
        ];
        let overflow = c.read_l1_cache_acs_cnt_int_raw();
        let fetches = |[hits, waited, lines_filled]: [u32; 3], overflowed| InstructionBus {
            hits,
            waited: Ticks::new(waited),
            lines_filled,
            overflowed,
        };
        let data =
            |[accesses, waited, lines_filled, lines_written_back]: [u32; 4], overflowed| DataBus {
                accesses,
                waited: Ticks::new(waited),
                lines_filled,
                lines_written_back,
                overflowed,
            };
        Snapshot {
            ibus0: fetches(ibus0, overflow.l1_ibus0_ovf_int_raw()),
            ibus1: fetches(ibus1, overflow.l1_ibus1_ovf_int_raw()),
            dbus0: data(dbus0, overflow.l1_dbus0_ovf_int_raw()),
            dbus1: data(dbus1, overflow.l1_dbus1_ovf_int_raw()),
        }
    }
}
