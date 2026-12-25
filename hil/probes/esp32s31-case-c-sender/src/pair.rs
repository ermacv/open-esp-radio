//! What both images of the radio pair answer besides their own steps: the
//! boot's two snapshots in pages and the receive path's counters
//! (`oer-hil-services-radio-pair`'s `Radio` endpoints).

use oer_hil_services_radio_pair as service;
use oer_soc_espressif_esp32s31_hal::{
    radio::ieee80211::dma::receive::Standing, radio::phy::power_words::RadioPowerWords,
    system::owner::RadioAccess,
};
use oer_soc_espressif_family_radio_ieee80211_receive_list::Pointer;
use service::{Item, PAGE_READINGS, Reading, Refusal, SnapshotPage, Value};

use oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::UsbReceived;
use oer_soc_espressif_esp32s31_hal::power::ChipClockWords;
use oer_soc_espressif_esp32s31_hal::radio::phy::power_words::ModemBus;

/// The most readings a snapshot holds: the bring-up's registers, the
/// temperature code, the RF PLL's four words and every calibration result.
pub(crate) const READINGS: usize = 224;

/// A snapshot's readings, in the order the host prints them.
pub(crate) type Readings = heapless::Vec<Reading, READINGS>;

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

/// The snapshot before the bring-up into `readings`, which are empty: the
/// reset cause, the radio's and the platform clocks' power, clock and reset
/// words as the previous run left them, and the console's words as received.
pub(crate) fn cold(
    readings: &mut Readings,
    reset_cause: u32,
    observed: (RadioPowerWords, ModemBus<'_>),
    sar: u32,
    agc_disable: Value,
    platform: ChipClockWords,
    (console, debugger): (UsbReceived, Attached),
) {
    cause_and_power(readings, reset_cause, observed, sar, platform);
    // Before the first registration: the AGC's disable gate as the boot
    // left it, beside the reset's cause.
    push(readings, Item::AgcDisableGate, 0, agc_disable);
    push(
        readings,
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
        push(readings, item, 0, Value::Word(word));
    }
}

/// The AGC's disable gate (`AGC_ANTENNA_CONTROL` bit 29) as `radio` reads
/// it behind the open Wi-Fi baseband, itself behind the open modem register
/// bus of `bus`; unreadable when either is closed.
pub(crate) fn agc_disable(
    radio: &oer_soc_espressif_esp32s31_hal::system::root::RadioHardware,
    bus: &ModemBus<'_>,
) -> Value {
    match bus {
        ModemBus::Open { proof, .. } => match radio.observe_baseband(proof) {
            Ok(baseband) => Value::Word(u32::from(
                radio.observe_agc_antenna_control(&baseband).bit_29_opaque(),
            )),
            Err(_) => Value::Unreadable,
        },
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
    use oer_soc_espressif_family_contracts_platform::ExecutorPlatform as _;
    if oer_soc_espressif_esp32s31_hal::system::platform::Port::debugger_connected(
        oer_soc_espressif_family_contracts_platform::BOOT_HART,
    ) {
        Attached::Yes
    } else {
        Attached::No
    }
}

/// The reset cause and the power, clock and reset words: the head of the
/// cold snapshot and of the snapshot after the bring-up.
pub(crate) fn cause_and_power(
    readings: &mut Readings,
    reset_cause: u32,
    observed: (RadioPowerWords, ModemBus<'_>),
    sar: u32,
    platform: ChipClockWords,
) {
    push(readings, Item::ResetCause, 0, Value::Word(reset_cause));
    power(readings, observed, sar, platform);
}

/// The radio's power, clock and reset words ([`crate::radio::Radio::observe_power`]),
/// the temperature sensor's SAR power and reset word `sar` as its owner
/// observes it, and the platform clocks' ([`Radio::observe_platform_clocks`]):
/// a modem block's word unreadable while its register bus is closed.
pub(crate) fn power<const N: usize>(
    readings: &mut heapless::Vec<Reading, N>,
    observed: (RadioPowerWords, ModemBus<'_>),
    sar: u32,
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
        (Item::PmuAnaPeriPwrCtrl, sar),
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

pub(crate) fn push<const N: usize>(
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
            rts_interrupt: primary.rts_interrupt,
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
    standing: Standing<N>,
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

/// A descriptor's control word as its fields read.
pub(crate) fn seat(
    control: oer_soc_espressif_esp32s31_hal::layouts::WifiRxDmaDescriptorControl,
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
pub(crate) fn standing_of<const N: usize>(standing: Standing<N>) -> service::Standing {
    let index = |at: usize| u8::try_from(at).unwrap_or(u8::MAX);
    let pointer = |at| match at {
        Pointer::Zero => service::PointsAt::Zero,
        Pointer::At(at) => service::PointsAt::Ring(index(at.get())),
        Pointer::Elsewhere(stray) => service::PointsAt::Elsewhere { low: stray.low() },
    };
    service::Standing {
        last: pointer(standing.cursor.last),
        next: pointer(standing.cursor.next),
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

/// MEASURE: the word at `address`, as the hardware holds it.
pub(crate) fn at(address: usize) -> u32 {
    #[expect(unsafe_code, reason = "MEASURE: a word read whole")]
    // SAFETY: a word of `WIFI_MAC` or the MAC's local time, whose clocks are on while the run is
    // up; the read changes nothing.
    unsafe {
        core::ptr::with_exposed_provenance::<u32>(address).read_volatile()
    }
}

/// MEASURE: the host's words written, then read.
pub(crate) fn words(request: &service::Words) -> service::WordsAre {
    let known = |offset: u16| offset < 0x2000 && offset.is_multiple_of(4);
    if !request.writes.iter().all(|(offset, _)| known(*offset))
        || !request.reads.iter().all(|offset| known(*offset))
    {
        return service::WordsAre::NoSuchWord;
    }
    for (offset, value) in &request.writes {
        #[expect(unsafe_code, reason = "MEASURE: a word that the host names")]
        // SAFETY: a word of `WIFI_MAC`, whose clock is on while the run is up; the radio level's one
        // task alone calls this.
        unsafe {
            core::ptr::with_exposed_provenance_mut::<u32>(0x2010_4000 + usize::from(*offset))
                .write_volatile(*value);
        }
    }
    let mut read = heapless::Vec::new();
    for offset in &request.reads {
        // As many words fit as offsets.
        let _fits = read.push(at(0x2010_4000 + usize::from(*offset)));
    }
    service::WordsAre::Read(read)
}
