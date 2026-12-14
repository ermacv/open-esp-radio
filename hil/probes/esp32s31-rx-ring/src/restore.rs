//! The fields the PHY's calibrations change and write back, read at the
//! points of a boot: the RX DCO
//! control, TX-DC PWDET's two fields and the first tone path's control,
//! each through the HAL's read-only observer, nothing of them written.
//!
//! At rest (the boot's point, before a registration, after a take-down) no
//! registration is alive: the modem's `MODEM_CONF` is read first through
//! the probe's claim of the modem's clock word; with its APB clock off or
//! its reset held nothing is opened or read. Otherwise the modem's bus
//! clock, when closed, is opened for the read alone and closed right after:
//! the one word written. With RF open the bus is read as the HAL's power
//! observation finds it, and nothing is opened.
//!
//! Built with `restore-fields`, the receiver keeps the boot's table in a
//! [`Book`] and runs a tracking pass at threshold zero after each bring-up's
//! channel; built without, its observer is [`Unobserved`], which reads and
//! runs nothing and refuses the table.

use crate::radio::{BringUpObserver, Failure, Radio, RadioTimer, RfOpen, Unobserved};
use oer_chips_esp32s31_hal::peripherals::temperature_sensor::PoweredTemperature;
use oer_chips_esp32s31_hal::radio::phy::power_words::ModemBus;
use oer_chips_esp32s31_hal::radio::phy::registers::AnalogBus;
use oer_chips_esp32s31_hal::system::owner::SharedPhyAccess;
use oer_chips_esp32s31_pac::hp_sys_clkrst::modem_ctrl0::RegModemClkEn;
use oer_chips_esp32s31_radio_phy::owner::{ChipPhy, PhyStateRight};
use oer_hil_services_radio_pair::{
    self as service, BusForRead, FieldsRead, RESTORE_POINTS, RestoreAt, RestoreFieldValues,
    RestorePoint, RestoreTable, ToneArm, ToneControl,
};

/// The receiver's observer of its bring-ups, chosen by its build.
#[cfg(feature = "restore-fields")]
pub(crate) type Observer = Book;
/// The receiver's observer of its bring-ups, chosen by its build.
#[cfg(not(feature = "restore-fields"))]
pub(crate) type Observer = Unobserved;

/// What the receiver's worker shows its observer beside a bring-up: the
/// boot's point, each take-down's, and the table asked for.
pub(crate) trait Restore: BringUpObserver + Default {
    /// The radio split, before any request.
    fn boot(&mut self, radio: &mut Radio, right: &mut PhyStateRight<ChipPhy>, bus: &mut AnalogBus);
    /// The PHY's guard ended by a take-down.
    fn taken_down(
        &mut self,
        radio: &mut Radio,
        right: &mut PhyStateRight<ChipPhy>,
        bus: &mut AnalogBus,
    );
    /// The answer to [`service::RestoreFields`].
    fn table(&self) -> RestoreTable;
}

impl Restore for Unobserved {
    fn boot(
        &mut self,
        _radio: &mut Radio,
        _right: &mut PhyStateRight<ChipPhy>,
        _bus: &mut AnalogBus,
    ) {
    }

    fn taken_down(
        &mut self,
        _radio: &mut Radio,
        _right: &mut PhyStateRight<ChipPhy>,
        _bus: &mut AnalogBus,
    ) {
    }

    fn table(&self) -> RestoreTable {
        RestoreTable::Refused(service::Refusal::NotBuilt)
    }
}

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

impl BringUpObserver for Book {
    fn before_registration(
        &mut self,
        radio: &mut Radio,
        right: &mut PhyStateRight<ChipPhy>,
        bus: &mut AnalogBus,
    ) {
        self.starts = self.starts.saturating_add(1);
        self.keep(RestoreAt::BeforeRegistration, at_rest(radio, right, bus));
    }

    fn registered(&mut self, open: &mut RfOpen<'_, '_>) {
        self.keep(RestoreAt::Registered, with_rf_open(open));
    }

    /// The channel's point, then one tracking pass at threshold zero (its
    /// common and transmit branches due) and its point; the vendor's
    /// threshold again.
    async fn tuned<'a, 't>(
        &mut self,
        mut open: RfOpen<'a, 't>,
        sensor: &PoweredTemperature<'_>,
        _timer: &RadioTimer<'_>,
    ) -> Result<RfOpen<'a, 't>, Failure> {
        self.keep(RestoreAt::Tuned, with_rf_open(&mut open));
        open.set_calibration_threshold(
            oer_chips_esp32s31_radio_phy::CalibrationThreshold::Diagnostic(0),
        );
        let tracked = oer_chips_esp32s31_radio_phy::track(
            open,
            sensor,
            oer_chips_esp32s31_radio_phy::NoopPhyTargetObserver,
        );
        let (mut open, outcome) = tracked.map_err(|_| (crate::radio::phase::MAINTAIN, 1))?;
        open.set_calibration_threshold(oer_chips_esp32s31_radio_phy::CalibrationThreshold::Vendor);
        self.keep(
            RestoreAt::Tracked {
                common: outcome.calibration.common,
            },
            with_rf_open(&mut open),
        );
        Ok(open)
    }
}

impl Restore for Book {
    fn boot(&mut self, radio: &mut Radio, right: &mut PhyStateRight<ChipPhy>, bus: &mut AnalogBus) {
        self.keep(RestoreAt::Boot, at_rest(radio, right, bus));
    }

    fn taken_down(
        &mut self,
        radio: &mut Radio,
        right: &mut PhyStateRight<ChipPhy>,
        bus: &mut AnalogBus,
    ) {
        self.keep(RestoreAt::TakenDown, at_rest(radio, right, bus));
    }

    fn table(&self) -> RestoreTable {
        RestoreTable::Table {
            points: self.points.clone(),
            not_kept: self.not_kept,
        }
    }
}

/// The fields at rest, no registration alive: the modem's domain read
/// first, its bus clock opened for the read alone when closed.
fn at_rest(
    radio: &mut Radio,
    right: &mut PhyStateRight<ChipPhy>,
    analog: &mut AnalogBus,
) -> FieldsRead {
    let mut clock = crate::image::modem_bus_clock();
    let conf = clock.read_modem_conf();
    if !conf.modem_apb_clk_en() || conf.modem_rst_en() {
        return FieldsRead::DomainOff;
    }
    let bus = match clock.read_modem_ctrl0().reg_modem_clk_en() {
        RegModemClkEn::Enabled => BusForRead::Open,
        RegModemClkEn::Disabled => BusForRead::Opened,
    };
    if let BusForRead::Opened = bus {
        clock.modify_modem_ctrl0(|w| {
            w.set_reg_modem_clk_en(RegModemClkEn::Enabled);
        });
    }
    let fields = values(&radio.phy_registers_at_rest(right, analog));
    if let BusForRead::Opened = bus {
        clock.modify_modem_ctrl0(|w| {
            w.set_reg_modem_clk_en(RegModemClkEn::Disabled);
        });
    }
    FieldsRead::Read { bus, fields }
}

/// The fields with RF open, through the bus as the HAL's power observation
/// finds it; nothing opened.
fn with_rf_open(open: &mut RfOpen<'_, '_>) -> FieldsRead {
    if let ModemBus::Closed = open.radio().observe_power().1 {
        return FieldsRead::BusClosed;
    }
    FieldsRead::Read {
        bus: BusForRead::Open,
        fields: values(&open.hardware()),
    }
}

/// The three observers' fields.
fn values(registers: &impl SharedPhyAccess) -> RestoreFieldValues {
    use oer_chips_esp32s31_hal::radio::phy::{baseband, rx_dco};
    let (pwdet_table_low, pwdet_calibration) = baseband::observe_tx_dc_pwdet(registers);
    let tone = baseband::observe_tone_path_0_control(registers);
    RestoreFieldValues {
        rx_dco_control: narrow(rx_dco::observe_control(registers).get()),
        pwdet_table_low,
        pwdet_calibration,
        tone: ToneControl {
            selector_high: tone.selector_high(),
            bits_8_9: narrow(tone.bits_8_9_opaque().get()),
            negated_step_or_attenuation: tone.negated_step_or_attenuation(),
            tone: match tone.tone_enable_or_arm() {
                oer_chips_esp32s31_hal::types::PhyTone::Disarmed => ToneArm::Disarmed,
                oer_chips_esp32s31_hal::types::PhyTone::Armed => ToneArm::Armed,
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
