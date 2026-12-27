//! TSF transactions serialized by the single Wi-Fi register owner.

use core::num::NonZeroU16;
use oer_ip_espressif_wifi_mac_block::Open;

use oer_portable_machine_mmio::{Fence, Placement};
use oer_portable_time_values::{DomainDuration, DomainInstant};
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::modem_pwr::{sta_tbtt_interval, sta_tsf_control::StaTsfMode};

use super::{MacPlacement, PowerWords, WifiRadioRegisters};

/// The MAC's three timers as their words' owner knows them: the station's TSF, its TBTT and the
/// access point's TSF.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Timers {
    /// None runs: the MAC's core is not open.
    Stopped,
    /// Each runs or not, as the open MAC's users started it.
    MayRun,
}

impl<P: Placement> PowerWords<P> {
    /// Its MAC's core opens: the timers may run from here.
    pub(crate) const fn open_timers(&mut self) {
        self.timers = Timers::MayRun;
    }

    /// Stop the three timers, whichever runs: the station's TBTT, its TSF, the access point's TSF.
    ///
    /// SOURCE: complete pinned `libpp.a[hal_tsf.o]`: `hal_disable_sta_tbtt`,
    /// `hal_disable_sta_tsf`, `hal_disable_softap_tsf`.
    pub(crate) fn stop_timers(&mut self) {
        self.stop_station_tbtt();
        self.stop_station_tsf();
        self.stop_softap_tsf();
        self.timers = Timers::Stopped;
    }

    /// Stop the station's TBTT: [`WifiRadioRegisters::stop_station_tbtt`].
    fn stop_station_tbtt(&mut self) {
        let control = &mut self.rtc_timer_update;
        control.modify_sta_tsf_control(|w| {
            w.set_sta_tbtt_enable(
                oer_soc_espressif_esp32s31_pac::modem_pwr::dictionaries::Run::Stopped,
            );
        });
        control.order(Fence::All);
    }

    /// Stop the station's TSF: [`WifiRadioRegisters::stop_station_tsf`].
    fn stop_station_tsf(&mut self) {
        let control = &mut self.rtc_timer_update;
        control.modify_sta_tsf_control(|w| {
            w.clear_sta_tsf_enable_low().clear_sta_tsf_enable_high();
        });
        control.modify_sta_tsf_control(|w| {
            w.set_sta_tsf_mode(StaTsfMode::Disabled);
        });
        control.order(Fence::All);
    }

    /// Stop the access point's TSF: [`WifiRadioRegisters::stop_softap_tsf`].
    pub(super) fn stop_softap_tsf(&mut self) {
        self.aux_tsf_control.modify_softap_control(|w| {
            w.clear_tsf_enable().clear_bit_30_opaque();
        });
    }
}

/// The words of an open MAC let go take its timers down: the reset of the MAC's block does not reach
/// them. Of a MAC that is not open, whose words may lie behind a closed clock, nothing is written.
impl<P: Placement> Drop for PowerWords<P> {
    fn drop(&mut self) {
        match self.timers {
            Timers::MayRun => self.stop_timers(),
            Timers::Stopped => {}
        }
    }
}

/// The clock of the station's TSF: microseconds, set from its access point's Timestamp.
///
/// The two TSFs are two clocks, and a reading of the one is none of the other's:
///
/// ```compile_fail,E0308
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::{
///     AccessPointTsfInstant, StationTsfInstant,
/// };
///
/// fn station(at: StationTsfInstant) {}
/// station(AccessPointTsfInstant::from_micros(0));
/// ```
#[derive(Clone, Copy, Debug)]
pub enum StationTsf {}

/// The clock of the access point's TSF: microseconds from its start.
#[derive(Clone, Copy, Debug)]
pub enum AccessPointTsf {}

/// An instant of the station's TSF.
pub type StationTsfInstant = DomainInstant<StationTsf>;

/// An instant of the access point's TSF.
pub type AccessPointTsfInstant = DomainInstant<AccessPointTsf>;

/// The interval between two TBTT events, in time units of 1024 us, at least one (IEEE Std
/// 802.11-2024, 9.4.1.3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaTbttInterval(NonZeroU16);

impl StaTbttInterval {
    /// `units` time units.
    pub const fn of_time_units(units: NonZeroU16) -> Self {
        Self(units)
    }

    const fn field(self) -> U32<{ sta_tbtt_interval::INTERVAL_TSF_BITS_35_10_WIDTH }> {
        U32::field::<0>(self.0.get() as u32)
    }
}

/// How long before a TBTT something happens, as the MAC's words hold it: sixteen bits of
/// microseconds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaTbttLead(u16);

impl StaTbttLead {
    /// `span` of the station's TSF, or none where it is longer than the word holds.
    pub const fn new(span: DomainDuration<StationTsf>) -> Option<Self> {
        let micros = span.as_micros();
        if micros > u16::MAX as u64 {
            return None;
        }
        Some(Self(micros as u16))
    }
}

/// What goes ahead of each TBTT.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaTbttLeads {
    /// How long before it the event fires.
    pub event: StaTbttLead,
    /// How long before it the light sleep ends.
    pub wake: StaTbttLead,
}

/// One station TBTT schedule, as the vendor power manager programs it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaTbttSchedule {
    /// The first TBTT, of which the MAC takes bits 35:10.
    pub first: StationTsfInstant,
    pub interval: StaTbttInterval,
    pub leads: StaTbttLeads,
}

/// The halves of a 64-bit TSF, low word first.
const fn tsf_words(at: StationTsfInstant) -> (u32, u32) {
    let value = at.as_micros();
    (value as u32, (value >> 32) as u32)
}

impl<M: MacPlacement, Q> WifiRadioRegisters<M, Open<M::Mac, Q>> {
    /// Return one coherent access-point TSF snapshot.
    ///
    /// The exclusive register owner covers select, both shared readback
    /// words and release. STA snapshots and TSF writes require the same
    /// owner, so no domain can change the selector within this transaction.
    /// No selected-register handle or callback escapes the method.
    ///
    /// SOURCE: complete pinned `libpp[hal_mac.o]::hal_get_tsf_time`, with
    /// interface one, selects SoftAP, reads high then low, and releases the
    /// selector using a fresh control read. The reviewed field is published
    /// as SNAPSHOT_SOFTAP_TSF; the words are shared with the station snapshot.
    pub fn access_point_tsf(&mut self) -> AccessPointTsfInstant {
        let registers = &mut self.power.tsf_load;
        registers.modify_tsf_load_control(|w| {
            w.set_snapshot_softap_tsf(
                oer_soc_espressif_esp32s31_pac::modem_pwr::dictionaries::Snapshot::Selected,
            );
        });
        let high = registers.read_snapshot_high().value();
        let low = registers.read_snapshot_low().value();
        registers.modify_tsf_load_control(|w| {
            w.set_snapshot_softap_tsf(
                oer_soc_espressif_esp32s31_pac::modem_pwr::dictionaries::Snapshot::Unselected,
            );
        });
        AccessPointTsfInstant::from_micros(u64::from(low) | (u64::from(high) << 32))
    }

    /// Return one coherent station TSF snapshot.
    ///
    /// SOURCE: complete rev0 ROM `rom[]::hal_get_sta_tsf` at `0x2f82c15c` sets
    /// CONTROL bit zero, reads the low word at `0x2010_d820`, reads the high
    /// word at `0x2010_d824`, then clears CONTROL bit zero. Both output
    /// pointers are present in this production specialization.
    pub fn station_tsf(&mut self) -> StationTsfInstant {
        use oer_soc_espressif_esp32s31_pac::modem_pwr::dictionaries::Snapshot;
        let registers = &mut self.power.tsf_load;
        registers.modify_tsf_load_control(|w| {
            w.set_snapshot_station_tsf(Snapshot::Selected);
        });
        let low = registers.read_snapshot_low().value();
        let high = registers.read_snapshot_high().value();
        registers.modify_tsf_load_control(|w| {
            w.set_snapshot_station_tsf(Snapshot::Unselected);
        });
        StationTsfInstant::from_micros(u64::from(low) | (u64::from(high) << 32))
    }

    /// Publish a station TSF value.
    ///
    /// SOURCE: complete `libpp.a[hal_tsf.o]`: `hal_set_sta_tsf`
    /// writes the low word, writes the high word and then asserts bit four at
    /// `0x2010_d814` through a fresh-read RMW.
    pub fn set_station_tsf(&mut self, at: StationTsfInstant) {
        let (low, high) = tsf_words(at);
        let load = &mut self.power.tsf_load;
        load.write_value_low(|w| {
            w.set_value(low);
        });
        load.write_value_high(|w| {
            w.set_value(high);
        });
        load.modify_tsf_load_control(|w| {
            w.set_load_station_tsf();
        });
        load.order(Fence::All);
    }

    /// Enable the station TSF scheduler.
    ///
    /// SOURCE: complete `libpp.a[hal_tsf.o]`: `hal_enable_sta_tsf`
    /// performs two fresh-read RMWs at `0x2010_d858`: first it sets bits 27
    /// and 31, then it replaces bits 22:19 with one.
    pub fn enable_station_tsf(&mut self) {
        let control = &mut self.power.rtc_timer_update;
        control.modify_sta_tsf_control(|w| {
            w.set_sta_tsf_enable_low().set_sta_tsf_enable_high();
        });
        control.modify_sta_tsf_control(|w| {
            w.set_sta_tsf_mode(StaTsfMode::Enabled);
        });
        control.order(Fence::All);
    }

    /// Stop the station TSF scheduler.
    ///
    /// SOURCE: complete `libpp.a[hal_tsf.o]::hal_disable_sta_tsf`, the two
    /// fresh-read RMWs of [`Self::enable_station_tsf`] undone in its order:
    /// bits 31 and 27 at `0x2010_d858` cleared, then bits 22:19.
    pub fn stop_station_tsf(&mut self) {
        self.power.stop_station_tsf();
    }

    /// Program the station TBTT schedule and enable its interrupt.
    ///
    /// SOURCE: complete pinned `libpp[pm.o]::pm_update_next_tbtt` disables
    /// and re-enables the station TBTT, programs the schedule with
    /// `hal_set_sta_tbtt`, then clears the SoC wakeup request and sets bit
    /// zero at `0x2010_d810`. Complete `hal_tsf.o::hal_disable_sta_tbtt`
    /// clears TBTT enable bit 26 at `0x2010_d858`; `hal_enable_sta_tbtt`
    /// sets it; `hal_set_sta_tbtt` writes the interval, the target, the
    /// target load strobe, the ahead time and the light-sleep wake lead, in
    /// that order. The station TBTT interrupt enable in the same leaves
    /// belongs to the interrupt epoch, which keeps it enabled; bit 26 gates
    /// the event.
    pub fn start_station_tbtt(&mut self, schedule: StaTbttSchedule) {
        self.stop_station_tbtt();
        self.power.rtc_timer_update.modify_sta_tsf_control(|w| {
            w.set_sta_tbtt_enable(
                oer_soc_espressif_esp32s31_pac::modem_pwr::dictionaries::Run::Running,
            );
        });

        self.set_station_tbtt_interval(schedule.interval);
        // SOURCE: the masked `publish_station_tbtt_target` transaction keeps
        // bits 31:26 and replaces TSF bits 35:10 (BLOB_LIBPP_HAL_TSF).
        self.power.sta_tbtt_target.modify_target(|w| {
            w.set_tsf_bits_35_10_window(schedule.first.as_micros());
        });
        self.power.tsf_load.modify_tsf_load_control(|w| {
            w.set_load_station_tbtt_target();
        });
        self.set_station_tbtt_leads(schedule.leads);

        let rtc = &mut self.power.rtc_timer_update;
        rtc.modify_soc_wakeup_clear(|w| {
            w.set_clear_request();
        });
        self.power.tsf_status.modify_wakeup_signal_clear(|w| {
            w.set_clear();
        });
        self.power.tsf_status.order(Fence::All);
    }

    /// Stop the station TBTT.
    ///
    /// SOURCE: complete pinned `libpp[hal_tsf.o]::hal_disable_sta_tbtt`
    /// clears bit 26 at `0x2010_d858`.
    pub fn stop_station_tbtt(&mut self) {
        self.power.stop_station_tbtt();
    }

    /// Replace the station TBTT lead and the light-sleep wake lead beside it.
    ///
    /// SOURCE: complete pinned `libpp[pm.o]::pm_update_params` calls
    /// `hal_set_sta_tbtt_ahead_time`, which replaces bits 15:0 at
    /// `0x2010_d858`, then `hal_set_sta_light_sleep_wake_ahead_time`, which
    /// replaces bits 31:16 at `0x2010_d840`.
    pub fn set_station_tbtt_leads(&mut self, StaTbttLeads { event, wake }: StaTbttLeads) {
        let rtc = &mut self.power.rtc_timer_update;
        rtc.modify_sta_tsf_control(|w| {
            w.set_sta_tbtt_ahead_time(event.0);
        });
        rtc.modify_sta_light_sleep_wake_ahead(|w| {
            w.set_time(wake.0);
        });
    }

    /// Replace the station TBTT interval, as the vendor does when the
    /// coexistence period changes.
    ///
    /// SOURCE: complete pinned `libpp[hal_tsf.o]::hal_set_sta_tbtt_interval`
    /// replaces bits 25:0 at `0x2010_d85c` with the interval in microseconds
    /// shifted right by ten: the interval in time units.
    pub fn set_station_tbtt_interval(&mut self, interval: StaTbttInterval) {
        self.power.rtc_timer_update.modify_sta_tbtt_interval(|w| {
            w.set_interval_tsf_bits_35_10(interval.field());
        });
    }
}

#[cfg(test)]
mod tests;
