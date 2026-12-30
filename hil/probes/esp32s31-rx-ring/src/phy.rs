//! What the receiver reads of its PHY: the session's waits, the temperature
//! reads, the PHY's record and searches, the registers after a bring-up and the
//! radio's power and clock words. The session it composes (`crate::session`)
//! reads them between its scopes and its turns.

use crate::apart::poll_apart;
use crate::pair::{Readings, cause_and_power, power, push};
use oer_hil_services_radio_pair::{self as service, Item, Reading, Value};
use oer_ip_espressif_tsens_driver::Powered;
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_composition::start::Timer as AppTimer;
use oer_soc_espressif_esp32s31_drivers_radio_phy::record::{
    MasterFound, PhyRecord, RxDcSearches, Transaction, Vertices, WaitSite,
};
use oer_soc_espressif_esp32s31_drivers_radio_phy::wait::{
    PollSpan, Polled, Seen, WaitTally, Waited,
};
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    DcodePair, PhyCalibrationSnapshot, PhyObserver, Rf,
};
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::{Code, Range, SensorSupply};
use oer_soc_espressif_esp32s31_hal::radio::phy::power_words::{ModemBus, RadioPowerWords};

/// The most power, clock and reset words one reading of them holds.
pub(crate) const POWER_READINGS: usize = 32;

/// The power, clock and reset words of one point.
pub(crate) type PowerReadings = heapless::Vec<Reading, POWER_READINGS>;

/// The application level's timer as the PHY's operations take it: the
/// executor's beside the settle counter, its waits counted in the session's
/// book.
pub(crate) type SessionTimer<'t> = oer_soc_espressif_esp32s31_drivers_radio_phy::wait::PhyTimer<
    't,
    AppTimer<'t>,
    oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
    &'t WaitBook,
>;
/// The PHY's guard, over the session's parts.
pub(crate) type Phy<'p, 'a, 't> =
    oer_soc_espressif_esp32s31_drivers_radio_phy::Phy<'p, 'a, SessionTimer<'t>>;
/// The PHY's one place in the session's frame.
pub(crate) type Place<'a, 't> =
    oer_soc_espressif_esp32s31_drivers_radio_phy::PhyPlace<'a, SessionTimer<'t>>;

/// The session's waits and polls of readiness by kind: those since it was
/// last read, counted in place ([`crate::book::Book`]), and the last
/// registration's, kept for its request.
#[derive(Default)]
pub(crate) struct WaitBook {
    running: crate::book::Book,
    registration: core::cell::Cell<service::Waits>,
}

impl WaitBook {
    /// The waits since the last read, and an empty book.
    pub(crate) fn take(&self) -> service::Waits {
        self.running.take()
    }

    /// The waits since the last read are the registration's that just
    /// ended, whether it completed or failed.
    pub(crate) fn registered(&self) {
        // Of every registration of the boot, the references' polls together.
        let before = self.registration.get().polls.pwdet_ready;
        let mut waits = self.running.take();
        let now = &mut waits.polls.pwdet_ready;
        now.count = now.count.saturating_add(before.count);
        now.reads = now.reads.saturating_add(before.reads);
        now.ready = now.ready.saturating_add(before.ready);
        now.taken_micros = now.taken_micros.saturating_add(before.taken_micros);
        now.most_reads = now.most_reads.max(before.most_reads);
        now.longest_micros = now.longest_micros.max(before.longest_micros);
        self.registration.set(waits);
    }

    /// The last registration's waits; none when no registration ran.
    pub(crate) fn registration(&self) -> service::Waits {
        self.registration.get()
    }
}

impl WaitTally for WaitBook {
    const COUNTS: bool = true;
    fn waited(&self, kind: Waited, asked: Duration, taken: Duration) {
        use crate::book::WaitKind;
        let kind = match kind {
            Waited::SettleSpun => WaitKind::SettleSpun,
            Waited::SettleTimed => WaitKind::SettleTimed,
        };
        self.running
            .waited(kind, asked.record_micros(), taken.record_micros());
    }
    fn polled(&self, kind: Polled, reads: u32, ready: Seen, taken: PollSpan) {
        use crate::book::PollKind;
        let kind = match kind {
            Polled::DcIqReadiness => PollKind::DcIqReadiness,
            Polled::ToneSarReady => PollKind::ToneSarReady,
            Polled::PwdetReady => PollKind::PwdetReady,
            Polled::TxDcReady => PollKind::TxDcReady,
            Polled::FrequencyReady => PollKind::FrequencyReady,
            Polled::RfpllLock => PollKind::RfpllLock,
            Polled::BusCommand => PollKind::BusCommand,
            Polled::PbusForceTest => PollKind::PbusForceTest,
            Polled::SdmStable => PollKind::SdmStable,
            Polled::ChargePumpLock => PollKind::ChargePumpLock,
        };
        let seen = match ready {
            Seen::Ready => crate::book::Seen::Ready,
            Seen::NotReady => crate::book::Seen::NotReady,
        };
        self.running
            .polled(kind, reads, seen, taken.record_micros());
    }
}

/// The range that the first temperature read of an operation found on the bus:
/// the first a tracking pass or a channel selection reports. The probe
/// reads it after the registration and after each wake.
#[derive(Default)]
pub(crate) struct FirstRange(core::cell::Cell<Option<Range>>);

impl FirstRange {
    /// The range the first read found, if a read ran.
    pub(crate) fn get(&self) -> Option<Range> {
        self.0.get()
    }

    fn seen(&self, found: Range) {
        if self.0.get().is_none() {
            self.0.set(Some(found));
        }
    }
}

impl PhyObserver for &FirstRange {
    fn temperature_completed(
        &mut self,
        outcome: oer_soc_espressif_esp32s31_drivers_radio_phy::PhyTemperatureOutcome,
    ) {
        self.seen(outcome.sensor_range);
    }
}

/// The PHY's record as the service reports it.
pub(crate) fn phy_record_of(record: &PhyRecord) -> service::PhyRecord {
    service::PhyRecord {
        count: record.count(),
        last: record.last().map(|last| service::ExhaustedWait {
            site: site_of(last.site),
            transaction: match last.transaction {
                Transaction::Pbus(_) => service::Transaction::Pbus,
                Transaction::AnalogBus(_) => service::Transaction::AnalogBus,
                Transaction::MasterReset(_) => service::Transaction::MasterReset,
                Transaction::RfpllLock => service::Transaction::RfpllLock,
                Transaction::FrequencyReady => service::Transaction::FrequencyReady,
                Transaction::SdmStable => service::Transaction::SdmStable,
                Transaction::ChargePumpLock => service::Transaction::ChargePumpLock,
                Transaction::TemperatureDac(_) => service::Transaction::TemperatureDac,
                Transaction::EstimatorReady => service::Transaction::EstimatorReady,
                Transaction::SarReady => service::Transaction::SarReady,
                Transaction::TxDcReady => service::Transaction::TxDcReady,
            },
        }),
        busy_master: match record.master() {
            MasterFound::Idle => None,
            MasterFound::Busy { last, .. } => Some(service::BusyMaster {
                site: site_of(last.site),
                host: match last.host {
                    oer_soc_espressif_esp32s31_hal::analog_i2c::Host::Host0 => {
                        service::MasterHost::Host0
                    }
                    oer_soc_espressif_esp32s31_hal::analog_i2c::Host::Host1 => {
                        service::MasterHost::Host1
                    }
                },
            }),
        },
    }
}

/// The PHY record's searches as the service reports them.
pub(crate) fn searches_of(record: &PhyRecord) -> service::Searches {
    service::Searches::Read {
        vertices: match record.vertices() {
            Vertices::Found => service::Vertices::Found,
            Vertices::Missed { last, count } => service::Vertices::Missed {
                last: service::MissedVertex {
                    row: last.row.to_u8(),
                    component: last.component.index(),
                    fits: last.fits,
                    code: last.code.get(),
                },
                count: count.get(),
            },
        },
        rx_dc: match record.rx_dc() {
            RxDcSearches::Converged => service::RxDcSearches::Converged,
            RxDcSearches::Limited { last, count } => service::RxDcSearches::Limited {
                last: service::RxDcQuality {
                    shared_baseband: mask(last.shared_baseband()),
                    wifi_baseband: mask(last.wifi_baseband()),
                    wifi_fine: mask(last.wifi_fine()),
                },
                count: count.get(),
            },
        },
    }
}

/// A bank's searches as the link carries them: bit `i` set where search
/// `i` converged. Each bank has at most 16 searches, so the mask's width
/// is the result's, checked where it is built.
fn mask<
    M: From<u8> + core::ops::BitOr<Output = M> + core::ops::Shl<usize, Output = M>,
    const N: usize,
>(
    converged: [bool; N],
) -> M {
    const {
        if N > 8 * core::mem::size_of::<M>() {
            panic!("a bank's searches fit its mask");
        }
    }
    converged
        .into_iter()
        .enumerate()
        .fold(M::from(0), |mask, (index, converged)| {
            mask | (M::from(u8::from(converged)) << index)
        })
}

/// A wait's site as the service names it.
const fn site_of(site: WaitSite) -> service::WaitSite {
    use service::WaitSite as S;
    match site {
        WaitSite::WakePbusClear => S::WakePbusClear,
        WaitSite::TrackingPbusClear => S::TrackingPbusClear,
        WaitSite::ColdPbusClear => S::ColdPbusClear,
        WaitSite::RxGain => S::RxGain,
        WaitSite::RxSaturation => S::RxSaturation,
        WaitSite::RxIqGain => S::RxIqGain,
        WaitSite::RxIqInit => S::RxIqInit,
        WaitSite::RxDcOffset => S::RxDcOffset,
        WaitSite::TxCapEnvironment => S::TxCapEnvironment,
        WaitSite::TxPowerEnvironment => S::TxPowerEnvironment,
        WaitSite::TxIqEnvironment => S::TxIqEnvironment,
        WaitSite::BluetoothTxPowerEnvironment => S::BluetoothTxPowerEnvironment,
        WaitSite::TxDcOffset => S::TxDcOffset,
        WaitSite::TxDcPowerDetector => S::TxDcPowerDetector,
        WaitSite::TxDcPowerDetectorSearch => S::TxDcPowerDetectorSearch,
        WaitSite::TxIq => S::TxIq,
        WaitSite::TxPowerDetector => S::TxPowerDetector,
        WaitSite::TxCap => S::TxCap,
        WaitSite::TxPower => S::TxPower,
        WaitSite::BluetoothTxPower => S::BluetoothTxPower,
        WaitSite::BluetoothTxFilter => S::BluetoothTxFilter,
        WaitSite::RxGainField => S::RxGainField,
        WaitSite::TrackingField => S::TrackingField,
        WaitSite::TxCapField => S::TxCapField,
        WaitSite::TxPowerField => S::TxPowerField,
        WaitSite::BluetoothTxCapField => S::BluetoothTxCapField,
        WaitSite::BluetoothTxPowerField => S::BluetoothTxPowerField,
        WaitSite::TxIqField => S::TxIqField,
        WaitSite::ChannelFrequencyInit => S::ChannelFrequencyInit,
        WaitSite::CrystalDutyFrequency => S::CrystalDutyFrequency,
        WaitSite::CrystalDuty => S::CrystalDuty,
        WaitSite::BluetoothTxGainFrequency => S::BluetoothTxGainFrequency,
        WaitSite::RxIqInitFrequency => S::RxIqInitFrequency,
        WaitSite::TxIqInitFrequency => S::TxIqInitFrequency,
        WaitSite::RxGainFrequency => S::RxGainFrequency,
        WaitSite::TxCapFrequency => S::TxCapFrequency,
        WaitSite::TxPowerFrequency => S::TxPowerFrequency,
        WaitSite::BasebandDcode => S::BasebandDcode,
        WaitSite::TrackingDcode => S::TrackingDcode,
        WaitSite::WakeClockGenerator => S::WakeClockGenerator,
        WaitSite::WakeFrequencyI2c => S::WakeFrequencyI2c,
        WaitSite::ColdOpenI2c => S::ColdOpenI2c,
        WaitSite::WakeOpenI2c => S::WakeOpenI2c,
        WaitSite::ColdI2cConfiguration => S::ColdI2cConfiguration,
        WaitSite::WakeI2cConfiguration => S::WakeI2cConfiguration,
        WaitSite::WakeI2cStageTwo => S::WakeI2cStageTwo,
        WaitSite::WakeMasterReset => S::WakeMasterReset,
        WaitSite::WakeTxCap => S::WakeTxCap,
        WaitSite::ColdRcCalibration => S::ColdRcCalibration,
        WaitSite::ColdChargePump => S::ColdChargePump,
        WaitSite::BasebandTemperatureFirst => S::BasebandTemperatureFirst,
        WaitSite::BasebandTemperatureSecond => S::BasebandTemperatureSecond,
        WaitSite::RegistrationTemperature => S::RegistrationTemperature,
        WaitSite::ChannelTemperature => S::ChannelTemperature,
        WaitSite::ChannelFrequency => S::ChannelFrequency,
        WaitSite::ChannelTxCap => S::ChannelTxCap,
        WaitSite::TrackingTemperature => S::TrackingTemperature,
        WaitSite::TxIqTemperature => S::TxIqTemperature,
        WaitSite::CloseTemperature => S::CloseTemperature,
        WaitSite::CloseI2c => S::CloseI2c,
        WaitSite::TrackingRfpll => S::TrackingRfpll,
        WaitSite::WakeFrequencyReady => S::WakeFrequencyReady,
        WaitSite::BluetoothTxDcOffset => S::BluetoothTxDcOffset,
        WaitSite::BluetoothTxDcPowerDetector => S::BluetoothTxDcPowerDetector,
        WaitSite::BluetoothTxDcPowerDetectorSearch => S::BluetoothTxDcPowerDetectorSearch,
        WaitSite::BluetoothTxPowerConversion => S::BluetoothTxPowerConversion,
        WaitSite::RxIqLoopback => S::RxIqLoopback,
        WaitSite::BluetoothTxPowerFrequency => S::BluetoothTxPowerFrequency,
        WaitSite::RegistrationMasterReset => S::RegistrationMasterReset,
        WaitSite::RegistrationFinalI2c => S::RegistrationFinalI2c,
    }
}

/// A future, pinned where its caller made it, driven to its end in this
/// frame: its output and the polls it took.
pub(crate) async fn counted<F: core::future::Future>(
    mut future: core::pin::Pin<&mut F>,
) -> (F::Output, u32) {
    let mut polls = 0u32;
    let output = core::future::poll_fn(|context| {
        polls = polls.saturating_add(1);
        poll_apart(future.as_mut(), context)
    })
    .await;
    (output, polls)
}

/// The power, clock and reset words written into `readings`, emptied
/// first: a power turn's and a wake's, in the place they are kept.
fn words_into(readings: &mut PowerReadings, observed: (RadioPowerWords, ModemBus<'_>), sar: u32) {
    readings.clear();
    power(readings, observed, sar);
}

fn signed(readings: &mut Readings, item: Item, values: impl IntoIterator<Item = i32>) {
    for (index, value) in values.into_iter().enumerate() {
        push(readings, item, index, Value::Signed(value));
    }
}

fn words(readings: &mut Readings, item: Item, values: impl IntoIterator<Item = u32>) {
    for (index, value) in values.into_iter().enumerate() {
        push(readings, item, index, Value::Word(value));
    }
}

/// The calibration results, field by field, arrays flattened in order.
fn calibration_readings(readings: &mut Readings, snapshot: &PhyCalibrationSnapshot) {
    let common = &snapshot.common;
    signed(
        readings,
        Item::CalibrationTemperature,
        [i32::from(common.temperature.celsius())],
    );
    signed(
        readings,
        Item::CalibrationRfpllReferenceTemperature,
        [i32::from(common.rfpll_reference_temperature.celsius())],
    );
    signed(
        readings,
        Item::CalibrationRxReferenceTemperature,
        [i32::from(common.rxcal_reference_temperature.celsius())],
    );
    signed(
        readings,
        Item::CalibrationTxReferenceTemperature,
        [i32::from(common.txcal_reference_temperature.celsius())],
    );
    signed(
        readings,
        Item::CalibrationPowerReferenceTemperature,
        [i32::from(common.power_reference_temperature.celsius())],
    );
    words(
        readings,
        Item::CalibrationSensorIndex,
        [u32::from(common.sensor_range.index())],
    );
    words(
        readings,
        Item::CalibrationRcResult,
        [u32::from(common.rc_result.get())],
    );
    words(
        readings,
        Item::CalibrationFilterDcap,
        common.filter_dcap.codes().map(u32::from),
    );
    words(
        readings,
        Item::CalibrationDcode,
        common.dcode.codes().map(u32::from),
    );
    words(
        readings,
        Item::CalibrationI2cFrequencyParameter,
        [u32::from(common.charge_pump.get())],
    );
    words(
        readings,
        Item::CalibrationXtalDuty,
        common.xtal_duty.bytes().map(u32::from),
    );
    let wifi = &snapshot.wifi;
    words(
        readings,
        Item::WifiRxSaturation,
        [u32::from(matches!(
            wifi.rx_saturation,
            oer_soc_espressif_esp32s31_drivers_radio_phy::RxSaturation::Detected
        ))],
    );
    words(
        readings,
        Item::WifiTxDco,
        wifi.tx_dco
            .iter()
            .flat_map(|points| points.codes())
            .map(|code| u32::from(code.get())),
    );
    signed(
        readings,
        Item::WifiTxReferenceCodes,
        wifi.tx_reference_codes.signed().map(i32::from),
    );
    words(
        readings,
        Item::WifiTxCapacitance,
        wifi.tx_capacitance.codes().map(u32::from),
    );
    signed(
        readings,
        Item::WifiTxPowerCurve,
        wifi.tx_power_curve
            .points()
            .map(|point| i32::from(point.get())),
    );
    signed(
        readings,
        Item::WifiTxPowerCorrections,
        wifi.tx_power_corrections
            .points()
            .map(|point| i32::from(point.get())),
    );
    signed(
        readings,
        Item::WifiTxPowerAdjustment,
        [i32::from(wifi.tx_power_adjustment.get())],
    );
    words(
        readings,
        Item::WifiCalibratedAttenuation,
        [u32::from(
            wifi.calibrated_attenuation.quarters().cast_unsigned(),
        )],
    );
    words(
        readings,
        Item::WifiTxIqConfig,
        [u32::from(wifi.tx_iq_config.word())],
    );
    words(
        readings,
        Item::WifiTxIqCoefficient,
        [u32::from(wifi.tx_iq_coefficient.word())],
    );
    words(
        readings,
        Item::WifiRxIqCoefficient,
        [u32::from(wifi.rx_iq_coefficient.word())],
    );
    words(
        readings,
        Item::WifiExternalDcode,
        wifi.external_dcode
            .map_or([0; 2], DcodePair::codes)
            .map(u32::from),
    );
    signed(
        readings,
        Item::WifiCalibrationTemperature,
        [i32::from(wifi.calibration_temperature.celsius())],
    );
    words(
        readings,
        Item::WifiCalibrationChannel,
        [u32::from(wifi.calibration_channel.number())],
    );
    words(
        readings,
        Item::WifiIndexDc,
        wifi.wifi_index_dc
            .iter()
            .flat_map(|pair| pair.codes())
            .map(|code| u32::from(code.get())),
    );
    words(
        readings,
        Item::WifiFineDc,
        wifi.wifi_fine_dc
            .iter()
            .flat_map(|pair| pair.codes())
            .map(|code| u32::from(code.get())),
    );
    words(
        readings,
        Item::WifiSharedIndexDc,
        wifi.shared_index_dc
            .iter()
            .flat_map(|pair| pair.codes())
            .map(|code| u32::from(code.get())),
    );
}

/// The snapshot after the bring-up: the cold snapshot's power words again, the
/// temperature code, the RF PLL's frequency block and the PHY's calibration
/// results the registered state holds now, the frequency block read over the
/// PHY's registers, which open RF lends: with RF in another state neither is
/// readable. Written into `readings`, the place
/// it lies in for the registration's life, emptied first: a level task's
/// future does not carry a snapshot built and moved.
pub(crate) fn up(
    readings: &mut Readings,
    reset_cause: u32,
    phy: &mut Phy<'_, '_, '_>,
    sensor: &Powered<'_, SensorSupply>,
    temperature: Code,
) {
    readings.clear();
    cause_and_power(
        readings,
        reset_cause,
        phy.observe_power(),
        sensor.supply().observe_power_word(),
    );
    let (calibration, frequency) = match phy.rf() {
        Rf::Open(mut open) => (
            Some(open.calibration_snapshot()),
            Some(
                oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(
                    &mut open.hardware(),
                )
                .observe(),
            ),
        ),
        Rf::Closed(_) | Rf::Out => (None, None),
    };
    push(
        readings,
        Item::TemperatureCode,
        0,
        Value::Word(u32::from(temperature.get())),
    );
    match frequency {
        Some(observed) => {
            let control = observed.control;
            words(
                readings,
                Item::RfpllControl,
                [
                    u32::from(control.channel_index()),
                    control.memory_address_low().get(),
                    u32::from(control.memory_address_high()),
                    u32::from(control.channel_switch_pulse()),
                    u32::from(control.memory_write_pulse()),
                    u32::from(control.bit_21_opaque()),
                    u32::from(control.bits_22_29_opaque()),
                    u32::from(control.bit_30_opaque()),
                    control.hardware_frequency_disable().bits().get(),
                ],
            );
            push(
                readings,
                Item::RfpllParameter,
                0,
                Value::Word(observed.parameter_image),
            );
            push(readings, Item::RfpllResult, 0, Value::Word(observed.result));
            push(
                readings,
                Item::RfpllReady,
                0,
                Value::Word(u32::from(observed.ready)),
            );
        }
        None => {
            for item in [
                Item::RfpllControl,
                Item::RfpllParameter,
                Item::RfpllResult,
                Item::RfpllReady,
            ] {
                push(readings, item, 0, Value::Unreadable);
            }
        }
    }
    if let Some(snapshot) = calibration {
        calibration_readings(readings, &snapshot);
    }
}

/// The receiver's power and clock words at its points: the words at each
/// point the run has reached.
#[derive(Default)]
///
/// Each point's words are written into its field where they are read
/// ([`power_words_into`]), never carried by value.
pub(crate) struct PowerRecord {
    pub(crate) woken: Option<PowerReadings>,
    pub(crate) last_down: Option<PowerReadings>,
    pub(crate) last_up: Option<PowerReadings>,
}

impl PowerRecord {
    /// The words kept at `which`, when the run has reached it.
    pub(crate) fn at<'a>(
        &'a self,
        powered: Option<&'a PowerReadings>,
        which: service::PowerPoint,
    ) -> Option<&'a PowerReadings> {
        match which {
            service::PowerPoint::BroughtPowered => powered,
            service::PowerPoint::Woken => self.woken.as_ref(),
            service::PowerPoint::LastDown => self.last_down.as_ref(),
            service::PowerPoint::LastUp => self.last_up.as_ref(),
            // The worker's, between two registrations.
            service::PowerPoint::TakenDown => None,
        }
    }
}

/// The radio's power and clock words as they are, written into `slot`: the readings where they
/// lie there.
pub(crate) fn power_words_into<'s>(
    slot: &'s mut Option<PowerReadings>,
    observed: (RadioPowerWords, ModemBus<'_>),
    sar: u32,
) -> &'s mut PowerReadings {
    let readings = slot.insert(PowerReadings::new());
    words_into(readings, observed, sar);
    readings
}

/// The power words after a take-down. The last release leaves the modem's
/// register bus clock off, so the modem's words read
/// unreadable: the probe opens the clock for one more reading by its own
/// claim of the word, closes it again, and takes from that reading only the
/// words the first could not read. Every other word is the first reading's,
/// the bus clock's own among them.
///
/// Written into `slot`, the worker's place for them, in this function's
/// own frame.
#[inline(never)]
pub(crate) fn taken_down_words_into(
    slot: &mut Option<PowerReadings>,
    place: &Place<'_, '_>,
    sar: u32,
) {
    let words = power_words_into(slot, place.observe_power(), sar);
    if words
        .iter()
        .all(|reading| reading.value != service::Value::Unreadable)
    {
        return;
    }
    let mut bus = modem_bus_clock();
    bus.modify_modem_ctrl0(|w| {
        w.set_reg_modem_clk_en(
            oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::modem_ctrl0::RegModemClkEn::Enabled,
        );
    });
    let mut opened = PowerReadings::new();
    words_into(&mut opened, place.observe_power(), sar);
    bus.modify_modem_ctrl0(|w| {
        w.set_reg_modem_clk_en(
            oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::modem_ctrl0::RegModemClkEn::Disabled,
        );
    });
    for reading in words.iter_mut() {
        if reading.value == service::Value::Unreadable
            && let Some(found) = opened
                .iter()
                .find(|other| other.item == reading.item && other.index == reading.index)
        {
            reading.value = found.value;
        }
    }
}

/// The modem's register bus clock word, `HP_SYS_CLKRST.MODEM_CTRL0`, taken
/// by the probe to read the modem's words after a take-down, and the
/// written-back fields at rest (`crate::restore`, which reads
/// `MODEM_CONF` through it first): a probe's means, outside every owner's
/// contract.
pub(crate) fn modem_bus_clock() -> oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::HpSysClkrstRadio {
    #[expect(
        unsafe_code,
        reason = "the probe opens the modem's bus clock behind the HAL to read the modem's words at rest"
    )]
    #[expect(
        clippy::disallowed_methods,
        reason = "the probe opens the modem's bus clock behind the HAL to read the modem's words at rest"
    )]
    // SAFETY: the word is the radio domain's (the modem clock accounting's
    // power state). The probe writes the bus clock's field on this one task
    // while no registration is alive (after a take-down; at the boot's
    // point, before a registration and after a take-down for the restore
    // slot's fields), so no other code runs on the word; it closes the
    // clock again at once and lets the block go. The block is
    // a volatile access at a fixed address with no reference to memory.
    unsafe {
        oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::HpSysClkrstRadio::new(
            oer_portable_machine_mmio::assume_owned::<
                oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::HpSysClkrstRadioClaim,
            >(),
        )
    }
}

/// The record of the domain's last take-down, for the host.
pub(crate) fn record_of(
    record: oer_soc_espressif_esp32s31_drivers_radio_phy::PhyTakeDown,
) -> service::TakeDownRecord {
    use oer_soc_espressif_esp32s31_drivers_radio_phy::Written;
    let written = |written: Written| match written {
        Written::Made => service::Written::Made,
        Written::Missed => service::Written::Missed,
    };
    service::TakeDownRecord {
        close_control: written(record.close_control),
    }
}

/// One conversion of the power detector, counted into `conversions`.
pub(crate) fn converted(
    conversions: &mut service::Conversions,
    elapsed: PollSpan,
    observations: u32,
    ready: Seen,
) {
    // The record's cell is a halfword, held at its greatest.
    let observations = u16::try_from(observations).unwrap_or(u16::MAX);
    conversions.most_observations = conversions.most_observations.max(observations);
    if ready == Seen::NotReady {
        conversions.not_ready = conversions.not_ready.saturating_add(1);
        return;
    }
    let elapsed = elapsed.record_micros();
    if conversions.ready == 0 {
        conversions.earliest_micros = elapsed;
        conversions.latest_micros = elapsed;
    } else {
        conversions.earliest_micros = conversions.earliest_micros.min(elapsed);
        conversions.latest_micros = conversions.latest_micros.max(elapsed);
    }
    conversions.ready = conversions.ready.saturating_add(1);
}
