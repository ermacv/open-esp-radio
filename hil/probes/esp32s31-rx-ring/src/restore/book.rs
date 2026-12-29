//! The boot's table of the written-back fields, and its readings.

use super::Restore;
use crate::phy::{Phy, Place};
use oer_hil_services_radio_pair::{
    BusForRead, FieldsRead, RESTORE_POINTS, RestoreAt, RestoreFieldValues, RestorePoint,
    RestoreTable, ToneArm, ToneControl,
};
use oer_soc_espressif_esp32s31_drivers_radio_phy::Rf;
use oer_soc_espressif_esp32s31_hal::radio::phy::power_words::ModemBus;
use oer_soc_espressif_esp32s31_hal::radio::phy::{FrontEndRead, front_end_read};
use oer_soc_espressif_esp32s31_hal::radio::places::RadioPlaces;
use oer_soc_espressif_esp32s31_hal::radio::{clocks::RadioClocks, phy::PhyPartition};
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus;
use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::modem_ctrl0::RegModemClkEn;

/// The boot's table: each point in the order it was read, the starts
/// begun, and the points that came after the table was full.
#[derive(Default)]
pub(crate) struct Book {
    points: heapless::Vec<RestorePoint, RESTORE_POINTS>,
    /// The bring-ups begun this boot: the start each point belongs to.
    starts: u8,
    not_kept: u8,
}

impl Book {
    fn keep(&mut self, at: RestoreAt, read: FieldsRead) {
        let point = RestorePoint {
            at,
            start: self.starts,
            read,
        };
        if self.points.push(point).is_err() {
            self.not_kept = self.not_kept.saturating_add(1);
        }
    }
}

impl Restore for Book {
    fn boot(&mut self, clocks: &mut RadioClocks, words: &mut PhyPartition, bus: &mut AnalogBus) {
        self.keep(
            RestoreAt::Boot,
            at_rest(|| {
                oer_soc_espressif_esp32s31_hal::radio::phy::PhyModule::over(clocks, words, bus)
                    .read_front_end(|read| values(&read))
            }),
        );
    }

    fn before_registration(&mut self, place: &mut Place<'_, '_>) {
        self.starts = self.starts.saturating_add(1);
        self.keep(
            RestoreAt::BeforeRegistration,
            at_rest(|| place.read_front_end(|read| values(&read))),
        );
    }

    fn open(&mut self, at: RestoreAt, phy: &mut Phy<'_, '_, '_>) {
        self.keep(at, with_rf_open(phy));
    }

    fn taken_down(&mut self, place: &mut Place<'_, '_>) {
        self.keep(
            RestoreAt::TakenDown,
            at_rest(|| place.read_front_end(|read| values(&read))),
        );
    }

    fn table(&self) -> RestoreTable {
        RestoreTable::Table {
            points: self.points.clone(),
            not_kept: self.not_kept,
        }
    }
}

/// The fields at rest, no registration alive: the modem's domain and its bus clock read first; `read`
/// holds the clocks for its length, so a bus that stood closed is opened for it alone.
fn at_rest(read: impl FnOnce() -> RestoreFieldValues) -> FieldsRead {
    let clock = crate::phy::modem_bus_clock();
    let conf = clock.read_modem_conf();
    if !conf.modem_apb_clk_en() || conf.modem_rst_en() {
        return FieldsRead::DomainOff;
    }
    let bus = match clock.read_modem_ctrl0().reg_modem_clk_en() {
        RegModemClkEn::Enabled => BusForRead::Open,
        RegModemClkEn::Disabled => BusForRead::Opened,
    };
    FieldsRead::Read {
        bus,
        fields: read(),
    }
}

/// The fields with RF open, through the bus as the HAL's power observation
/// finds it; nothing opened. RF in another state lends no registers, and reads as
/// a closed bus.
fn with_rf_open(phy: &mut Phy<'_, '_, '_>) -> FieldsRead {
    if let ModemBus::Closed = phy.observe_power().1 {
        return FieldsRead::BusClosed;
    }
    match phy.rf() {
        Rf::Open(mut open) => FieldsRead::Read {
            bus: BusForRead::Open,
            fields: values(&front_end_read(&open.hardware())),
        },
        Rf::Closed(_) | Rf::Out => FieldsRead::BusClosed,
    }
}

/// The three observers' fields.
fn values<P: RadioPlaces>(read: &FrontEndRead<'_, P>) -> RestoreFieldValues {
    use oer_ip_espressif_fe_block::registers::tone_path_0_control::ToneEnableOrArm;
    let detector = read.baseband.observe_txdc_power_detector();
    let tone = read.baseband.read_tone_path_0_control();
    RestoreFieldValues {
        rx_dco_control: narrow(read.receive_dc_offset.observe_control().get()),
        pwdet_table_low: detector.table,
        pwdet_calibration: detector.calibration,
        tone: ToneControl {
            selector_high: tone.selector_high(),
            bits_8_9: narrow(tone.selector_top().get()),
            negated_step_or_attenuation: tone.negated_step_or_attenuation(),
            tone: match tone.tone_enable_or_arm() {
                ToneEnableOrArm::Disarmed => ToneArm::Disarmed,
                ToneEnableOrArm::Armed => ToneArm::Armed,
            },
            bits_19_21: narrow(tone.bits_19_21_opaque().get()),
            bits_22_23: narrow(tone.bits_22_23_opaque().get()),
            txiq_polarity_image: narrow(tone.txiq_polarity_image().get()),
            bits_28_31: narrow(tone.bits_28_31_opaque().get()),
        },
    }
}

/// A field of at most four bits, as a byte.
fn narrow(bits: u32) -> u8 {
    u8::try_from(bits).unwrap_or(u8::MAX)
}
