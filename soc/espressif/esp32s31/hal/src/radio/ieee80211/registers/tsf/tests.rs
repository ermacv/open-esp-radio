//! The TSF transactions over host memory.

use oer_portable_time_values::DomainDuration;
use oer_soc_espressif_esp32s31_pac::modem_pwr::{
    snapshot_high, snapshot_low, soc_wakeup_clear, sta_light_sleep_wake_ahead, sta_tbtt_interval,
    sta_tsf_control::{self, StaTsfMode},
    target, tsf_load_control, value_high, value_low, wakeup_signal_clear,
};

use super::{
    AccessPointTsfInstant, StaTbttInterval, StaTbttLead, StaTbttLeads, StaTbttSchedule,
    StationTsfInstant,
};
use crate::radio::ieee80211::registers::HostWords;

fn interval(time_units: u16) -> StaTbttInterval {
    StaTbttInterval::of_time_units(time_units.try_into().unwrap())
}

fn leads(event: u64, wake: u64) -> StaTbttLeads {
    let lead = |micros| StaTbttLead::new(DomainDuration::from_micros(micros)).unwrap();
    StaTbttLeads {
        event: lead(event),
        wake: lead(wake),
    }
}

/// A lead longer than its sixteen bits is none, and is not cut.
#[test]
fn a_lead_is_no_longer_than_its_word() {
    let lead = |micros| StaTbttLead::new(DomainDuration::from_micros(micros));
    assert!(lead(0xffff).is_some());
    assert_eq!(lead(0x1_0000), None);
}

/// The (part, offset) of each changed word.
fn changed(before: &HostWords, after: &HostWords) -> std::vec::Vec<(&'static str, usize)> {
    before
        .changes(after)
        .into_iter()
        .map(|(part, offset, _)| (part, offset))
        .collect()
}

#[test]
fn a_station_tsf_is_loaded_low_word_high_word_then_strobe() {
    let mut words = HostWords::filled(0);
    let before = words.clone();
    words
        .owners()
        .registers
        .power
        .set_station_tsf(StationTsfInstant::from_micros(0x1122_3344_5566_7788));
    let changes = before.changes(&words);
    assert_eq!(
        changed(&before, &words),
        [
            ("wifi_mac_tsf_load", tsf_load_control::OFFSET),
            ("wifi_mac_tsf_load", value_low::OFFSET),
            ("wifi_mac_tsf_load", value_high::OFFSET),
        ]
    );
    assert_eq!(changes.get(1).map(|change| change.2), Some(0x5566_7788));
    assert_eq!(changes.get(2).map(|change| change.2), Some(0x1122_3344));
    let owners = words.owners();
    let control = owners.registers.power.tsf_load.read_tsf_load_control();
    assert!(control.load_station_tsf());
    assert!(!control.load_softap_tsf());
    assert_eq!(
        control.snapshot_station_tsf(),
        oer_soc_espressif_esp32s31_pac::modem_pwr::dictionaries::Snapshot::Unselected
    );
}

#[test]
fn snapshots_select_read_and_release_without_leaving_a_change() {
    let mut words = HostWords::filled(0);
    for (offset, value) in [
        (snapshot_low::OFFSET, 0x0bad_cafe),
        (snapshot_high::OFFSET, 0x0000_0123),
    ] {
        if let Some(word) = words.wifi_mac_tsf_load.get_mut(offset / 4) {
            *word = value;
        }
    }
    let before = words.clone();
    let (station, access_point) = {
        let mut owners = words.owners();
        (
            owners.registers.power.station_tsf(),
            owners.registers.power.access_point_tsf(),
        )
    };
    assert_eq!(
        station,
        StationTsfInstant::from_micros(0x0000_0123_0bad_cafe)
    );
    assert_eq!(
        access_point,
        AccessPointTsfInstant::from_micros(0x0000_0123_0bad_cafe)
    );
    assert_eq!(before.changes(&words), []);
}

#[test]
fn the_station_tsf_scheduler_is_enabled_in_two_edges() {
    let mut words = HostWords::filled(0);
    let before = words.clone();
    words.owners().registers.power.enable_station_tsf();
    assert_eq!(
        changed(&before, &words),
        [("wifi_mac_rtc_timer_update", sta_tsf_control::OFFSET)]
    );
    let owners = words.owners();
    let control = owners
        .registers
        .power
        .rtc_timer_update
        .read_sta_tsf_control();
    assert!(control.sta_tsf_enable_low() && control.sta_tsf_enable_high());
    assert_eq!(control.sta_tsf_mode_variant(), Some(StaTsfMode::Enabled));
    assert_eq!(
        control.sta_tbtt_enable(),
        oer_soc_espressif_esp32s31_pac::modem_pwr::dictionaries::Run::Stopped
    );
}

/// The stop takes back both enables and the mode, whatever the word held, and
/// nothing else of it: the TBTT's enable is its own stop's.
#[test]
fn the_station_tsf_schedulers_stop_takes_back_its_enables_and_its_mode() {
    let mut words = HostWords::filled(u32::MAX);
    let before = words.clone();
    words.owners().registers.power.stop_station_tsf();
    assert_eq!(
        changed(&before, &words),
        [("wifi_mac_rtc_timer_update", sta_tsf_control::OFFSET)]
    );
    {
        let owners = words.owners();
        let control = owners
            .registers
            .power
            .rtc_timer_update
            .read_sta_tsf_control();
        assert!(!control.sta_tsf_enable_low() && !control.sta_tsf_enable_high());
        assert_eq!(control.sta_tsf_mode_variant(), Some(StaTsfMode::Disabled));
        assert_eq!(
            control.sta_tbtt_enable(),
            oer_soc_espressif_esp32s31_pac::modem_pwr::dictionaries::Run::Running
        );
    }
    // An enabled scheduler stopped is the word it was enabled in.
    let mut words = HostWords::filled(0);
    let before = words.clone();
    words.owners().registers.power.enable_station_tsf();
    words.owners().registers.power.stop_station_tsf();
    assert_eq!(changed(&before, &words), []);
}

#[test]
fn a_tbtt_schedule_programs_every_word_of_hal_set_sta_tbtt() {
    let mut words = HostWords::filled(0);
    let before = words.clone();
    words
        .owners()
        .registers
        .power
        .start_station_tbtt(StaTbttSchedule {
            first: StationTsfInstant::from_micros(0x0000_000f_ffff_fc00 | 0x3ff),
            interval: interval(100),
            leads: leads(0x1234, 0x0567),
        });
    assert_eq!(
        changed(&before, &words),
        [
            ("wifi_mac_rtc_timer_update", soc_wakeup_clear::OFFSET),
            (
                "wifi_mac_rtc_timer_update",
                sta_light_sleep_wake_ahead::OFFSET
            ),
            ("wifi_mac_rtc_timer_update", sta_tsf_control::OFFSET),
            ("wifi_mac_rtc_timer_update", sta_tbtt_interval::OFFSET),
            ("wifi_mac_sta_tbtt_target", target::OFFSET),
            ("wifi_mac_tsf_load", tsf_load_control::OFFSET),
            ("wifi_mac_tsf_status", wakeup_signal_clear::OFFSET),
        ]
    );
    let owners = words.owners();
    let rtc = &owners.registers.power.rtc_timer_update;
    let control = rtc.read_sta_tsf_control();
    assert_eq!(
        control.sta_tbtt_enable(),
        oer_soc_espressif_esp32s31_pac::modem_pwr::dictionaries::Run::Running
    );
    assert_eq!(control.sta_tbtt_ahead_time(), 0x1234);
    assert_eq!(rtc.read_sta_light_sleep_wake_ahead().time(), 0x0567);
    assert_eq!(
        rtc.read_sta_tbtt_interval().interval_tsf_bits_35_10().get(),
        102_400 >> 10
    );
    assert!(rtc.read_soc_wakeup_clear().clear_request());
    // TSF bits 35:10 of the first TBTT; bits 31:26 of the word are kept.
    let target = owners.registers.power.sta_tbtt_target.read_target();
    assert_eq!(target.tsf_bits_35_10().get(), 0x03ff_ffff);
    assert_eq!(target.bits_26_31_opaque().get(), 0);
    assert!(
        owners
            .registers
            .power
            .tsf_load
            .read_tsf_load_control()
            .load_station_tbtt_target()
    );
    assert!(
        owners
            .registers
            .power
            .tsf_status
            .read_wakeup_signal_clear()
            .clear()
    );
}

#[test]
fn stopping_the_tbtt_clears_only_its_enable() {
    let mut words = HostWords::filled(u32::MAX);
    let before = words.clone();
    words.owners().registers.power.stop_station_tbtt();
    assert_eq!(
        changed(&before, &words),
        [("wifi_mac_rtc_timer_update", sta_tsf_control::OFFSET)]
    );
    let owners = words.owners();
    let control = owners
        .registers
        .power
        .rtc_timer_update
        .read_sta_tsf_control();
    assert_eq!(
        control.sta_tbtt_enable(),
        oer_soc_espressif_esp32s31_pac::modem_pwr::dictionaries::Run::Stopped
    );
    assert!(control.sta_tsf_enable_low() && control.sta_tsf_enable_high());
}

#[test]
fn the_tbtt_leads_and_interval_replace_their_fields() {
    let mut words = HostWords::filled(u32::MAX);
    {
        let mut owners = words.owners();
        owners
            .registers
            .power
            .set_station_tbtt_leads(leads(0x0102, 0x0304));
        owners
            .registers
            .power
            .set_station_tbtt_interval(interval(0x1000));
    }
    let owners = words.owners();
    let rtc = &owners.registers.power.rtc_timer_update;
    let control = rtc.read_sta_tsf_control();
    assert_eq!(control.sta_tbtt_ahead_time(), 0x0102);
    assert_eq!(
        control.sta_tbtt_enable(),
        oer_soc_espressif_esp32s31_pac::modem_pwr::dictionaries::Run::Running
    );
    let wake = rtc.read_sta_light_sleep_wake_ahead();
    assert_eq!(wake.time(), 0x0304);
    assert_eq!(wake.bits_0_15_opaque(), 0xffff);
    let interval = rtc.read_sta_tbtt_interval();
    assert_eq!(interval.interval_tsf_bits_35_10().get(), 0x1000);
    assert_eq!(interval.bits_30_31_opaque().get(), 0b11);
}

#[test]
fn the_tbtt_target_takes_tsf_bits_35_to_10() {
    // Ones below bit 10 and above bit 35, a pattern between: the target
    // holds the pattern alone.
    let pattern = 0x0123_4567_u64;
    let tsf = (0xf_u64 << 36) | (pattern << 10) | 0x3ff;
    let mut words = HostWords::filled(0);
    words
        .owners()
        .registers
        .power
        .start_station_tbtt(StaTbttSchedule {
            first: StationTsfInstant::from_micros(tsf),
            interval: interval(100),
            leads: leads(0, 0),
        });
    let owners = words.owners();
    let target = owners.registers.power.sta_tbtt_target.read_target();
    assert_eq!(u64::from(target.tsf_bits_35_10().get()), pattern);
}
