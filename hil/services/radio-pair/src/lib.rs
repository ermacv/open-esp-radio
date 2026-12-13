#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
//! The HIL radio pair's services: two boards of one chip, a sender and a
//! receiver, driven step by step by the host's program.
//!
//! Both images serve [`Radio`]'s endpoints: the bring-up, the stop, the
//! boot's two snapshots and the receive path's counters. The sender
//! (`esp32s31-case-c-sender`) adds its own (target, round, single); the
//! receiver (`esp32s31-rx-ring`) adds its own (expect, window,
//! stall, turn). No endpoint waits for the host: each answers what its
//! hardware did, a wait inside a handler bounded by its hardware's source
//! or by the duration the request names.
//!
//! The messages are shared by the images, which answer them, and the host
//! program, which sends them and decides.

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// The most readings a snapshot page holds.
pub const PAGE_READINGS: usize = 40;
/// The most descriptors a ring's state reports: the receiver's largest
/// ring, the decided geometry's 32 (`buffers-1664`).
pub const RING_DESCRIPTORS: usize = 32;
/// Case C's cases (`case_c::CASES`).
pub const CASES: usize = 6;
/// A case's ends by the frame before it: each case or none.
pub const BEFORE: usize = CASES + 1;

oer_protocols_hil_protocol::messages! {
    endpoint SnapshotCold = "radio-pair/snapshot-cold" => SnapshotPage;
    endpoint SnapshotUp = "radio-pair/snapshot-up" => SnapshotPage;
    topic SnapshotPage = "radio-pair/snapshot-page";
    endpoint BringUp = "radio-pair/bring-up" => BroughtUp;
    topic BroughtUp = "radio-pair/brought-up";
    endpoint RegistrationWaits = "radio-pair/registration-waits" => Waits;
    topic Waits = "radio-pair/waits";
    endpoint ReceiveCounters = "radio-pair/receive-counters" => Counters;
    topic Counters = "radio-pair/counters";
    endpoint Stop = "radio-pair/stop" => Stopped;
    topic Stopped = "radio-pair/stopped";
    endpoint Target = "radio-pair/target" => Targeted;
    topic Targeted = "radio-pair/targeted";
    endpoint Round = "radio-pair/round" => Sent;
    topic Sent = "radio-pair/sent";
    endpoint Single = "radio-pair/single" => SentOne;
    topic SentOne = "radio-pair/sent-one";
    endpoint Expect = "radio-pair/expect" => Expecting;
    topic Expecting = "radio-pair/expecting";
    endpoint Window = "radio-pair/window" => Windowed;
    topic Windowed = "radio-pair/windowed";
    endpoint Stall = "radio-pair/stall" => Stood;
    topic Stood = "radio-pair/stood";
    endpoint Turn = "radio-pair/turn" => Turned;
    topic Turned = "radio-pair/turned";
    endpoint Burst = "radio-pair/burst" => Bursted;
    topic Bursted = "radio-pair/bursted";
    endpoint HandOver = "radio-pair/hand-over" => HandedOver;
    topic HandedOver = "radio-pair/handed-over";
    endpoint PowerWords = "radio-pair/power-words" => SnapshotPage;
    endpoint TakeDown = "radio-pair/take-down" => TakenDown;
    topic TakenDown = "radio-pair/taken-down";
    endpoint WarmReset = "radio-pair/warm-reset" => Resetting;
    topic Resetting = "radio-pair/resetting";
    endpoint LevelWait = "radio-pair/level-wait" => LevelWaited;
    topic LevelWaited = "radio-pair/level-waited";
    endpoint LevelRestart = "radio-pair/level-restart" => LevelRestarted;
    topic LevelRestarted = "radio-pair/level-restarted";
    endpoint RestoreFields = "radio-pair/restore-fields" => RestoreTable;
    topic RestoreTable = "radio-pair/restore-table";
    endpoint LastPass = "radio-pair/last-pass" => LastPassed;
    endpoint BringUpTracked = "radio-pair/bring-up-tracked" => TrackedUp;
    endpoint PbusLoop = "radio-pair/pbus-loop" => PbusLooped;
    endpoint DcJournal = "radio-pair/dc-journal" => DcPaged;
    endpoint Peek = "radio-pair/peek" => Peeked;
    endpoint Pulse = "radio-pair/pulse" => Bursted;
    endpoint Clock = "radio-pair/clock" => Clocked;
    topic Clocked = "radio-pair/clocked";
    topic Peeked = "radio-pair/peeked";
    topic DcPaged = "radio-pair/dc-paged";
    topic PbusLooped = "radio-pair/pbus-looped";
    topic TrackedUp = "radio-pair/tracked-up";
    topic LastPassed = "radio-pair/last-passed";
}

/// The most waits one [`LevelWait`] answers.
pub const LEVEL_WAITS: usize = 8;

/// `count` waits of `micros` each on the radio level's timer, before the
/// bring-up: what a wait through its alarm's pend takes, read on both of
/// the hart's clocks.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct LevelWait {
    pub micros: u32,
    pub count: u8,
    pub withdraw: Withdraw,
}

/// What each wait does beside its own deadline: the control of the timer's
/// one deadline.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Withdraw {
    /// The wait alone.
    Alone,
    /// A wait of half the time asked first and kept: two alarms.
    Kept,
    /// A wait of half the time asked in one entry and let go in the next,
    /// before its deadline: one alarm, the deadline asked last.
    Dropped,
}

/// One wait of a [`LevelWait`].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct WaitSample {
    /// The wait on the system timer's clock, in microseconds.
    pub systimer_micros: u32,
    /// The wait on the hart's cycle counter, in cycles.
    pub cycles: u32,
    /// From the alarm's handler to the task's first statement after the
    /// wait, in cycles.
    pub alarm_to_poll_cycles: u32,
    /// The alarm's handler's entries over the wait.
    pub alarms: u32,
}

/// The hart's idle account over a span: the thread-mode executor's waits
/// for an interrupt taken in it and their microseconds.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct IdleSpan {
    pub wakes: u32,
    pub micros: u32,
}

/// The answer to [`LevelWait`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum LevelWaited {
    Waited {
        waits: heapless::Vec<WaitSample, LEVEL_WAITS>,
        cycles_per_micro: u32,
        /// Hart 0's idle account over the request's waits; absent in a build
        /// that keeps none (`cpu-load`).
        idle: Option<IdleSpan>,
    },
    Refused(Refusal),
}

/// The radio level's task ended at rest, retired and started again with
/// what it gave back, before the bring-up.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct LevelRestart {
    pub disabled: DisabledPend,
}

/// What the owner does while the retired line is disabled.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum DisabledPend {
    /// Nothing: the start finds the pending byte cleared.
    Without,
    /// The control: a pend stored while the line is disabled, which the
    /// enable then finds.
    With,
}

/// The answer to [`LevelRestart`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum LevelRestarted {
    Restarted {
        /// The task's polls from a pend of the ended, still enabled line
        /// to the retirement.
        late_polls: u32,
        /// The task's polls from the start to a settle of a millisecond.
        start_polls: u32,
    },
    Refused(Refusal),
}

/// A page of the power and clock words the receiver kept at `which`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct PowerWords {
    pub which: PowerPoint,
    pub page: u8,
}

/// Where the receiver read its power and clock words.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum PowerPoint {
    /// In the bring-up, right after Wi-Fi's power-up and clocks.
    BroughtPowered,
    /// Right after the last close and wake of RF (a close-and-wake turn).
    Woken,
    /// In the first power turn, after Wi-Fi's power-down.
    FirstDown,
    /// In the first power turn, after Wi-Fi's power-up and clocks again.
    FirstUp,
    /// In the last power turn, after Wi-Fi's power-down.
    LastDown,
    /// In the last power turn, after Wi-Fi's power-up and clocks again.
    LastUp,
    /// After the last take-down ([`TakeDown`]), before any registration.
    TakenDown,
}

/// Why an endpoint answered without acting: the step it needs is not the
/// one the image is at.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Refusal {
    /// The radio is not brought up yet.
    NotUp,
    /// The radio is already up: the bring-up and the cold snapshot are done.
    AlreadyUp,
    /// The radio was stopped: nothing runs until the next boot.
    Down,
    /// A step failed: until the next boot only the counters, the snapshots
    /// and the stop answer.
    StepFailed,
    /// The receiver was not told its sender ([`Expect`]).
    NoSender,
    /// The sender was not told its receiver ([`Target`]).
    NoReceiver,
    /// A snapshot page past the last.
    NoSuchPage,
    /// A frame's length outside [`SINGLE_LENGTHS`].
    LengthOutOfRange,
    /// The image was built without what the request reads (the receiver's
    /// `restore-fields` feature for [`RestoreFields`]).
    NotBuilt,
}

/// A failure inside a step: the probe's phase and its index there, the
/// same pair its journal kept.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Failure {
    pub phase: u32,
    pub index: u32,
}

/// A page of the snapshot taken before the bring-up.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct SnapshotCold {
    pub page: u8,
}

/// A page of the snapshot taken after the bring-up.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct SnapshotUp {
    pub page: u8,
}

/// The answer to a snapshot request.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
#[expect(
    clippy::large_enum_variant,
    reason = "a message: the image builds its answer once and publishes it"
)]
pub enum SnapshotPage {
    Readings {
        page: u8,
        pages: u8,
        readings: heapless::Vec<Reading, PAGE_READINGS>,
    },
    Refused(Refusal),
}

/// One named reading: what it is, its index in an array (0 otherwise) and
/// its value.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Reading {
    pub item: Item,
    pub index: u8,
    pub value: Value,
}

/// A reading's value.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Value {
    /// A register's word or an unsigned quantity.
    Word(u32),
    /// A signed quantity.
    Signed(i32),
    /// A register of a block whose bus clock is off or whose reset is held:
    /// it was not read.
    Unreadable,
}

/// What a snapshot reads. The registers are the bring-up's own: each one
/// the HAL's radio power, modem, domain or Wi-Fi client modules read or
/// write on the bring-up path (the module named on each), in the register
/// model's names.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Item {
    /// Hart 0's reset cause, its raw code.
    ResetCause,
    /// A hart's debugger bit as the executor's idle reads it
    /// (`ASSIST_DEBUG` `DEBUG_MODULE_ACTIVE`): 1 attached; the index the
    /// hart.
    DebuggerAttached,
    /// `PMU.HP_ACTIVE_ICG_MODEM` (`radio/modem/platform.rs`).
    PmuHpActiveIcgModem,
    /// `PMU.HP_ACTIVE_HP_CK_POWER` (`radio/modem/ops.rs`).
    PmuHpActiveHpCkPower,
    /// `PMU.RF_PWC` (`radio/modem/ops.rs`).
    PmuRfPwc,
    /// `PMU.ANA_PERI_PWR_CTRL` (`radio/modem/ops.rs`, `platform.rs`).
    PmuAnaPeriPwrCtrl,
    /// `HP_SYS_CLKRST.MODEM_CTRL0` (`radio/modem/ops.rs`, `platform.rs`).
    HpSysClkrstModemCtrl0,
    /// `HP_SYS_CLKRST.MODEM_CONF` (`radio/modem/clock_device.rs`, `platform.rs`).
    HpSysClkrstModemConf,
    /// `HP_SYS_CLKRST.REF_160M_CTRL0` (`power/chip_clocks.rs`).
    HpSysClkrstRef160mCtrl0,
    /// `MODEM_SYSCON.CLK_CONF` (`radio/modem/ops.rs`, `syscon.rs`).
    ModemSysconClkConf,
    /// `MODEM_SYSCON.CLK_CONF1` (`radio/modem/ops.rs`, `syscon.rs`).
    ModemSysconClkConf1,
    /// `MODEM_SYSCON.CLK_CONF_POWER_ST` (`radio/modem/ops.rs`, `shared_clock.rs`, `syscon.rs`).
    ModemSysconClkConfPowerSt,
    /// `MODEM_SYSCON.MODEM_RST_CONF` (`radio/modem/ops.rs`, `syscon.rs`).
    ModemSysconModemRstConf,
    /// `MODEM_SYSCON.WIFI_BB_CFG` (`radio/modem/ops.rs`).
    ModemSysconWifiBbCfg,
    /// `MODEM_LPCON.LP_TIMER_CONF` (`radio/modem/ops.rs`, `shared_clock.rs`).
    ModemLpconLpTimerConf,
    /// `MODEM_LPCON.COEX_LP_CLK_CONF` (`radio/modem/ops.rs`, `shared_clock.rs`).
    ModemLpconCoexLpClkConf,
    /// `MODEM_LPCON.WIFI_LP_CLK_CONF` (`radio/modem/ops.rs`).
    ModemLpconWifiLpClkConf,
    /// `MODEM_LPCON.MODEM_32K_CLK_CONF` (`radio/modem/ops.rs`).
    ModemLpconModem32kClkConf,
    /// `MODEM_LPCON.CLK_CONF` (`power/chip_clocks.rs`).
    ModemLpconClkConf,
    /// `MODEM_LPCON.CLK_CONF_POWER_ST` (`radio/modem/ops.rs`, `shared_clock.rs`, `syscon.rs`).
    ModemLpconClkConfPowerSt,
    /// `MODEM_LPCON.TICK_CONF` (`radio/modem/low_power_phy.rs`).
    ModemLpconTickConf,
    /// The temperature sensor's code, read after the bring-up.
    TemperatureCode,
    /// The RF PLL's frequency block: its control image, parameter image,
    /// result and ready flag, observed after the bring-up.
    RfpllControl,
    RfpllParameter,
    RfpllResult,
    RfpllReady,
    /// The PHY's common calibration results (`PhyCommonCalibration`).
    CalibrationTemperature,
    CalibrationRfpllReferenceTemperature,
    CalibrationRxReferenceTemperature,
    CalibrationTxReferenceTemperature,
    CalibrationPowerReferenceTemperature,
    CalibrationSensorIndex,
    CalibrationRcResult,
    CalibrationFilterDcap,
    CalibrationDcode,
    CalibrationI2cFrequencyParameter,
    CalibrationXtalDuty,
    /// The PHY's Wi-Fi calibration results (`PhyWifiCalibration`).
    /// The registration's saturation verdict: 1 when detected.
    WifiRxSaturation,
    WifiTxDco,
    WifiTxReferenceCodes,
    WifiTxCapacitance,
    WifiTxPowerCurve,
    WifiTxPowerCorrections,
    WifiTxPowerAdjustment,
    WifiCalibratedAttenuation,
    WifiTxIqConfig,
    WifiTxIqCoefficient,
    WifiRxIqCoefficient,
    WifiExternalDcode,
    WifiCalibrationTemperature,
    WifiCalibrationChannel,
    WifiIndexDc,
    WifiFineDc,
    WifiSharedIndexDc,
    /// `USB_DEVICE.CONF0`, the console's pads, as the cold snapshot reads it
    /// (`HW_S31_CONSOLE_WORDS_AS_RECEIVED_20261129`).
    UsbSerialJtagConf0,
    /// `HP_SYS_CLKRST.USB_DEVICE_CTRL0`, the console's bus clock.
    HpSysClkrstUsbDeviceCtrl0,
    /// `CNNT_SYS.SYS_HP_USB_DEVICE_CTRL`, the console's PHY clock and reset.
    CnntSysHpUsbDeviceCtrl,
    /// The ordinary transmit queue's `WIFI_MAC` `POWER` word as the sender
    /// reads it when the snapshot is asked, signed codes: index 0 the data
    /// primary, 1 the data alternate, 2 the RTS primary, 3 the RTS
    /// alternate.
    MacTxQueuePower,
    /// `WIFI_BB.AGC_ANTENNA_CONTROL` bit 29, the AGC's disable gate, in the
    /// cold snapshot: 0 or 1 behind the open modem register bus,
    /// [`Value::Unreadable`] when the bus is closed. The reset cause is
    /// [`Item::ResetCause`] beside it.
    AgcDisableGate,
}

/// Bring the radio up: the PHY's registration, coexistence, power, clocks,
/// the PHY client, the tracking due, the MAC's cold start on the probe's
/// ring, the channel and the receive.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct BringUp;

/// Ask for the waits of the last registration, as [`Waits`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct RegistrationWaits;

/// The answer to [`BringUp`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum BroughtUp {
    /// Up and receiving: the station's and the access point's addresses and
    /// the PHY's registration's time in microseconds; what it waited is
    /// [`RegistrationWaits`]'s.
    Up {
        station: [u8; 6],
        ap: [u8; 6],
        register_micros: u32,
        /// The polls the registration's future took to its end: a healthy
        /// run's length, over which [`TakeDownKind::LetGoRegistration`]
        /// sweeps its moments.
        register_polls: u32,
        /// The bring-up's channel selection, in microseconds.
        channel_micros: u32,
        /// The DAC the first temperature read after the registration found
        /// on the bus; absent when the bring-up observed none.
        temperature_dac: Option<u8>,
        /// The PHY's record after the bring-up.
        record: PhyRecord,
    },
    Failed(Failure),
    Refused(Refusal),
}

/// One kind of the waits of an operation: how many, the time they asked and
/// the time they took, in microseconds. Each sum saturates.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Wait {
    pub count: u32,
    pub asked_micros: u32,
    pub taken_micros: u32,
}

/// One kind of an operation's polls of readiness made with no wait before
/// them: how many polls, the reads they made, how many ended ready, and
/// the time they took in microseconds, each sum saturating; and the most
/// reads and the longest time of one poll.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ReadinessPoll {
    pub count: u32,
    pub reads: u32,
    pub ready: u32,
    pub taken_micros: u32,
    pub most_reads: u32,
    pub longest_micros: u32,
}

/// An operation's polls of readiness by kind (the PHY's
/// `executor::wait::Polled`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ReadinessPolls {
    /// The DC/IQ estimator's ready word.
    pub dc_iq_readiness: ReadinessPoll,
    /// A tone conversion's SAR ready word.
    pub tone_sar_ready: ReadinessPoll,
    /// The power detector's SAR ready word in a reference measurement.
    pub pwdet_ready: ReadinessPoll,
    /// The TX DC comparators' ready bit.
    pub tx_dc_ready: ReadinessPoll,
    /// The frequency control's ready word after a table frequency's switch.
    pub frequency_ready: ReadinessPoll,
    /// The RFPLL calibration's lock status.
    pub rfpll_lock: ReadinessPoll,
    /// One wait of an analog-bus command: before its start, or for its
    /// completion.
    pub bus_command: ReadinessPoll,
    /// A PBUS force test's wait.
    pub pbus_force_test: ReadinessPoll,
    /// The SDM's stable value after the analog supply opens.
    pub sdm_stable: ReadinessPoll,
    /// The charge pump calibration's lock status.
    pub charge_pump_lock: ReadinessPoll,
}

/// The PHY's diagnostic record after an operation (the PHY's
/// `record::PhyRecord`): how many of its hardware's waits ran out since the
/// registration began, saturating, and the last one's site and
/// transaction.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct PhyRecord {
    pub count: u16,
    pub last: Option<ExhaustedWait>,
}

/// A wait that ran out: its site and its transaction's kind (the PHY's
/// `record::ExhaustedWait`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ExhaustedWait {
    pub site: WaitSite,
    pub transaction: Transaction,
}

/// Where a wait ran out, as the PHY's `record::WaitSite` names it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum WaitSite {
    WakePbusClear,
    TrackingPbusClear,
    ColdPbusClear,
    ColdForceTest,
    RxGain,
    RxSaturation,
    RxIqGain,
    RxIqInit,
    RxDcOffset,
    TxCalibrationEnvironment,
    TxDcOffset,
    TxDcPowerDetector,
    TxDcPowerDetectorSearch,
    TxIq,
    TxPowerDetector,
    TxCap,
    TxPower,
    BluetoothTxPower,
    RxGainField,
    TrackingField,
    TxCalibrationField,
    TxIqField,
    ChannelFrequencyInit,
    CrystalDutyFrequency,
    BluetoothTxGainFrequency,
    RxIqInitFrequency,
    TxIqInitFrequency,
    RxGainFrequency,
    TxCapFrequency,
    TxPowerFrequency,
    BasebandDcode,
    TrackingDcode,
    WakeClockGenerator,
    WakeFrequencyI2c,
    ColdOpenI2c,
    WakeOpenI2c,
    ColdI2cConfiguration,
    WakeI2cConfiguration,
    ColdRcCalibration,
    ColdChargePump,
    BasebandTemperatureFirst,
    BasebandTemperatureSecond,
    RegistrationTemperature,
    ChannelTemperature,
    TrackingTemperature,
    TxIqTemperature,
    CloseTemperature,
    CrystalDuty,
    ChannelFrequency,
    ChannelTxCap,
    TrackingRfpll,
}

/// The kind of the transaction whose wait ran out, as the PHY's
/// `record::Transaction` names it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Transaction {
    Pbus,
    AnalogBus,
    RfpllLock,
    FrequencyReady,
    SdmStable,
    ChargePumpLock,
    TemperatureDac,
    EstimatorReady,
    SarReady,
    TxDcReady,
}

/// An operation's waits by kind (the PHY's `executor::wait::Waited`), and
/// its polls of readiness, which are no waits. The answer to
/// [`RegistrationWaits`]: the last registration's, whether it completed or
/// failed, and none when no registration ran: a true count, never refused.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Waits {
    /// Short settles, spun.
    pub settle_spun: Wait,
    /// Settles longer than a short one, on the timer.
    pub settle_timed: Wait,
    /// Completion waits, on the timer.
    pub completion: Wait,
    /// Waits for a busy bus, on the timer.
    pub bus_busy: Wait,
    /// Cooperative yields: none asks time.
    pub yields: Wait,
    /// The polls of readiness made with no wait.
    pub polls: ReadinessPolls,
}

/// The power detector's conversions of a tracking pass, each read from the
/// end of its 2 µs settle.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Conversions {
    /// Conversions read ready.
    pub ready: u32,
    /// Conversions that ended unready at their bound.
    pub not_ready: u32,
    /// The earliest and the latest a ready conversion was read, in
    /// microseconds; zero when none was.
    pub earliest_micros: u32,
    pub latest_micros: u32,
    /// The most readiness observations one conversion made.
    pub most_observations: u16,
}

/// The receive path's counters now.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ReceiveCounters;

/// The answer to [`ReceiveCounters`]: the MAC's counters as the hardware
/// holds them (cumulative, wrapping) and the ring's state, absent once a
/// failed turn's stop took the ring down.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
#[expect(
    clippy::large_enum_variant,
    reason = "a message: the image builds its answer once and publishes it"
)]
pub enum Counters {
    Counted {
        mac: MacCounters,
        decode: DecodeCounters,
        hang: HangCounters,
        ring: Option<RingState>,
    },
    Refused(Refusal),
}

/// The MAC's ordinary receive counters (`MacRxPrimaryStatistics`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct MacCounters {
    pub mpdu: u16,
    pub fcs_error: u16,
    pub abort: u16,
    pub abort_fcs_pass: u16,
    pub power_drop_error: u16,
    pub signal_field: u16,
    pub end: u16,
    pub data_success: u16,
    pub other_unicast: u16,
    pub buffer_full: u16,
    pub fifo_overflow: u16,
    pub last_unmatched_error: u16,
    pub ack_interrupt: u16,
}

/// The baseband's and the normal receive's decoder errors
/// (`MacRxDecodeErrorStatistics`), ten-bit counters.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct DecodeCounters {
    pub brx_agc: u16,
    pub brx: u16,
    pub nrx: u16,
    pub nrx_abort: u16,
    pub nrx_agc_exit: u16,
    pub nrx_baseband_off: u16,
    pub nrx_fdm_watchdog: u16,
    pub nrx_restart: u16,
    pub nrx_service: u16,
    pub nrx_tx_over: u16,
    pub nrx_unsupported: u16,
}

/// The MAC's and the baseband's hang counters (`MacRxHangStatistics`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct HangCounters {
    pub rx: u8,
    pub tx: u8,
    pub rx_tx_hang: u32,
    pub rx_tx_panic: u32,
}

/// Where the ring's walker stands and each descriptor's control word.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct RingState {
    pub standing: Standing,
    /// The ring's descriptors in its order.
    pub controls: heapless::Vec<u32, RING_DESCRIPTORS>,
    /// The same descriptors read through the layout's fields.
    pub seats: heapless::Vec<Seat, RING_DESCRIPTORS>,
}

/// A descriptor as its control word's fields read: armed as software arms
/// it (`OWNER` set, `RX_DONE` clear, `LENGTH` its size), done with the
/// hardware's `LENGTH`, or any other word.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Seat {
    Armed,
    Done { length: u16 },
    Other,
}

/// What the ring's walker read (`RxRing::standing`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Standing {
    /// LAST's ring index; `None` outside the ring.
    pub last: Option<u8>,
    pub next: NextAt,
    pub tail: u8,
    /// The accepted tail's descriptor, read between the two cursor reads.
    pub tail_word: TailWord,
    /// The cursor read before and after the tail's word.
    pub cursor: Cursor,
}

/// The accepted tail's descriptor.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum TailWord {
    #[default]
    Armed,
    Completed,
}

/// Whether the walker's cursor moved while the tail's word was read.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Cursor {
    #[default]
    Steady,
    Moved,
}

/// Where NEXT points.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum NextAt {
    #[default]
    Zero,
    Ring(u8),
    Elsewhere,
}

/// Stop the radio: the walker's edge, the stop request and its hold, the
/// reset after a stop, the release. Nothing runs after it until the next
/// boot.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Stop;

/// The answer to [`Stop`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Stopped {
    /// Stopped: its microseconds, and the receive keeper's record where a
    /// keeper served the ring.
    Stopped {
        micros: u32,
        keeper: Option<KeeperRecord>,
    },
    Failed(Failure),
    Refused(Refusal),
}

/// Send to `receiver`: the receiver's station address the host names, as
/// [`Expect`] names the receiver its sender.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Target {
    pub receiver: [u8; 6],
}

/// The answer to [`Target`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Targeted {
    Targeted,
    Refused(Refusal),
}

/// Send `rounds` of case C to the receiver: one frame of each case a round,
/// each awaited, in the round's drawn order.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Round {
    pub rounds: u32,
}

/// The answer to [`Round`]: per case, by the frame before it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
#[expect(
    clippy::large_enum_variant,
    reason = "a message: the image builds its answer once and publishes it"
)]
pub enum Sent {
    Sent {
        cases: heapless::Vec<CaseEnds, CASES>,
        micros: u32,
    },
    Failed(RoundFailure),
    Refused(Refusal),
}

/// Where the rounds stopped: the failed step, the frame it was at, the time
/// since the rounds began, the completion wait's bound, and the transmit
/// queue as the MAC held it when the step failed.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct RoundFailure {
    pub failure: Failure,
    /// The round, from zero.
    pub round: u32,
    /// The frame's case (`case_c::Case::tag`).
    pub tag: u32,
    pub micros: u32,
    pub bound_millis: u32,
    pub queue: QueueState,
}

/// The ordinary transmit queue as the MAC holds it
/// (`MacOrdinaryTxQueueSnapshot`): a sequence of reads, not one capture.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct QueueState {
    pub ownership: QueueOwnership,
    /// The queue's result events, each raised or not.
    pub raised: QueueRaised,
    /// The MAC's shared activity code.
    pub active_state: u8,
    pub hang: HangCounters,
}

/// A transmit queue's three result events, each its own state.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct QueueRaised {
    pub completion: QueueEvent,
    pub timeout: QueueEvent,
    pub collision: QueueEvent,
}

/// One result event of a transmit queue.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum QueueEvent {
    Clear,
    Raised,
}

/// The queue's `ENABLE` and `VALID` bits: who holds it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum QueueOwnership {
    Idle,
    Enabled,
    Valid,
    Published,
}

/// The lengths [`Single`] takes: a Data header to the frame pool's slot.
pub const SINGLE_LENGTHS: core::ops::RangeInclusive<u16> = 24..=1_500;

/// Send one non-QoS Data frame of `length` octets (without its FCS) to the
/// receiver, awaited.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Single {
    pub length: u16,
}

/// The answer to [`Single`]: how the frame ended (its completion's status:
/// 0 acknowledged, 5 an ACK timeout), or the failed step.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum SentOne {
    Ended { status: u32 },
    Failed(Failure),
    Refused(Refusal),
}

/// Send `frames` frames to `to`, each awaited, `gap_micros` apart (zero:
/// back to back), at `rate`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Burst {
    pub to: To,
    pub frames: u16,
    pub gap_micros: u32,
    pub rate: Rate,
}

/// An OFDM rate of IEEE 802.11-2020 Clause 17, the rates the sender sends
/// a burst at.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Rate {
    Ofdm6M,
    Ofdm9M,
    Ofdm12M,
    Ofdm18M,
    Ofdm24M,
    Ofdm36M,
    Ofdm48M,
    Ofdm54M,
}

/// What a [`Burst`]'s frames are.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum To {
    /// Non-QoS Data frames of `length` octets (without their FCS) to the
    /// receiver the host named ([`Target`]), which acknowledges each.
    Receiver { length: u16 },
    /// Broadcast Probe Requests of [`PROBE_SSID`]: management frames no
    /// station acknowledges, and which no access point answers; `length`
    /// octets (without their FCS), the body filled out with Vendor
    /// Specific elements past the shortest, up to [`SINGLE_LENGTHS`]'s end.
    ProbeRequest { length: u16 },
}

/// The SSID of [`To::ProbeRequest`]: fixed, no access point's, never the
/// wildcard.
pub const PROBE_SSID: &[u8] = b"oer-444-no-such-network";

/// The answer to [`Burst`]: how many frames ended, how many of them
/// acknowledged (status 0), and how many the sender took back.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Bursted {
    Sent {
        ended: u16,
        acknowledged: u16,
        /// Frames whose completion did not come within its bound: the
        /// sender aborted its queue and took each back, and the burst went
        /// on with the next.
        reclaimed: u16,
    },
    Failed(Failure),
    Refused(Refusal),
}

/// One case's ends by the frame before it: acknowledged (status 0), ACK
/// timeouts (status 5), and every other end in all.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct CaseEnds {
    pub tag: u32,
    pub acknowledged: [u32; BEFORE],
    pub timeouts: [u32; BEFORE],
    pub other: u32,
}

/// TRIAL (tasks/648, measure branch): [`BringUp`], then one forced tracking
/// pass with RF open before the MAC's preparation and the ring's start,
/// its CPU cycles read at its two ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct BringUpTracked {
    pub threshold: PassThreshold,
    pub journal: Journal,
}

/// TRIAL (tasks/648): whether the pass records its scans' points.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Journal {
    On,
    Off,
}

/// TRIAL (tasks/648): a page of the last recorded pass's scan points, two
/// words a point.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct DcJournal {
    pub page: u16,
}

/// The words a [`DcPaged`] page carries.
pub const DC_PAGE_WORDS: usize = 80;

/// The answer to [`DcJournal`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum DcPaged {
    Page {
        page: u16,
        pages: u16,
        dropped: u32,
        words: heapless::Vec<u32, DC_PAGE_WORDS>,
    },
    Refused(Refusal),
}

/// TRIAL (tasks/674): Probe Requests of 1 500 octets at 6 Mbit/s back to
/// back for `on_ms`, then silence for `off_ms`, `cycles` times. Each turn
/// on and off is written to the sender's scan journal (kind 11: on 1, off 0,
/// the board's microseconds), read by [`DcJournal`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Pulse {
    pub on_ms: u16,
    pub off_ms: u16,
    pub cycles: u16,
}

/// TRIAL (tasks/674): the board's clock, read at once in any state.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Clock;

/// The answer to [`Clock`]: the board's microseconds since its boot.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Clocked {
    pub micros: u64,
}

/// TRIAL (tasks/674): which table a [`Peek`] reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum PeekTable {
    /// [`PEEK_WORDS`], each word read once.
    Words,
    /// [`PEEK_ANALOG`], each byte read on the analog bus; `u32::MAX` where
    /// its transaction did not end.
    Analog,
}

/// TRIAL (tasks/674): a page of a table's values, read while up, in the
/// table's order.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Peek {
    pub table: PeekTable,
    pub page: u16,
}

/// The values a [`Peeked`] page carries.
pub const PEEK_PAGE: usize = 40;

/// The answer to [`Peek`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Peeked {
    Page {
        page: u16,
        pages: u16,
        values: heapless::Vec<u32, PEEK_PAGE>,
    },
    Refused(Refusal),
}

/// TRIAL (tasks/674): the words the registration and the channel write on the
/// models (`cargo vendor-run registration` and `channel` at three widths,
/// their state plane), by absolute address.
pub const PEEK_WORDS: [u32; 157] = [
    0x2010001c, 0x20100024, 0x20100028, 0x2010002c, 0x20100030, 0x20100034, 0x20100038, 0x20100400,
    0x20100408, 0x2010040c, 0x20100410, 0x20100418, 0x2010041c, 0x20100438, 0x20100448, 0x2010044c,
    0x20100450, 0x20100800, 0x20100808, 0x2010080c, 0x20100810, 0x20100814, 0x20100818, 0x20100844,
    0x20100848, 0x2010084c, 0x20100850, 0x20100854, 0x20100858, 0x2010085c, 0x20100860, 0x20100864,
    0x20100868, 0x2010086c, 0x20100870, 0x20100874, 0x20100884, 0x2010088c, 0x20100894, 0x201008bc,
    0x20100c04, 0x20100c08, 0x20100c0c, 0x20100c20, 0x2010f800, 0x2010f804, 0x2010f818, 0x2010f81c,
    0x2010f820, 0x2010f824, 0x2010f828, 0x2010f82c, 0x2010fc00, 0x2010fc04, 0x2010fc08, 0x2010fc0c,
    0x2010fc10, 0x2010fc14, 0x2010fc18, 0x2010fc1c, 0x2010fc20, 0x2010fc24, 0x2010fc28, 0x2010fc2c,
    0x2010fc30, 0x2010fc34, 0x2010fc38, 0x2010fc3c, 0x2010fc40, 0x2010fc44, 0x2010fc48, 0x2010fc4c,
    0x2010fc50, 0x2010fc54, 0x2010fc58, 0x2010fc5c, 0x2010fc60, 0x2010fc64, 0x2010fc68, 0x2010fc6c,
    0x2010fc70, 0x2010fc74, 0x2010fc78, 0x2010fc7c, 0x2010fc80, 0x2010fc84, 0x2010fc88, 0x2010fc8c,
    0x2010fc90, 0x2010fc94, 0x2010fc98, 0x2010fc9c, 0x2010fca0, 0x2010fca4, 0x2010fca8, 0x2010fcac,
    0x2010fcb0, 0x20701068, 0x20710030, 0x20818000, 0x20818018, 0x2010f028, 0x20109c18, 0x2070401c,
    0x20704184, 0x20704208, 0x20107018, 0x2010702c, 0x20107030, 0x20107044, 0x20107048, 0x2010705c,
    0x20107064, 0x20107068, 0x20107094, 0x201070a0, 0x20107104, 0x20107114, 0x20107120, 0x20107124,
    0x20107128, 0x2010713c, 0x20107400, 0x20107428, 0x20107454, 0x20107458, 0x2010745c, 0x20107460,
    0x20107808, 0x20107848, 0x20107890, 0x201078a4, 0x201078c8, 0x201078dc, 0x20107c00, 0x20107c30,
    0x20107c3c, 0x20107c40, 0x20107c44, 0x20107c50, 0x20107c6c, 0x20107c80, 0x20107ca8, 0x20107cd0,
    0x20108004, 0x20108010, 0x20108018, 0x2010801c, 0x20108020, 0x20108028, 0x2010802c, 0x20108070,
    0x20108078, 0x2010448c, 0x20107ce4, 0x20107ce0, 0x20104400,
];

/// TRIAL (tasks/674): the analog registers the registration changes on the
/// models, as (block, index).
pub const PEEK_ANALOG: [(u8, u8); 63] = [
    (97, 7),
    (97, 8),
    (97, 10),
    (98, 0),
    (98, 1),
    (98, 2),
    (98, 4),
    (98, 11),
    (98, 13),
    (98, 15),
    (98, 19),
    (98, 20),
    (98, 21),
    (99, 0),
    (99, 3),
    (99, 4),
    (99, 5),
    (99, 6),
    (102, 2),
    (102, 4),
    (103, 0),
    (103, 2),
    (103, 3),
    (103, 4),
    (103, 5),
    (103, 6),
    (103, 7),
    (103, 12),
    (103, 13),
    (103, 14),
    (103, 15),
    (103, 20),
    (103, 21),
    (103, 22),
    (103, 23),
    (103, 24),
    (103, 25),
    (103, 28),
    (103, 29),
    (103, 30),
    (103, 31),
    (105, 3),
    (105, 4),
    (105, 6),
    (106, 0),
    (106, 1),
    (107, 1),
    (107, 2),
    (107, 3),
    (107, 4),
    (107, 5),
    (107, 6),
    (107, 7),
    (107, 8),
    (107, 9),
    (107, 10),
    (107, 11),
    (107, 12),
    (107, 13),
    (107, 14),
    (107, 15),
    (107, 17),
    (107, 19),
];

/// TRIAL (tasks/648, measure branch): `count` PBUS force tests while up,
/// their cycles read at their two ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct PbusLoop {
    pub count: u32,
}

/// The answer to [`PbusLoop`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum PbusLooped {
    Looped { cycles: u32 },
    Refused(Refusal),
}

/// The answer to [`BringUpTracked`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum TrackedUp {
    Up { cycles: u32, pass: TrackingPass },
    Failed(Failure),
    Refused(Refusal),
}

/// Ask for the tracking pass the receiver's last turn ran, if it ran one.
/// The turn's own answer has no room left in a frame for it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct LastPass;

/// The answer to [`LastPass`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum LastPassed {
    /// The last turn ran no tracking pass (none was due), or no turn ran.
    NoPass,
    Passed(TrackingPass),
    Refused(Refusal),
}

/// A tracking pass as the PHY answered it: the temperature it read and
/// what each child did (`PhyParamTrackingOutcome`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct TrackingPass {
    /// The temperature the pass read, in the PHY sensor's units (the state's
    /// observation after the pass), not degrees.
    pub temperature: i16,
    /// The RFPLL capacitance correction.
    pub rfpll: Child,
    /// The Wi-Fi PHY-I2C temperature band.
    pub wifi_i2c: Child,
    /// The Wi-Fi TX power's gain base.
    pub tx_power: Child,
    /// The calibration's common branch (the RX gain's recalibration).
    pub calibration_common: Branch,
    /// The calibration's transmit branch (the transmit references).
    pub calibration_transmit: Branch,
}

/// Whether a child of the pass committed an update.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Child {
    Unchanged,
    Updated,
}

/// Whether a calibration branch ran and committed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Branch {
    NotRun,
    Committed,
}

/// A command that does no work: its answer is what crossing the radio's
/// hand-over cost, there and back.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct HandOver;

/// The answer to [`HandOver`]: three spans of the hart's cycle counter, each
/// by wrapping subtraction. `down` from the owner's hand to the radio task's
/// taking it, `held` from that taking to the radio task's answer, `up` from
/// that answer to the owner's having it; `cycles_per_micro` is the adopted
/// rate's cycles of one microsecond, rounded up.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum HandedOver {
    Spans {
        down: u32,
        held: u32,
        up: u32,
        cycles_per_micro: u32,
    },
    Refused(Refusal),
}

/// Count the frames from `sender`: the sender's station address the host
/// names.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Expect {
    pub sender: [u8; 6],
}

/// The answer to [`Expect`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Expecting {
    Expecting,
    Refused(Refusal),
}

/// Serve the ring for `millis` through the keeper: every single rebound for
/// a spare, every chain joined into a long place, each checked;
/// with `chains`, each chain's descriptors and continuation words
/// recorded.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Window {
    pub millis: u32,
    pub record: Record,
}

/// What a window records besides its counts.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Record {
    Counts,
    /// Each chain's descriptors and continuation words too.
    Chains,
}

/// The answer to [`Window`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
#[expect(
    clippy::large_enum_variant,
    reason = "a message: the image builds its answer once and publishes it"
)]
pub enum Windowed {
    Counted {
        counts: Counts,
        /// The RSSI the receive header reported for the sender's single
        /// units over the window.
        signal: Signal,
        spares: u8,
        chains: heapless::Vec<ChainCase, CASES>,
        /// The window's first foreign units, named.
        foreign: heapless::Vec<ForeignUnit, FOREIGN>,
    },
    Failed(Failure),
    Refused(Refusal),
}

/// The foreign units a window names: its first ones.
pub const FOREIGN: usize = 4;

/// A unit that is not the sender's to the station: its transmitter's
/// address (Address 2), when its header holds one, and the bytes the walker
/// wrote of it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ForeignUnit {
    pub transmitter: Option<[u8; 6]>,
    pub length: u32,
    pub kind: UnitKind,
}

/// What a unit came down as.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum UnitKind {
    /// A single unit, rebound.
    Single,
    /// A chain, joined.
    Joined,
}

/// A window's units by kind.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Counts {
    pub sender: u32,
    pub singles: u32,
    pub chains: u32,
    pub mismatched: u32,
    pub lengths: u32,
    pub foreign: u32,
    /// The sender's broadcast Probe Requests ([`To::ProbeRequest`]).
    pub group: u32,
    /// The rounds that took the keeper's indication: its walk saw what the
    /// hardware must not do. The kind and the word are the keeper's record,
    /// given with the stop's answer.
    pub indications: u32,
    /// The sender's `single` frames: from the sender to the station, each
    /// body byte its offset's (`Single`).
    pub patterns: u32,
    /// The last such unit's bytes after its header, its frame rounded up to
    /// a word.
    pub pattern_written: u32,
    /// What the MAC handler saw over the window.
    pub interrupts: Interrupts,
    /// The keeper's run over the window, by the receiver's stamps.
    pub keeper: KeeperTimes,
    /// The rates the receive header reported for the sender's single
    /// units.
    pub rates: Rates,
}

/// The keeper's run as the receiver's probe stamps it, in CPU cycles, each
/// since the last window's end. A poll is one poll of the keeper's future,
/// from its first statement to its return; a service is one call of its
/// ring's `serve` inside it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct KeeperTimes {
    /// The polls that served units.
    pub serving: u32,
    /// The units they served, singles rebound and chains joined.
    pub units: u32,
    /// Their cycles, summed.
    pub serving_cycles: u32,
    /// The longest poll that rebound one unit and joined none.
    pub exchange: Longest,
    /// The longest poll that joined a chain.
    pub join: Longest,
    /// The polls that served nothing.
    pub empty: u32,
    /// Their cycles, summed.
    pub empty_cycles: u32,
    /// The longest of them.
    pub empty_longest: u32,
    /// The longest wait of a unit: from the first statement of the first
    /// MAC handler's entry after the last service whose STATUS sample held
    /// `RxSuccess`, to the start of the service that served it. A unit served
    /// before such an entry is not timed.
    pub wait_longest: u32,
    /// The polls whose first statement followed a MAC handler's last one,
    /// with the shortest and longest such gap.
    pub gaps: u32,
    pub gap_shortest: Option<u32>,
    pub gap_longest: u32,
    /// The fewest spares in the keeper's queue at a service's start.
    pub least_spares: Option<u32>,
}

/// A longest poll and its service's part.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Longest {
    pub poll: u32,
    pub service: u32,
}

/// The RSSI the receive header reported for the sender's single units
/// (`WIFI_RX_CONTROL_PREFIX.RSSI`, dBm, a signed byte): none, or how many,
/// the least, the greatest and their sum, from which the host takes the
/// mean.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Signal {
    #[default]
    NoFrame,
    Seen {
        frames: u32,
        least: i8,
        greatest: i8,
        sum: i64,
    },
}

impl Signal {
    /// One more unit of RSSI `value`, counted in place.
    pub fn count(&mut self, value: i8) {
        match self {
            Self::NoFrame => {
                *self = Self::Seen {
                    frames: 1,
                    least: value,
                    greatest: value,
                    sum: i64::from(value),
                };
            }
            Self::Seen {
                frames,
                least,
                greatest,
                sum,
            } => {
                *frames = frames.saturating_add(1);
                *least = (*least).min(value);
                *greatest = (*greatest).max(value);
                *sum = sum.saturating_add(i64::from(value));
            }
        }
    }
}

/// The sender's single units by the rate their receive header reported
/// (the L-SIG RATE field).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Rates {
    pub ofdm_6m: u32,
    pub ofdm_54m: u32,
    /// Any other code.
    pub other: u32,
}

/// What the MAC handler saw, as a window takes it: its latch each round
/// and the handler's own record at the window's end, each since the last
/// window's end.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Interrupts {
    /// The handler's entries.
    pub entries: u32,
    /// Its entries whose STATUS sample held `RxSuccess`.
    pub with_receive: u32,
    /// Its entries whose STATUS sample held `Auxiliary` without
    /// `RxSuccess`.
    pub auxiliary_alone: u32,
    /// From an entry with `Auxiliary` alone to the next entry with
    /// `RxSuccess`, in CPU cycles between their first statements.
    pub auxiliary_to_receive: Spans,
    /// The longest entry, from the handler's first statement to its last,
    /// in CPU cycles.
    pub longest_cycles: u32,
    /// The rounds whose take held each cause or event.
    pub tx_complete: u32,
    pub tx_queue_collision: u32,
    pub rx_success: u32,
    pub tx_timeout: u32,
    /// An acknowledge-only auxiliary RX event.
    pub auxiliary: u32,
    /// A cause no driver handles.
    pub unhandled: u32,
    /// The fatal assertion, in RAW.
    pub fatal: u32,
    /// A fatal sample whose word was not kept: an earlier one was not yet
    /// taken.
    pub fatal_word_not_kept: u32,
    /// The first fatal RAW word taken.
    pub fatal_word: Option<u32>,
}

/// Spans between two events, in CPU cycles: how many, the shortest and the
/// longest.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Spans {
    pub count: u32,
    pub shortest: Option<u32>,
    pub longest: u32,
}

/// One case's chains in a window: those joined, and those whose bytes or
/// length were not the case's.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ChainCase {
    pub tag: u32,
    pub chains: u32,
    pub mismatched: u32,
}

/// What the receive ring's keeper observed over its run, given with the
/// answer of the stop that ended it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct KeeperRecord {
    pub entries: u32,
    pub rebound: u32,
    pub joined: u32,
    /// Chains longer than a place, discarded.
    pub longer: u32,
    pub no_spare: u32,
    pub no_place: u32,
    pub down_full: u32,
    pub blocked: u32,
    /// The first anomaly, after which nothing more was served.
    pub anomaly: Option<AnomalySeen>,
}

/// The walk's anomaly the keeper kept.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum AnomalySeen {
    /// A completed descriptor's `LENGTH` the walker must not write: its
    /// control word.
    Length { word: u32 },
    /// The doorbell still pending past its settle.
    DoorbellPending,
}

/// Withhold the spares from the ring's keeper for `millis`, so that the
/// ring fills and stands, then read where its walker stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Stall {
    pub millis: u32,
}

/// The answer to [`Stall`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Stood {
    Standing(Standing),
    Refused(Refusal),
}

/// One turn: a window of `millis`, the stop, what `kind` names, the cold
/// start with the channel tuned again, a window of `millis`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Turn {
    pub millis: u32,
    pub kind: TurnKind,
}

/// What a turn does between the stop and the cold start.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum TurnKind {
    /// Nothing: RF stays open.
    Restart,
    /// The PHY closes RF and wakes it, with the tracking pass when one is due.
    CloseAndWake,
    /// The PHY closes RF, wakes it and runs a tracking pass at the
    /// calibration threshold named.
    CloseWakeAndTrack(PassThreshold),
    /// A turn of power: RF closed, Wi-Fi's clocks released, coexistence
    /// left and Wi-Fi powered down; then Wi-Fi powered up, its clocks,
    /// coexistence, RF woken with the registration kept, the tracking pass
    /// when due and the MAC's first reset.
    PowerTurn,
}

/// The calibration threshold of a turn's tracking pass.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum PassThreshold {
    /// Zero, so that the common and the transmit branches are due (the
    /// vendor's debug policy's forcing); then the vendor's threshold again.
    Zero,
    /// The vendor's: a branch runs only when the temperature moved by it
    /// since the branch's reference; the light pass, the references fresh.
    Vendor,
}

/// What became of RF in a turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum TurnedRf {
    /// RF stayed open.
    Kept,
    /// RF was closed and woken, in these microseconds each.
    ClosedAndWoken { close_micros: u32, wake_micros: u32 },
    /// RF was closed, the power turned and RF woken, in these microseconds
    /// each.
    PowerTurned {
        close_micros: u32,
        power_micros: u32,
        wake_micros: u32,
    },
    /// RF was closed, woken and tracked, in these microseconds each, with
    /// the pass's conversions.
    Tracked {
        close_micros: u32,
        wake_micros: u32,
        track_micros: u32,
        conversions: Conversions,
    },
}

/// The answer to [`Turn`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
#[expect(
    clippy::large_enum_variant,
    reason = "a message: the image builds its answer once and publishes it"
)]
pub enum Turned {
    Turned {
        before: Counts,
        after: Counts,
        handles: u8,
        stop_micros: u32,
        /// The record of the keeper the turn's stop ended.
        keeper: KeeperRecord,
        rf: TurnedRf,
        start_micros: u32,
        /// The cold start's channel selection, in microseconds.
        channel_micros: u32,
        /// The DAC the turn's first temperature read found on the bus, after
        /// its wake where the turn has one; absent when the turn observed
        /// none.
        temperature_dac: Option<u8>,
        /// The PHY's record after the turn's cold start.
        record: PhyRecord,
    },
    Failed(Failure),
    Refused(Refusal),
}

/// Take the receiver's radio down, the PHY last, and read what its take-down
/// did: the ring stopped, Wi-Fi made cold and coexistence left, then the
/// PHY's guard ended as `kind` asks. The receiver then waits for the next
/// [`BringUp`], which registers the PHY again.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct TakeDown {
    pub kind: TakeDownKind,
}

/// How the PHY's guard ends in a [`TakeDown`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum TakeDownKind {
    /// RF open: the guard let go.
    FromOpen,
    /// RF closed, then the guard let go.
    FromClosed,
    /// The guard let go, then a registration's future let go after `polls`
    /// polls.
    LetGoRegistration { polls: u32 },
}

/// The answer to [`TakeDown`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum TakenDown {
    /// Taken down: the domain's record of the last take-down, the cycles
    /// from the guard's (or the future's) drop to after it, and the polls
    /// the measured or let-go operation took.
    Down {
        record: Option<TakeDownRecord>,
        cycles: u32,
        polls: u32,
        /// Whether the let-go future ended by itself before its moment.
        finished: bool,
        /// The record of the keeper the take-down's stop ended.
        keeper: KeeperRecord,
    },
    Failed(Failure),
    Refused(Refusal),
}

/// What the PHY's take-down's bounded analog writes did.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct TakeDownRecord {
    pub close_control: Written,
    pub bluetooth_restore: Written,
}

/// A bounded analog write of the take-down.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Written {
    NotNeeded,
    Made,
    Missed,
}

/// Reset the receiver with its radio up (the PHY registered, RF open,
/// Wi-Fi powered): the fatal path's software reset, or the armed
/// watchdog's expiry. The next boot's cold snapshot is the case's reading.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct WarmReset {
    pub kind: WarmResetKind,
}

/// How a [`WarmReset`] resets.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum WarmResetKind {
    /// `LP_SYS.SYS_CTRL.SYS_SW_RST`, through the fatal path.
    Software,
    /// The armed RTC watchdog left unfed until it expires.
    Watchdog,
}

/// The answer to [`WarmReset`]: the reset comes after it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Resetting {
    Resetting,
    Refused(Refusal),
}

/// The most points a [`RestoreTable`] holds: the boot's, then the five of
/// each of two starts, the take-down after it the fifth.
pub const RESTORE_POINTS: usize = 1 + 2 * 5;

/// Ask for the boot's table of the restore slot's fields: the fields the
/// HAL's restore slot captures, read at each point the receiver passed
/// since its boot. Answered by a receiver built with `restore-fields`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct RestoreFields;

/// The answer to [`RestoreFields`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum RestoreTable {
    /// The points in the order they were read, and how many points came
    /// after the table was full and were not kept.
    Table {
        points: heapless::Vec<RestorePoint, RESTORE_POINTS>,
        not_kept: u8,
    },
    Refused(Refusal),
}

/// One point of a [`RestoreTable`]: where it lies, the start it belongs to
/// (0 for the boot's, 1 and 2 for the starts) and what was read.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct RestorePoint {
    pub at: RestoreAt,
    pub start: u8,
    pub read: FieldsRead,
}

/// Where a [`RestorePoint`] lies.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum RestoreAt {
    /// The boot's: the radio split, before any request; nothing of the PHY
    /// written by this boot.
    Boot,
    /// In a bring-up, just before the registration.
    BeforeRegistration,
    /// Right after the registration, its cold calibration included.
    Registered,
    /// After the bring-up's channel selection.
    Tuned,
    /// After one tracking pass at threshold zero, after the channel:
    /// whether its common branch (which recalibrates the RX gain)
    /// committed.
    Tracked { common: bool },
    /// After a take-down: the PHY's guard ended.
    TakenDown,
}

/// What a point read.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum FieldsRead {
    /// At rest, the modem's domain off (`HP_SYS_CLKRST.MODEM_CONF`: its APB
    /// clock off or its reset held): nothing opened, nothing read.
    DomainOff,
    /// RF open with the modem's register bus closed: not read, since the
    /// probe opens no clock under a live registration.
    BusClosed,
    /// Read, through the bus as it was or opened by the probe for the read
    /// alone.
    Read {
        bus: BusForRead,
        fields: RestoreFieldValues,
    },
}

/// The modem's register bus at a read.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum BusForRead {
    /// Open as the point found it: nothing written.
    Open,
    /// Closed: its clock (`HP_SYS_CLKRST.MODEM_CTRL0.REG_MODEM_CLK_EN`)
    /// opened for the read and closed right after, the only word written.
    Opened,
}

/// The restore slot's fields, each as the PAC types it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct RestoreFieldValues {
    /// fe `CONTROL` bits 23:22, the RX DCO control.
    pub rx_dco_control: u8,
    /// fe `POWER_DETECTOR_TABLE_1` bits 7:0, TX-DC PWDET's first.
    pub pwdet_table_low: u8,
    /// fe `POWER_DETECTOR_CONTROL` bits 11:4, TX-DC PWDET's second.
    pub pwdet_calibration: u8,
    /// The first tone path's control, field by field.
    pub tone: ToneControl,
}

/// The first tone path's control (fe `TONE_PATH_0_CONTROL`), every field
/// the restore slot's tone capture keeps.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ToneControl {
    pub selector_high: u8,
    pub bits_8_9: u8,
    pub negated_step_or_attenuation: u8,
    pub tone: ToneArm,
    pub bits_19_21: u8,
    pub bits_22_23: u8,
    pub txiq_polarity_image: u8,
    pub bits_28_31: u8,
}

/// The tone's arm field (`TONE_ENABLE_OR_ARM`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum ToneArm {
    Disarmed,
    Armed,
}

oer_protocols_hil_agent::service! {
    /// The sender's requests: the radio's and its own. The cold snapshot is
    /// the radio's owner's own reading, answered at once; the rest are the
    /// radio's task's, which the image runs itself.
    pub enum SenderRequest (sessions = false, observer = SenderObserver, commands = SenderCommand) {
        SnapshotCold(SnapshotCold) => observe snapshot_cold,
        SnapshotUp(SnapshotUp) => command snapshot_up,
        BringUp(BringUp) => command bring_up,
        RegistrationWaits(RegistrationWaits) => command registration_waits,
        ReceiveCounters(ReceiveCounters) => command receive_counters,
        Stop(Stop) => command stop,
        Target(Target) => command target,
        Round(Round) => command round,
        Single(Single) => command single,
        Burst(Burst) => command burst,
        LevelRestart(LevelRestart) => command level_restart,
        Pulse(Pulse) => command pulse,
        Clock(Clock) => command clock,
        DcJournal(DcJournal) => command dc_journal,
    }
}

oer_protocols_hil_agent::service! {
    /// The receiver's requests: the radio's and its own, as the sender's.
    pub enum ReceiverRequest (sessions = false, observer = ReceiverObserver, commands = ReceiverCommand) {
        SnapshotCold(SnapshotCold) => observe snapshot_cold,
        SnapshotUp(SnapshotUp) => command snapshot_up,
        BringUp(BringUp) => command bring_up,
        RegistrationWaits(RegistrationWaits) => command registration_waits,
        ReceiveCounters(ReceiveCounters) => command receive_counters,
        Stop(Stop) => command stop,
        Expect(Expect) => command expect,
        Window(Window) => command window,
        Stall(Stall) => command stall,
        Turn(Turn) => command turn,
        HandOver(HandOver) => command hand_over,
        PowerWords(PowerWords) => command power_words,
        TakeDown(TakeDown) => command take_down,
        WarmReset(WarmReset) => command warm_reset,
        LevelWait(LevelWait) => command level_wait,
        LevelRestart(LevelRestart) => command level_restart,
        RestoreFields(RestoreFields) => command restore_fields,
        LastPass(LastPass) => command last_pass,
        BringUpTracked(BringUpTracked) => command bring_up_tracked,
        PbusLoop(PbusLoop) => command pbus_loop,
        DcJournal(DcJournal) => command dc_journal,
        Peek(Peek) => command peek,
        Clock(Clock) => command clock,
    }
}

#[cfg(test)]
mod tests;
