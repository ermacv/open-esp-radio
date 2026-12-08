//! What both images of the radio pair answer besides their own steps: the
//! boot's two snapshots in pages and the receive path's counters
//! (`oer-hil-services-radio-pair`'s `Radio` endpoints).

use oer_chips_esp32s31_hal::{
    radio::ieee80211::dma::receive::{NextAt, Standing},
    radio::phy::power_words::RadioPowerWords,
    system::owner::RadioAccess,
};
use oer_chips_esp32s31_radio_phy::PhyCalibrationSnapshot;
use oer_hil_services_radio_pair as service;
use oer_portable_bounded::bits::U32;
use service::{Item, PAGE_READINGS, Reading, Refusal, SnapshotPage, Value};

use crate::radio::RfOpen;
use oer_chips_esp32s31_hal::peripherals::usb_serial_jtag::UsbReceived;
use oer_chips_esp32s31_hal::power::ChipClockWords;
use oer_chips_esp32s31_hal::radio::phy::power_words::ModemBus;

/// The most readings a snapshot holds: the bring-up's registers, the
/// temperature code, the RF PLL's four words and every calibration result.
pub(crate) const READINGS: usize = 224;

/// A snapshot's readings, in the order the host prints them.
pub(crate) type Readings = heapless::Vec<Reading, READINGS>;

/// The most power, clock and reset words one reading of them holds.
pub(crate) const POWER_READINGS: usize = 32;

/// The power, clock and reset words of one point.
pub(crate) type PowerReadings = heapless::Vec<Reading, POWER_READINGS>;

/// Page `page` of `readings`, or the refusal of a page past the last.
pub(crate) fn page(readings: &[Reading], page: u8) -> SnapshotPage {
    page_with(readings, &[], page)
}

/// Page `page` of `readings` followed by `then`, or the refusal of a page
/// past the last: the two read as one list, neither copied whole.
pub(crate) fn page_with(readings: &[Reading], then: &[Reading], page: u8) -> SnapshotPage {
    let length = readings.len().saturating_add(then.len());
    let pages = length / PAGE_READINGS + usize::from(!length.is_multiple_of(PAGE_READINGS));
    let start = usize::from(page).saturating_mul(PAGE_READINGS);
    if start > length || usize::from(page) >= pages.max(1) {
        return SnapshotPage::Refused(Refusal::NoSuchPage);
    }
    // The page's part of each list: past the first list, its rest is empty
    // and the second starts that far into its own.
    let first = readings.get(start..).unwrap_or_default();
    let second = then
        .get(start.saturating_sub(readings.len())..)
        .unwrap_or_default();
    SnapshotPage::Readings {
        page,
        pages: u8::try_from(pages.max(1)).unwrap_or(u8::MAX),
        readings: first
            .iter()
            .chain(second)
            .take(PAGE_READINGS)
            .copied()
            .collect(),
    }
}

/// The snapshot before the bring-up: the reset cause, the radio's and the
/// platform clocks' power, clock and reset words as the previous run left
/// them, and the console's words as received.
pub(crate) fn cold(
    reset_cause: u32,
    observed: (RadioPowerWords, ModemBus<'_>),
    agc_disable: Value,
    platform: ChipClockWords,
    console: UsbReceived,
    debugger: Attached,
) -> Readings {
    let mut readings = cause_and_power(reset_cause, observed, platform);
    // Before the first registration: the AGC's disable gate as the boot
    // left it, beside the reset's cause.
    push(&mut readings, Item::AgcDisableGate, 0, agc_disable);
    push(
        &mut readings,
        Item::DebuggerAttached,
        0,
        Value::Word(match debugger {
            Attached::Yes => 1,
            Attached::No => 0,
        }),
    );
    // The console's words as the bootloader handed them over: nothing of
    // ours writes them before (`HW_S31_CONSOLE_WORDS_AS_RECEIVED_20261129`).
    for (item, word) in [
        (Item::UsbSerialJtagConf0, console.pads.record_word()),
        (
            Item::HpSysClkrstUsbDeviceCtrl0,
            console.bus_clock.record_word(),
        ),
        (
            Item::CnntSysHpUsbDeviceCtrl,
            console.phy_clock_reset.record_word(),
        ),
    ] {
        push(&mut readings, item, 0, Value::Word(word));
    }
    readings
}

/// The AGC's disable gate (`AGC_ANTENNA_CONTROL` bit 29) as `radio` reads
/// it behind the open modem register bus of `bus`; unreadable when it is
/// closed.
pub(crate) fn agc_disable(
    radio: &oer_chips_esp32s31_hal::system::root::RadioHardware,
    bus: &ModemBus<'_>,
) -> Value {
    match bus {
        ModemBus::Open { proof, .. } => Value::Word(u32::from(
            radio.observe_agc_antenna_control(proof).bit_29_opaque(),
        )),
        ModemBus::Closed => Value::Unreadable,
    }
}

/// Whether a debugger is attached to a hart, as the executor's idle reads
/// it.
#[derive(Clone, Copy)]
pub(crate) enum Attached {
    Yes,
    No,
}

/// The boot hart's (hart 0's) debugger bit, as the executor's idle reads it before it waits
/// for an interrupt (`ASSIST_DEBUG` `DEBUG_MODULE_ACTIVE`).
pub(crate) fn debugger_attached() -> Attached {
    use oer_chips_family_platform_port::ExecutorPlatform as _;
    if oer_chips_esp32s31_hal::system::platform::Port::debugger_connected(
        oer_chips_family_platform_port::BOOT_HART,
    ) {
        Attached::Yes
    } else {
        Attached::No
    }
}

/// The reset cause and the power, clock and reset words: the head of the
/// cold snapshot and of the snapshot after the bring-up.
fn cause_and_power(
    reset_cause: u32,
    observed: (RadioPowerWords, ModemBus<'_>),
    platform: ChipClockWords,
) -> Readings {
    let mut readings = Readings::new();
    push(&mut readings, Item::ResetCause, 0, Value::Word(reset_cause));
    power(&mut readings, observed, platform);
    readings
}

/// The power, clock and reset words alone, as [`cold`] reads them: a
/// power turn's and a wake's.
pub(crate) fn power_words(
    observed: (RadioPowerWords, ModemBus<'_>),
    platform: ChipClockWords,
) -> PowerReadings {
    let mut readings = PowerReadings::new();
    power(&mut readings, observed, platform);
    readings
}

/// The radio's power, clock and reset words ([`crate::radio::Radio::observe_power`]) and
/// the platform clocks' ([`Radio::observe_platform_clocks`]): a modem
/// block's word unreadable while its register bus is closed.
fn power<const N: usize>(
    readings: &mut heapless::Vec<Reading, N>,
    observed: (RadioPowerWords, ModemBus<'_>),
    platform: ChipClockWords,
) {
    let (words, bus) = observed;
    let pll = Value::Word(platform.hp_sys_clkrst_ref_160m_ctrl0);
    let lpcon = platform
        .modem_lpcon_clk_conf
        .map_or(Value::Unreadable, Value::Word);
    push(readings, Item::HpSysClkrstRef160mCtrl0, 0, pll);
    push(readings, Item::ModemLpconClkConf, 0, lpcon);
    for (item, word) in [
        (Item::PmuHpActiveIcgModem, words.pmu_hp_active_icg_modem),
        (Item::PmuHpActiveHpCkPower, words.pmu_hp_active_hp_ck_power),
        (Item::PmuRfPwc, words.pmu_rf_pwc),
        (Item::PmuAnaPeriPwrCtrl, words.pmu_ana_peri_pwr_ctrl),
        (Item::HpSysClkrstModemCtrl0, words.hp_sys_clkrst_modem_ctrl0),
        (Item::HpSysClkrstModemConf, words.hp_sys_clkrst_modem_conf),
    ] {
        push(readings, item, 0, Value::Word(word));
    }
    let modem = match bus {
        ModemBus::Open { words, .. } => Some(words),
        ModemBus::Closed => None,
    };
    for (item, word) in [
        (Item::ModemSysconClkConf, modem.map(|m| m.syscon_clk_conf)),
        (Item::ModemSysconClkConf1, modem.map(|m| m.syscon_clk_conf1)),
        (
            Item::ModemSysconClkConfPowerSt,
            modem.map(|m| m.syscon_clk_conf_power_st),
        ),
        (
            Item::ModemSysconModemRstConf,
            modem.map(|m| m.syscon_modem_rst_conf),
        ),
        (
            Item::ModemSysconWifiBbCfg,
            modem.map(|m| m.syscon_wifi_bb_cfg),
        ),
        (
            Item::ModemLpconLpTimerConf,
            modem.map(|m| m.lpcon_lp_timer_conf),
        ),
        (
            Item::ModemLpconCoexLpClkConf,
            modem.map(|m| m.lpcon_coex_lp_clk_conf),
        ),
        (
            Item::ModemLpconWifiLpClkConf,
            modem.map(|m| m.lpcon_wifi_lp_clk_conf),
        ),
        (
            Item::ModemLpconModem32kClkConf,
            modem.map(|m| m.lpcon_modem_32k_clk_conf),
        ),
        (
            Item::ModemLpconClkConfPowerSt,
            modem.map(|m| m.lpcon_clk_conf_power_st),
        ),
        (Item::ModemLpconTickConf, modem.map(|m| m.lpcon_tick_conf)),
    ] {
        push(
            readings,
            item,
            0,
            word.map_or(Value::Unreadable, Value::Word),
        );
    }
}

/// The snapshot after the bring-up: the cold snapshot's power words again, the
/// temperature code, the RF PLL's frequency block and the PHY's calibration
/// results the registered state holds now, the first two read over the
/// PHY's registers lent from `radio`.
pub(crate) fn up(reset_cause: u32, open: &mut RfOpen<'_, '_>) -> Readings {
    let calibration = Some(open.calibration_snapshot());
    let mut readings = {
        let radio = open.radio();
        let observed = radio.observe_power();
        let platform = radio.observe_platform_clocks(&observed.1);
        cause_and_power(reset_cause, observed, platform)
    };
    let (temperature, frequency) = {
        let mut hardware = open.hardware();
        (
            oer_chips_esp32s31_hal::radio::phy::temperature::read_code(&hardware),
            oer_chips_esp32s31_hal::radio::phy::frequency::observe(&mut hardware),
        )
    };
    push(
        &mut readings,
        Item::TemperatureCode,
        0,
        Value::Word(u32::from(temperature)),
    );
    match frequency {
        Some(observed) => {
            push(
                &mut readings,
                Item::RfpllControl,
                0,
                Value::Word(observed.control_image),
            );
            push(
                &mut readings,
                Item::RfpllParameter,
                0,
                Value::Word(observed.parameter_image),
            );
            push(
                &mut readings,
                Item::RfpllResult,
                0,
                Value::Word(observed.result),
            );
            push(
                &mut readings,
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
                push(&mut readings, item, 0, Value::Unreadable);
            }
        }
    }
    if let Some(snapshot) = calibration {
        calibration_readings(&mut readings, &snapshot);
    }
    readings
}

fn push<const N: usize>(
    readings: &mut heapless::Vec<Reading, N>,
    item: Item,
    index: usize,
    value: Value,
) {
    let _full = readings.push(Reading {
        item,
        index: u8::try_from(index).unwrap_or(u8::MAX),
        value,
    });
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
        [i32::from(common.temperature)],
    );
    signed(
        readings,
        Item::CalibrationRfpllReferenceTemperature,
        [i32::from(common.rfpll_reference_temperature)],
    );
    signed(
        readings,
        Item::CalibrationRxReferenceTemperature,
        [i32::from(common.rxcal_reference_temperature)],
    );
    signed(
        readings,
        Item::CalibrationTxReferenceTemperature,
        [i32::from(common.txcal_reference_temperature)],
    );
    signed(
        readings,
        Item::CalibrationPowerReferenceTemperature,
        [i32::from(common.power_reference_temperature)],
    );
    words(
        readings,
        Item::CalibrationSensorIndex,
        [u32::from(common.sensor_index)],
    );
    words(
        readings,
        Item::CalibrationRcResult,
        [u32::from(common.rc_result)],
    );
    words(
        readings,
        Item::CalibrationFilterDcap,
        common.filter_dcap.map(u32::from),
    );
    words(
        readings,
        Item::CalibrationDcode,
        common.dcode.map(u32::from),
    );
    words(
        readings,
        Item::CalibrationI2cFrequencyParameter,
        [u32::from(common.i2c_frequency_parameter)],
    );
    words(
        readings,
        Item::CalibrationXtalDuty,
        common.xtal_duty.map(u32::from),
    );
    let wifi = &snapshot.wifi;
    words(
        readings,
        Item::WifiRxSaturation,
        [u32::from(matches!(
            wifi.rx_saturation,
            oer_chips_esp32s31_radio_phy::RxSaturation::Detected
        ))],
    );
    words(
        readings,
        Item::WifiTxDco,
        wifi.tx_dco.iter().flatten().copied().map(u32::from),
    );
    signed(
        readings,
        Item::WifiTxReferenceCodes,
        wifi.tx_reference_codes.map(i32::from),
    );
    words(
        readings,
        Item::WifiTxCapacitance,
        wifi.tx_capacitance.map(u32::from),
    );
    signed(
        readings,
        Item::WifiTxPowerCurve,
        wifi.tx_power_curve.map(i32::from),
    );
    signed(
        readings,
        Item::WifiTxPowerCorrections,
        wifi.tx_power_corrections.map(i32::from),
    );
    signed(
        readings,
        Item::WifiTxPowerAdjustment,
        [i32::from(wifi.tx_power_adjustment)],
    );
    words(
        readings,
        Item::WifiCalibratedAttenuation,
        [u32::from(wifi.calibrated_attenuation)],
    );
    words(
        readings,
        Item::WifiTxIqConfig,
        [u32::from(wifi.tx_iq_config)],
    );
    words(
        readings,
        Item::WifiTxIqCoefficient,
        [u32::from(wifi.tx_iq_coefficient)],
    );
    words(
        readings,
        Item::WifiRxIqCoefficient,
        [u32::from(wifi.rx_iq_coefficient)],
    );
    words(
        readings,
        Item::WifiExternalDcode,
        wifi.external_dcode.map(u32::from),
    );
    signed(
        readings,
        Item::WifiCalibrationTemperature,
        [i32::from(wifi.calibration_temperature)],
    );
    words(
        readings,
        Item::WifiCalibrationChannel,
        [u32::from(wifi.calibration_channel)],
    );
    words(
        readings,
        Item::WifiIndexDc,
        wifi.wifi_index_dc.iter().flatten().copied().map(u32::from),
    );
    words(
        readings,
        Item::WifiFineDc,
        wifi.wifi_fine_dc.iter().flatten().copied().map(u32::from),
    );
    words(
        readings,
        Item::WifiSharedIndexDc,
        wifi.shared_index_dc
            .iter()
            .flatten()
            .copied()
            .map(u32::from),
    );
}

/// The receive path's counters now: the MAC's, as the hardware holds them,
/// and the ring's walker and descriptors.
pub(crate) fn counters(
    access: &RadioAccess,
    ring: Option<service::RingState>,
) -> service::Counters {
    let statistics = access.receive_statistics_snapshot();
    let primary = statistics.primary;
    let decode = statistics.decode_errors;
    let hang = statistics.hang;
    service::Counters::Counted {
        mac: service::MacCounters {
            mpdu: primary.mpdu_count,
            fcs_error: primary.fcs_error,
            abort: primary.abort,
            abort_fcs_pass: primary.abort_fcs_pass,
            power_drop_error: primary.power_drop_error,
            signal_field: primary.signal_field,
            end: primary.end,
            data_success: primary.data_success,
            other_unicast: primary.other_unicast,
            buffer_full: primary.buffer_full,
            fifo_overflow: primary.fifo_overflow,
            last_unmatched_error: primary.last_unmatched_error,
            ack_interrupt: primary.ack_interrupt,
        },
        decode: service::DecodeCounters {
            brx_agc: decode.brx_agc,
            brx: decode.brx,
            nrx: decode.nrx,
            nrx_abort: decode.nrx_abort,
            nrx_agc_exit: decode.nrx_agc_exit,
            nrx_baseband_off: decode.nrx_baseband_off,
            nrx_fdm_watchdog: decode.nrx_fdm_watchdog,
            nrx_restart: decode.nrx_restart,
            nrx_service: decode.nrx_service,
            nrx_tx_over: decode.nrx_tx_over,
            nrx_unsupported: decode.nrx_unsupported,
        },
        hang: service::HangCounters {
            rx: hang.rx,
            tx: hang.tx,
            rx_tx_hang: hang.rx_tx_hang,
            rx_tx_panic: hang.rx_tx_panic,
        },
        ring,
    }
}

/// The ring's state: where its walker stands and each descriptor's control
/// word, in the ring's order.
pub(crate) fn ring_state<const N: usize>(
    standing: Standing,
    controls: [u32; N],
    seats: [service::Seat; N],
) -> service::RingState {
    // `from_array` refuses at build a ring of more descriptors than the
    // service's state holds.
    service::RingState {
        standing: standing_of(standing),
        controls: heapless::Vec::from_array(controls),
        seats: heapless::Vec::from_array(seats),
    }
}

/// A seat's kind, at bit 0 of its word: the probe's own format between the
/// keeper's task and the probe's.
const OTHER: U32<2> = U32::constant::<0>();
const ARMED: U32<2> = U32::constant::<1>();
const DONE: U32<2> = U32::constant::<2>();

/// A seat as one word: its kind at bit 0, a done seat's length at bit 2.
pub(crate) fn seat_word(seat: service::Seat) -> u32 {
    match seat {
        service::Seat::Other => OTHER.place::<0>(0),
        service::Seat::Armed => ARMED.place::<0>(0),
        service::Seat::Done { length } => U32::<16>::from(length).place::<2>(DONE.place::<0>(0)),
    }
}

/// The seat a word of [`seat_word`] holds.
pub(crate) fn seat_of_word(word: u32) -> service::Seat {
    let kind = U32::<2>::field::<0>(word);
    if kind == DONE {
        // A sixteen-bit field holds a halfword: the conversion keeps it.
        match u16::try_from(U32::<16>::field::<2>(word).get()) {
            Ok(length) => service::Seat::Done { length },
            Err(_) => service::Seat::Other,
        }
    } else if kind == ARMED {
        service::Seat::Armed
    } else {
        service::Seat::Other
    }
}

/// A descriptor's control word as its fields read.
pub(crate) fn seat(
    control: oer_chips_esp32s31_hal::layouts::WifiRxDmaDescriptorControl,
) -> service::Seat {
    if control.rx_done() {
        service::Seat::Done {
            length: control.length(),
        }
    } else if control.owner() && control.length() == control.size() {
        service::Seat::Armed
    } else {
        service::Seat::Other
    }
}

/// The ring's standing in the service's words.
pub(crate) fn standing_of(standing: Standing) -> service::Standing {
    let index = |at: usize| u8::try_from(at).unwrap_or(u8::MAX);
    service::Standing {
        last: standing.last.map(index),
        next: match standing.next {
            NextAt::Zero => service::NextAt::Zero,
            NextAt::Ring(at) => service::NextAt::Ring(index(at)),
            NextAt::Elsewhere => service::NextAt::Elsewhere,
        },
        tail: index(standing.tail),
        tail_word: if standing.tail_done {
            service::TailWord::Completed
        } else {
            service::TailWord::Armed
        },
        cursor: if standing.unchanged {
            service::Cursor::Steady
        } else {
            service::Cursor::Moved
        },
    }
}
