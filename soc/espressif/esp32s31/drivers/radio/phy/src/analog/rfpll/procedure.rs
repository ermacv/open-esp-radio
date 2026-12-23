//! The RFPLL's two frequency procedures, whole: the direct form with its
//! lock poll and capacitor search, and the table form with its ready poll.
//!
//! SOURCE: the pinned archive's `phy_set_rf_freq_offset_new` (the direct
//! form: `phy_set_rfpll_freq_new` over rev0 ROM `phy_rfpll_set_freq`,
//! `phy_write_rfpll_sdm`, `phy_restart_cal`, `phy_wait_rfpll_cal_end`,
//! `phy_read_pll_cap`, then `phy_rfpll_cap_init_cal_new`) and
//! `phy_set_channel_rfpll_freq_new` (the table form: rev0 ROM
//! `phy_set_chan_freq_sw_start`, `phy_wait_freq_set_busy`, `phy_nrx_freq_set`).

use oer_portable_time_contracts_settle::{SettleCounter, SettleLimit};
#[cfg(test)]
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess;

use super::{
    CAP_SEARCH_BOUNDARIES, CAP_SEARCH_SAMPLES_PER_DIRECTION, CAP_STATUS_ACCEPTED,
    CAP_STATUS_DECREASE, CAP_STATUS_INCREASE, LOCK_ATTEMPTS, RfpllCapacitorCode,
    RfpllFrequencyOutcome, RfpllFrequencyRequest, RfpllSdmImage, calculate_rfpll_sdm,
};
use crate::{
    analog::i2c::{
        Byte, FieldValue, RoutedField, analog_i2c, read_byte, read_field, write_byte, write_field,
    },
    fault::PhyFault,
    record::{PhyRecord, Transaction, WaitSite},
    wait::{
        Polled, SETTLE_ONE_MICRO,
        poll::{poll_ended, poll_started},
    },
};

/// A frequency of the built 2.4-GHz table, 2 400 to 2 484 MHz: the only
/// frequencies `phy_set_channel_rfpll_freq_new` selects. Built in const
/// items by [`TableFrequency::new`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TableFrequency {
    mhz: u16,
}

impl TableFrequency {
    /// The frequency `code` names, a channel number or MHz as rev0 ROM
    /// `phy_ieee2mhz` reads it; none outside the table.
    pub const fn new(code: u16) -> Option<Self> {
        let mhz = crate::channel::rom_code_mhz(code);
        if mhz >= 2_400 && mhz <= 2_484 {
            Some(Self { mhz })
        } else {
            None
        }
    }

    /// The table's frequency nearest `mhz`: `mhz` itself inside 2 400 to
    /// 2 484, the table's nearer end outside. For a caller whose own type
    /// holds only frequencies of the table, with a const check that it
    /// does; it cannot fail.
    pub const fn clamped(mhz: u16) -> Self {
        Self {
            mhz: if mhz < 2_400 {
                2_400
            } else if mhz > 2_484 {
                2_484
            } else {
                mhz
            },
        }
    }

    /// The frequency in MHz.
    pub const fn mhz(self) -> u16 {
        self.mhz
    }

    /// The table's index, the frequency control's channel index that
    /// selects this frequency's entry: MHz above 2 400, at most 84.
    ///
    /// rev0 ROM `phy_pll_cap_mem_update` restores the low byte of MHz less
    /// 0x60; 2 400 is 0x960, so on the table's frequencies that byte is
    /// this index.
    pub(crate) const fn index(self) -> oer_portable_values_bounded::Index<256> {
        oer_portable_values_bounded::Index::from_byte(
            oer_portable_values_bounded::bits::U8::<8>::field_u16::<0>(
                self.mhz.wrapping_sub(2_400),
            )
            .get(),
        )
    }
}

/// The table frequency `$code` names, built at compile time: a code outside
/// the table fails the build.
macro_rules! table_frequency {
    ($code:expr) => {
        const {
            match $crate::analog::rfpll::TableFrequency::new($code) {
                Some(frequency) => frequency,
                None => panic!("the code names a frequency of the table"),
            }
        }
    };
}
pub(crate) use table_frequency;

/// `phy_wait_rfpll_cal_end`'s delay before each lock read.
const LOCK_SETTLE_MICROS: u64 = 20;
const LOCK_SETTLE: SettleLimit =
    oer_portable_time_contracts_settle::SettleLimit::constant::<LOCK_SETTLE_MICROS>();
/// `phy_rfpll_cap_init_cal_new`'s delay after each capacitor write.
const CAP_SETTLE_MICROS: u64 = 5;
const CAP_SETTLE: SettleLimit =
    oer_portable_time_contracts_settle::SettleLimit::constant::<CAP_SETTLE_MICROS>();
/// `phy_set_chan_freq_sw_start`'s delay after the clear.
const SWITCH_SETTLE_MICROS: u64 = 10;
const SWITCH_SETTLE: SettleLimit =
    oer_portable_time_contracts_settle::SettleLimit::constant::<SWITCH_SETTLE_MICROS>();

/// The frequency-ready poll's samples: the sample comes first, and a
/// microsecond's settle follows each busy one but the last.
///
/// SOURCE: rev0 ROM `phy_wait_freq_set_busy` polls without a bound; the
/// count is ours, the count of the channel's own poll before the channel
/// called this procedure, and no stand record holds the edge yet.
pub(crate) const FREQUENCY_READY_SAMPLES: u32 = 10_000;

/// The bus's waits of a direct run at most, each an observation settle:
/// - field writes, four waits each: three initial, three of the SDM's,
///   four restart, the search's enable, and the code's bit 8 a sample in
///   both directions and once for the final code;
/// - byte writes, two waits each: three of the SDM's, and the code's low
///   byte a sample and once for the final code;
/// - reads, two waits each: every lock read, the two capacitor reads and a
///   status a sample.
#[cfg(test)]
const SET_FREQUENCY_WAITS: u64 = {
    let samples = 2 * CAP_SEARCH_SAMPLES_PER_DIRECTION as u64;
    (3 + 3 + 4 + 1 + samples + 1) * crate::analog::i2c::FIELD_WRITE_WAITS
        + ((3 + samples + 1) + (LOCK_ATTEMPTS as u64 + 2 + samples))
            * crate::analog::i2c::COMMAND_WAITS
};

/// The longest a direct run waits: every lock settle, a capacitor settle a
/// sample and one after the final code, and every wait of the bus.
#[cfg(test)]
pub(crate) const SET_FREQUENCY_BOUND: Duration = Duration::from_micros(
    LOCK_ATTEMPTS as u64 * LOCK_SETTLE_MICROS
        + (2 * CAP_SEARCH_SAMPLES_PER_DIRECTION as u64 + 1) * CAP_SETTLE_MICROS
        + SET_FREQUENCY_WAITS * crate::wait::poll::OBSERVATION_MICROS,
);

/// The bus's waits of the tracking's search at most, each an observation
/// settle: field writes, four waits each (the search's enable, the code's
/// bit 8 a sample in both directions and once for the final code); byte
/// writes, two waits each (the code's low byte a sample and once for the
/// final code); reads, two waits each (the two capacitor reads and a
/// status a sample).
#[cfg(test)]
const TRACK_CAP_WAITS: u64 = {
    let samples = 2 * CAP_SEARCH_SAMPLES_PER_DIRECTION as u64;
    (1 + samples + 1) * crate::analog::i2c::FIELD_WRITE_WAITS
        + ((samples + 1) + (2 + samples)) * crate::analog::i2c::COMMAND_WAITS
};

/// The longest the tracking's search waits: a capacitor settle a sample,
/// none after the final code, and every wait of the bus.
#[cfg(test)]
pub(crate) const TRACK_CAP_BOUND: Duration = Duration::from_micros(
    2 * CAP_SEARCH_SAMPLES_PER_DIRECTION as u64 * CAP_SETTLE_MICROS
        + TRACK_CAP_WAITS * crate::wait::poll::OBSERVATION_MICROS,
);

/// The longest a table run waits: the switch's two settles and a settle
/// between each two ready samples.
#[cfg(test)]
pub(crate) const SET_TABLE_FREQUENCY_BOUND: Duration =
    Duration::from_micros(1 + SWITCH_SETTLE_MICROS + (FREQUENCY_READY_SAMPLES as u64 - 1));

const INITIAL: [FieldValue; 3] = [
    routed!(
        analog_i2c::rfpll::capacitor_search_enable::CAPACITOR_SEARCH_ENABLE,
        0
    ),
    routed!(
        analog_i2c::rfpll::capacitor_high::INITIAL_CONFIGURATION_HIGH,
        1
    ),
    routed!(
        analog_i2c::rfpll::capacitor_high::INITIAL_CONFIGURATION_LOW,
        0x3f
    ),
];
const SDM_UPDATE_OFF: FieldValue = routed!(analog_i2c::sdm::update_enable::UPDATE_ENABLE, 0);
const SDM_UPDATE_ON: FieldValue = routed!(analog_i2c::sdm::update_enable::UPDATE_ENABLE, 1);
const SDM_MOST_SIGNIFICANT: Byte = routed_byte!(analog_i2c::sdm::most_significant_byte::ADDRESS);
const SDM_UPPER_MIDDLE: Byte = routed_byte!(analog_i2c::sdm::upper_middle_byte::ADDRESS);
const SDM_LOWER_MIDDLE: Byte = routed_byte!(analog_i2c::sdm::lower_middle_byte::ADDRESS);
const SDM_LOW: RoutedField = routed_field!(analog_i2c::sdm::low::LOW);
const RESTART: [FieldValue; 4] = [
    routed!(analog_i2c::rfpll::restart_high::RESTART_HIGH, 0),
    routed!(analog_i2c::rfpll::restart_high::RESTART_LOW, 0),
    routed!(analog_i2c::rfpll::restart_high::RESTART_LOW, 1),
    routed!(analog_i2c::rfpll::restart_high::RESTART_HIGH, 1),
];
const LOCK_STATUS: RoutedField = routed_field!(analog_i2c::rfpll::lock_status::LOCK_STATUS);
const CALIBRATED_LOW: Byte = routed_byte!(analog_i2c::rfpll::calibrated_capacitor_low::ADDRESS);
const CALIBRATED_HIGH: RoutedField =
    routed_field!(analog_i2c::rfpll::lock_status::CALIBRATED_CAPACITOR_HIGH);
const SEARCH_ENABLE: FieldValue = routed!(
    analog_i2c::rfpll::capacitor_search_enable::CAPACITOR_SEARCH_ENABLE,
    1
);
const CAP_LOW: Byte = routed_byte!(analog_i2c::rfpll::capacitor_low::ADDRESS);
const CAP_HIGH: [FieldValue; 2] = [
    routed!(analog_i2c::rfpll::capacitor_high::CAPACITOR_HIGH, 0),
    routed!(analog_i2c::rfpll::capacitor_high::CAPACITOR_HIGH, 1),
];
const SEARCH_STATUS: RoutedField =
    routed_field!(analog_i2c::rfpll::capacitor_search_status::CAPACITOR_SEARCH_STATUS);

/// The low three SDM bits as `SDM.LOW` holds them: the layout's `LOW` is
/// bits 2:0 of the code and the analog field bits 2:0 of its byte, so the
/// byte is the field's value in place (checked below).
const fn sdm_low(sdm: RfpllSdmImage) -> FieldValue {
    const {
        if analog_i2c::sdm::low::LOW.bit_range().1 != 0
            || analog_i2c::sdm::low::LOW.bit_range().0 as u32 + 1
                != oer_soc_espressif_esp32s31_hal::layouts::PhyRfpllSdmCode::LOW_WIDTH
        {
            panic!("the layout's low SDM bits are the analog field's lanes");
        }
    };
    let [low, _, _, _] = sdm.bytes();
    SDM_LOW.value_in(low)
}

/// One direction of the capacitor search.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Direction {
    Down,
    Up,
}

/// The search's sums over both directions: the accepted candidates' count
/// and their sixteen-bit sum, wrapped as the vendor's (`s4`, kept to its
/// low halfword).
#[derive(Clone, Copy, Debug, Default)]
struct Accepted {
    count: u8,
    sum: u16,
}

/// The analog bus and the settles a procedure is lent.
struct Bus<'a, K: ?Sized, R> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut PhyRecord,
    site: WaitSite,
}

impl<K: SettleCounter + crate::wait::WaitTally + ?Sized, R: SharedPhyAccess> Bus<'_, K, R> {
    fn write_field(&mut self, value: FieldValue) -> Result<(), PhyFault> {
        write_field(self.counter, self.registers, value, self.record, self.site)
    }

    fn write_byte(&mut self, byte: Byte, value: u8) -> Result<(), PhyFault> {
        write_byte(
            self.counter,
            self.registers,
            byte,
            value,
            self.record,
            self.site,
        )
    }

    fn read_byte(&mut self, byte: Byte) -> Result<u8, PhyFault> {
        read_byte(self.counter, self.registers, byte, self.record, self.site)
    }

    fn read_field(&mut self, field: RoutedField) -> Result<u8, PhyFault> {
        read_field(self.counter, self.registers, field, self.record, self.site)
    }

    /// `phy_write_pll_cap`: the code's low byte, then its bit 8.
    fn write_cap(&mut self, code: RfpllCapacitorCode) -> Result<(), PhyFault> {
        self.write_byte(CAP_LOW, code.low_byte())?;
        self.write_field(if code.high_bit() == 0 {
            CAP_HIGH[0]
        } else {
            CAP_HIGH[1]
        })
    }
}

/// `phy_set_rf_freq_offset_new`, whole: the initial writes, the SDM image,
/// the restart, the lock poll (100 × 20 µs, `phy_wait_rfpll_cal_end`), the
/// capacitor read and the search, down then up, ending with the average of
/// the accepted codes, or the initial code if none was.
///
/// A lock not seen goes on, as the vendor's does after its print: the
/// outcome says so, and the record keeps it at `site`.
///
/// # Errors
///
/// [`PhyFault`]: a wait of a bus call ran out; the record
/// keeps its byte and `site`.
pub(crate) fn set_frequency<K: SettleCounter + crate::wait::WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    request: RfpllFrequencyRequest,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<RfpllFrequencyOutcome, PhyFault> {
    let mut bus = Bus {
        counter,
        registers,
        record,
        site,
    };
    for value in INITIAL {
        bus.write_field(value)?;
    }
    let sdm = calculate_rfpll_sdm(request.frequency);
    let [_, lower_middle, upper_middle, most_significant] = sdm.bytes();
    bus.write_field(SDM_UPDATE_OFF)?;
    bus.write_byte(SDM_MOST_SIGNIFICANT, most_significant)?;
    bus.write_byte(SDM_UPPER_MIDDLE, upper_middle)?;
    bus.write_byte(SDM_LOWER_MIDDLE, lower_middle)?;
    bus.write_field(sdm_low(sdm))?;
    bus.write_field(SDM_UPDATE_ON)?;
    for value in RESTART {
        bus.write_field(value)?;
    }
    let mut lock = crate::wait::Seen::NotReady;
    let started = poll_started(bus.counter);
    let mut reads = 0_u32;
    for _ in 0..LOCK_ATTEMPTS {
        crate::wait::short_settle(bus.counter, LOCK_SETTLE);
        reads = reads.saturating_add(1);
        if bus.read_field(LOCK_STATUS)? != 0 {
            lock = crate::wait::Seen::Ready;
            break;
        }
    }
    poll_ended(bus.counter, Polled::RfpllLock, started, reads, lock);
    if lock == crate::wait::Seen::NotReady {
        bus.record.exhausted(site, Transaction::RfpllLock);
    }
    let searched = cap_search::<_, _>(&mut bus)?;
    crate::wait::short_settle(bus.counter, CAP_SETTLE);
    Ok(RfpllFrequencyOutcome {
        lock_observed: lock == crate::wait::Seen::Ready,
        initial_cap: searched.initial_cap,
        final_cap: searched.selected_cap,
        accepted_cap_samples: searched.accepted_samples,
    })
}

/// What a capacitor search found: the code it read first, the vendor's
/// selection (the sixteen-bit average of the accepted candidates, or the
/// first code if none was), whose programmed code it wrote last, and how
/// many it accepted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CapSearch {
    pub(crate) initial_cap: u16,
    pub(crate) selected_cap: u16,
    pub(crate) accepted_samples: u8,
}

impl CapSearch {
    /// The selected code's distance from the first, as the vendor's signed
    /// halfword.
    pub(crate) const fn delta(self) -> i16 {
        self.selected_cap
            .wrapping_sub(self.initial_cap)
            .cast_signed()
    }
}

/// The capacitor search both procedures run: the calibrated code read, the
/// search enabled, down then up, and the selected code written. The
/// registration's form settles after its last write; the tracking's does
/// not (`phy_rfpll_cap_init_cal_track` returns after it).
fn cap_search<K: SettleCounter + crate::wait::WaitTally + ?Sized, R: SharedPhyAccess>(
    bus: &mut Bus<'_, K, R>,
) -> Result<CapSearch, PhyFault> {
    let initial = calibrated_cap(bus)?;
    bus.write_field(SEARCH_ENABLE)?;
    let mut accepted = Accepted::default();
    for direction in [Direction::Down, Direction::Up] {
        search::<_, _>(bus, initial, direction, &mut accepted)?;
    }
    let selected = accepted
        .sum
        .checked_div(u16::from(accepted.count))
        .unwrap_or(initial);
    bus.write_cap(RfpllCapacitorCode::programmed(selected))?;
    Ok(CapSearch {
        initial_cap: initial,
        selected_cap: selected,
        accepted_samples: accepted.count,
    })
}

/// `phy_read_pll_cap`: the calibrated capacitor, its low byte and its
/// ninth bit, two bus reads.
fn calibrated_cap<K: SettleCounter + crate::wait::WaitTally + ?Sized, R: SharedPhyAccess>(
    bus: &mut Bus<'_, K, R>,
) -> Result<u16, PhyFault> {
    let low = bus.read_byte(CALIBRATED_LOW)?;
    let high = bus.read_field(CALIBRATED_HIGH)?;
    Ok(u16::from_le_bytes([low, high]))
}

/// `phy_read_pll_cap`, alone: the calibrated capacitor as the RFPLL holds
/// it now, two bus reads (two polls, 40 µs at most).
///
/// SOURCE: rev0 ROM `phy_read_pll_cap` (Blobray `function-records`, pin
/// `esp32s31/rom`): block `0x62` register 5, then register 7's bits 1:0
/// as the ninth and tenth bits.
///
/// # Errors
///
/// [`PhyFault`]: a read's wait ran out; the record keeps its
/// byte and `site`.
pub(crate) fn read_calibrated_cap<K: SettleCounter + crate::wait::WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<u16, PhyFault> {
    calibrated_cap(&mut Bus {
        counter,
        registers,
        record,
        site,
    })
}

/// `phy_rfpll_cap_init_cal_track`, whole: the capacitor search of the
/// tracking, its last write not followed by a settle.
///
/// SOURCE: libphy `phy_rfpll_cap_init_cal_track` (Blobray
/// `function-records`, pin `esp32s31/libphy`): `phy_read_pll_cap`, the
/// search's enable, each candidate's `phy_write_pll_cap` and its
/// `ets_delay_us(5)` and status read, then the selected code's
/// `phy_write_pll_cap` and the return.
///
/// # Errors
///
/// [`PhyFault`]: a wait of a bus call ran out; the record
/// keeps its byte and `site`.
pub(crate) fn track_cap<K: SettleCounter + crate::wait::WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<CapSearch, PhyFault> {
    cap_search::<_, _>(&mut Bus {
        counter,
        registers,
        record,
        site,
    })
}

/// One direction of `phy_rfpll_cap_init_cal_new`: each sixteen-bit
/// candidate written ([`RfpllCapacitorCode::programmed`]), its settle, its
/// status read, until 30 samples or two boundaries. An accepted candidate
/// enters the sum as the vendor's sixteen-bit request, wrapped.
fn search<K: SettleCounter + crate::wait::WaitTally + ?Sized, R: SharedPhyAccess>(
    bus: &mut Bus<'_, K, R>,
    initial: u16,
    direction: Direction,
    accepted: &mut Accepted,
) -> Result<(), PhyFault> {
    let mut boundaries = 0_u8;
    for attempt in 0..u16::from(CAP_SEARCH_SAMPLES_PER_DIRECTION) {
        let candidate = match direction {
            Direction::Down => initial.wrapping_sub(attempt),
            Direction::Up => initial.wrapping_add(1).wrapping_add(attempt),
        };
        let code = RfpllCapacitorCode::programmed(candidate);
        bus.write_cap(code)?;
        crate::wait::short_settle(bus.counter, CAP_SETTLE);
        let status = bus.read_field(SEARCH_STATUS)?;
        if status == CAP_STATUS_ACCEPTED {
            accepted.sum = accepted.sum.wrapping_add(candidate);
            accepted.count = accepted.count.wrapping_add(1);
        } else if matches!(
            (direction, status),
            (Direction::Down, CAP_STATUS_INCREASE) | (Direction::Up, CAP_STATUS_DECREASE)
        ) {
            boundaries = boundaries.saturating_add(1);
            if boundaries == CAP_SEARCH_BOUNDARIES {
                return Ok(());
            }
        } else {
            // Another status moves neither the sum nor the boundaries.
        }
    }
    Ok(())
}

/// `phy_set_channel_rfpll_freq_new` for a table frequency, whole: the
/// switch started, its one-microsecond settle, the clear, its ten, the
/// ready poll, then the NRX's frequency.
///
/// # Errors
///
/// [`PhyFault`]: the frequency was not ready within its
/// [`FREQUENCY_READY_SAMPLES`]; the record keeps `site`, and the NRX is not
/// set.
pub(crate) fn set_table_frequency<K: SettleCounter + crate::wait::WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    frequency: TableFrequency,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<(), PhyFault> {
    use oer_soc_espressif_esp32s31_hal::radio::phy::frequency;
    frequency::start_channel_switch(registers, frequency.index());
    crate::wait::short_settle(counter, SETTLE_ONE_MICRO);
    frequency::clear_channel_switch(registers);
    crate::wait::short_settle(counter, SWITCH_SETTLE);
    let mut ready = crate::wait::Seen::NotReady;
    let started = poll_started(counter);
    let mut reads = 0_u32;
    for sample in 0..FREQUENCY_READY_SAMPLES {
        if sample != 0 {
            crate::wait::short_settle(counter, SETTLE_ONE_MICRO);
        }
        reads = reads.saturating_add(1);
        if frequency::sample_frequency_ready(registers) {
            ready = crate::wait::Seen::Ready;
            break;
        }
    }
    poll_ended(counter, Polled::FrequencyReady, started, reads, ready);
    if ready == crate::wait::Seen::NotReady {
        record.exhausted(site, Transaction::FrequencyReady);
        return Err(PhyFault);
    }
    frequency::configure_nrx_frequency(registers, u32::from(frequency.mhz()));
    Ok(())
}

// A settle the procedures spin lies within the spun limit.
const _: () = if (crate::wait::SPUN_SETTLE_MICROS as u64) < LOCK_SETTLE_MICROS {
    panic!("the spun limit holds the lock poll's twenty-microsecond settle");
};

// A settle the procedures spin lies within the spun limit.
const _: () = if (crate::wait::SPUN_SETTLE_MICROS as u64) < SWITCH_SETTLE_MICROS {
    panic!("the spun limit holds the switch's ten-microsecond settle");
};
