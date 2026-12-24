#![no_std]
#![forbid(unsafe_code)]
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
    endpoint PhySearches = "radio-pair/phy-searches" => Searches;
    topic Searches = "radio-pair/searches";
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
    endpoint Keyed = "radio-pair/keyed" => KeyedSent;
    topic KeyedSent = "radio-pair/keyed-sent";
    endpoint Stream = "radio-pair/stream" => Streamed;
    topic Streamed = "radio-pair/streamed";
    endpoint QueueRun = "radio-pair/queue-run" => QueueRan;
    topic QueueRan = "radio-pair/queue-ran";
    endpoint Marks = "radio-pair/marks" => Marked;
    topic Marked = "radio-pair/marked";
    endpoint Agreement = "radio-pair/agreement" => Agreed;
    topic Agreed = "radio-pair/agreed";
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
    topic LastPassed = "radio-pair/last-passed";
    endpoint SetPasses = "radio-pair/set-passes" => PassesSet;
    topic PassesSet = "radio-pair/passes-set";
    endpoint Move = "radio-pair/move" => Moved;
    topic Moved = "radio-pair/moved";
    endpoint ResetWords = "radio-pair/reset-words" => ResetWordsRead;
    topic ResetWordsRead = "radio-pair/reset-words-read";
    endpoint SendFrame = "radio-pair/send-frame" => FrameSent;
    topic FrameSent = "radio-pair/frame-sent";
    endpoint Stand = "radio-pair/stand" => StandIs;
    topic StandIs = "radio-pair/stand-is";
    endpoint PairKey = "radio-pair/pair-key" => PairKeyIs;
    topic PairKeyIs = "radio-pair/pair-key-is";
    endpoint Captured = "radio-pair/captured" => CapturedIs;
    topic CapturedIs = "radio-pair/captured-is";
    endpoint TsfRead = "radio-pair/tsf-read" => TsfIs;
    topic TsfIs = "radio-pair/tsf-is";
    endpoint HeAsk = "radio-pair/he-ask" => HeIs;
    topic HeIs = "radio-pair/he-is";
    endpoint Relay = "radio-pair/relay" => Relayed;
    topic Relayed = "radio-pair/relayed";
    endpoint Echo = "radio-pair/echo" => Echoed;
    topic Echoed = "radio-pair/echoed";
    endpoint GroupKey = "radio-pair/group-key" => GroupKeyIs;
    topic GroupKeyIs = "radio-pair/group-key-is";
    endpoint Hear = "radio-pair/hear" => Heard;
    topic Heard = "radio-pair/heard";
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
    /// A rate the sender's port does not send: an HT MCS past 7, 40 MHz on
    /// a channel of 20, or an HE MCS past 9.
    NoSuchRate,
    /// A transmit queue past 7, one lane against itself, no repeat or more
    /// than [`QUEUE_REPEATS`], an AIFSN outside 1 to 15 or a backoff past
    /// 1 023.
    NoSuchQueue,
    /// A BSS colour past 63.
    NoSuchColor,
    /// A Block Ack window outside 1 to 64 frames, or a sequence number past
    /// 4 095.
    NoSuchWindow,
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

/// Bring the radio up: the PHY's registration, Wi-Fi's power and clocks,
/// the PHY client, the tracking due, the MAC's cold start on the probe's
/// ring, the channel and the receive.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct BringUp;

/// Ask for the waits of the last registration, as [`Waits`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct RegistrationWaits;

/// Ask for the PHY record's searches, as [`Searches`]. The bring-up's and
/// the turn's answers have no room left in a frame for them.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct PhySearches;

/// The answer to [`BringUp`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum BroughtUp {
    /// Up and receiving.
    Up {
        /// The station's address.
        station: [u8; 6],
        /// The access point's address.
        ap: [u8; 6],
        /// From the port's question for its MAC to the MAC, in microseconds:
        /// the registration among it.
        lent_micros: u32,
        /// From the port's question for the channel to its answer, in
        /// microseconds.
        channel_micros: u32,
        /// What the image reads of the PHY; absent where the PHY is the
        /// session's own, and the image has no reading of it.
        phy: Option<BroughtUpPhy>,
    },
    Failed(Failure),
    Refused(Refusal),
}

/// The PHY after a [`BringUp`], read by an image that composes the session.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct BroughtUpPhy {
    /// The registration's time in microseconds; what it waited is
    /// [`RegistrationWaits`]'s.
    pub register_micros: u32,
    /// The polls the registration's future took to its end: a healthy
    /// run's length, over which [`TakeDownKind::LetGoRegistration`]
    /// sweeps its moments.
    pub register_polls: u32,
    /// The DAC the first temperature read after the registration found
    /// on the bus; absent when the bring-up observed none.
    pub temperature_dac: Option<u8>,
    /// The PHY's record after the bring-up.
    pub record: PhyRecord,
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
/// `wait::Polled`).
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
/// transaction. Its searches are [`PhySearches`]'s.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct PhyRecord {
    pub count: u16,
    pub last: Option<ExhaustedWait>,
}

/// The PHY record's searches, the answer to [`PhySearches`]: read from the
/// open radio's record, or refused when there is none. Apart from
/// [`PhyRecord`], which the turn's and the bring-up's answers carry and
/// whose frame has no room for them.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Searches {
    Read {
        vertices: Vertices,
        rx_dc: RxDcSearches,
    },
    Refused(Refusal),
}

/// The TX DC searches through the power detector (the PHY's
/// `record::Vertices`): every one found its vertex, or the last that did
/// not and how many did not, saturating.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Vertices {
    Found,
    Missed { last: MissedVertex, count: u16 },
}

/// A search that found no vertex (the PHY's `record::MissedVertex`): its
/// row, its component, the fits it took and the code it kept.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct MissedVertex {
    pub row: u8,
    pub component: u8,
    pub fits: u8,
    pub code: u16,
}

/// The RX DC calibrations (the PHY's `record::RxDcSearches`): every search
/// converged, or the last calibration with a search at its iteration limit
/// and how many calibrations had one, saturating.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum RxDcSearches {
    Converged,
    Limited { last: RxDcQuality, count: u16 },
}

/// One RX DC calibration's searches, each converged or at its limit (the
/// PHY's `PhyRxGainDcQuality`), as the link carries them: one mask a bank,
/// bit `i` set where search `i` converged. The shared bank's baseband gains
/// 0 to 10, the Wi-Fi bank's 0 to 7, the fine radio searches in their order
/// (five).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct RxDcQuality {
    pub shared_baseband: u16,
    pub wifi_baseband: u8,
    pub wifi_fine: u8,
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
    TxCapEnvironment,
    TxPowerEnvironment,
    TxIqEnvironment,
    BluetoothTxPowerEnvironment,
    TxDcOffset,
    TxDcPowerDetector,
    TxDcPowerDetectorSearch,
    TxIq,
    TxPowerDetector,
    TxCap,
    TxPower,
    BluetoothTxPower,
    BluetoothTxPowerControl,
    RxGainField,
    TrackingField,
    TxCapField,
    TxPowerField,
    BluetoothTxCapField,
    BluetoothTxPowerField,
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
    WakeI2cStageTwo,
    WakeMasterReset,
    WakeTxCap,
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
    CloseI2c,
    WakeFrequencyReady,
    BluetoothTxDcOffset,
    BluetoothTxDcPowerDetector,
    BluetoothTxDcPowerDetectorSearch,
    BluetoothTxPowerConversion,
    RxIqLoopback,
    BluetoothTxPowerFrequency,
    RegistrationMasterReset,
    RegistrationFinalI2c,
}

/// The kind of the transaction whose wait ran out, as the PHY's
/// `record::Transaction` names it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Transaction {
    Pbus,
    AnalogBus,
    MasterReset,
    RfpllLock,
    FrequencyReady,
    SdmStable,
    ChargePumpLock,
    TemperatureDac,
    EstimatorReady,
    SarReady,
    TxDcReady,
    DeadlineRefused,
}

/// An operation's waits by kind (the PHY's `wait::Waited`), and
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

/// The MAC's ordinary receive counters (`PrimaryStatistics`).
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
    pub rts_interrupt: u16,
}

/// The baseband's and the normal receive's decoder errors
/// (`DecodeErrorStatistics`), ten-bit counters.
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

/// The MAC's and the baseband's hang counters (`HangStatistics`).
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

/// How one transmission of a frame ended, as the port's settlement
/// reported it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum FrameEnd {
    /// Its ACK came.
    Acknowledged,
    /// It solicited no response and went.
    Sent,
    /// It drew no ACK.
    AckTimeout,
    /// Its protection drew no CTS.
    CtsTimeout,
    /// The air did not take it before its lifetime ended.
    ContentionLimit,
    /// It aged before it went.
    Expired,
    /// It was withdrawn before it went.
    Withdrawn,
    /// The hardware timed out without its completion.
    HardwareTimeout,
    /// The hardware refused its key.
    KeyRefused,
    /// The radio's stop ended it on the air.
    Aborted,
}

/// The answer to [`Single`]: how the frame ended, or the failed step.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum SentOne {
    Ended { end: FrameEnd },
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
/// went as they should (acknowledged, or sent when they solicited
/// nothing), and how many the air did not take.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Bursted {
    Sent {
        ended: u16,
        acknowledged: u16,
        /// Frames the air did not take before their lifetime ended: the
        /// hardware's timeout gave each back, and the burst went on with
        /// the next.
        reclaimed: u16,
        /// The first frames that did not go as they should: `ended` less
        /// `acknowledged` of them in all.
        unheard: heapless::Vec<Unheard, UNHEARD>,
    },
    Failed(Failure),
    Refused(Refusal),
}

/// The frames of a [`Burst`] told one by one when they did not go as they
/// should.
pub const UNHEARD: usize = 8;

/// A frame of a [`Burst`] the sender saw no acknowledgement of, or the air did
/// not take.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Unheard {
    /// Its number in the burst, from zero.
    pub frame: u16,
    /// Its end, from the burst's start on the sender's clock, in microseconds.
    pub micros: u32,
    /// How the sender ended it.
    pub end: FrameEnd,
}

/// The keyed check: the receiver's pairwise key in the
/// sender's key entry zero, then `frames` open non-QoS Data frames of
/// `length` octets (without their FCS) to the receiver and `frames`
/// protected ones, sealed by the sender's MAC, alternately; every second
/// protected frame kept once and sent again with Retry. After every
/// transmission the sender compares every byte of its transmit buffers
/// with what it laid.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Keyed {
    pub frames: u16,
    pub length: u16,
}

/// One kind's frames of [`Keyed`] and their transmissions' ends.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct KindEnds {
    /// The frames.
    pub frames: u16,
    /// The frames sent a second time.
    pub again: u16,
    /// Transmissions acknowledged.
    pub acknowledged: u16,
    /// Transmissions that drew no ACK.
    pub ack_timeouts: u16,
    /// Transmissions that ended otherwise.
    pub other: u16,
}

/// The first byte of a transmit buffer a comparison found changed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ChangedByte {
    /// The frame's number in the check: the open ones even, the protected
    /// odd.
    pub frame: u16,
    /// The buffer.
    pub buffer: u8,
    /// The byte's offset in its buffer: the metadata entry's eight first,
    /// then the MPDU's room, then the MIC's and the FCS's.
    pub offset: u16,
    /// The byte as laid.
    pub laid: u8,
    /// The byte as found.
    pub found: u8,
}

/// The answer to [`Keyed`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum KeyedSent {
    Sent {
        open: KindEnds,
        keyed: KindEnds,
        /// The bytes the comparisons found changed: zero, as the MAC only
        /// reads a transmit buffer.
        changed: u32,
        first_changed: Option<ChangedByte>,
        /// The Retry bits the sender set for the frames it kept.
        retries: u16,
        /// The anomalies the sender's device raised since its start.
        raised: u32,
    },
    Failed(Failure),
    Refused(Refusal),
}

/// A stream of `frames` MSDUs to the receiver through the data plane, as a
/// station's: each an Ethernet frame of `length` octets after its header,
/// every one its offset's low byte, laid by the plane in the port's book as
/// one QoS Data MPDU of `category`'s TID and published as `ppdu` asks, the
/// next publication after the last one's settlement. The first carries the
/// sequence number `start`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Stream {
    pub frames: u16,
    pub length: u16,
    pub start: u16,
    pub category: Category,
    pub cipher: StreamCipher,
    pub ppdu: StreamPpdu,
    pub bss: StreamBss,
    pub disturb: Disturb,
}

/// The octets of a [`Stream`]'s MSDU after its Ethernet header: at most
/// Ethernet's 1 500.
pub const STREAM_LENGTHS: core::ops::RangeInclusive<u16> = 1..=1_500;

/// The access category of a [`Stream`] and the TID its frames go in.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Category {
    /// Best effort, TID 0: no TXOP limit.
    BestEffort,
    /// Video, TID 5: the standard's TXOP limit of 3 008 us.
    Video,
    /// Voice, TID 6: the standard's TXOP limit of 1 504 us.
    Voice,
}

impl Category {
    /// The TID its frames go in.
    pub const fn tid(self) -> u8 {
        match self {
            Self::BestEffort => 0,
            Self::Video => 5,
            Self::Voice => 6,
        }
    }
}

/// Whether a [`Stream`]'s frames are protected.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum StreamCipher {
    Open,
    /// Under the pair's pairwise key in the sender's key entry zero, sealed
    /// by its MAC. The receiver holds no key.
    Ccmp128,
}

/// How a [`Stream`]'s frames go.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum StreamPpdu {
    /// Each alone: the TID has no agreement.
    Singles { rate: SingleAir },
    /// In A-MPDUs under a Block Ack agreement of `window` frames, for a
    /// recipient that asks `spacing` between two MPDUs' starts. A frame
    /// with none to join it goes alone: at 24 Mb/s in a stream of HT
    /// aggregates, at the stream's own rate in one of HE's.
    Aggregates {
        window: u8,
        spacing: Spacing,
        rate: AmpduAir,
    },
}

/// The rate of a [`Stream`]'s singles.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum SingleAir {
    Legacy(Rate),
    /// Each an S-MPDU of an HE SU PPDU.
    He(HeAir),
}

/// The rate of a [`Stream`]'s A-MPDUs.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum AmpduAir {
    Ht(HtAir),
    He(HeAir),
}

/// What a [`Stream`]'s BSS asks of its HE PPDUs, as an access point's HE
/// Operation element says it. An HT stream's BSS asks nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct StreamBss {
    /// The BSS colour its HE PPDUs carry, 0 to 63: zero for none.
    pub color: u8,
    pub threshold: RtsThreshold,
}

/// The BSS's TXOP Duration RTS Threshold.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum RtsThreshold {
    /// None: no exchange goes ahead of a PPDU.
    Off,
    /// The shortest: an RTS and its CTS go ahead of every HE PPDU.
    Every,
}

/// The recipient's Minimum MPDU Start Spacing (IEEE 802.11-2020,
/// 9.4.2.55.3): its two ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Spacing {
    NoRestriction,
    Us16,
}

/// An HT rate of one spatial stream.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct HtAir {
    /// 0 to 7.
    pub mcs: u8,
    pub guard: Guard,
    pub width: Width,
}

/// An HE SU rate of one spatial stream at 20 MHz, BCC coded, without DCM.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct HeAir {
    /// 0 to 9.
    pub mcs: u8,
    pub guard: HeGuard,
}

/// An HE SU PPDU's guard interval with its HE-LTF: those the chip receives.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum HeGuard {
    Ltf2xNs800,
    Ltf2xNs1600,
    Ltf4xNs3200,
}

/// An HT guard interval.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Guard {
    Long,
    Short,
}

/// The width of an HT PPDU.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Width {
    Mhz20,
    /// Only a sender built with `ht40` has it.
    Mhz40,
}

/// What the sender does to a [`Stream`] besides sending it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Disturb {
    Nothing,
    /// While the first chain is out, of three frames at most, the oldest
    /// frame that waits behind it is withdrawn and the next laid, behind an
    /// aggregate into the buffer it gave. The first answer that acknowledges
    /// a frame is told to the plane without its oldest acknowledged frame:
    /// that one is kept and sent again with Retry.
    WithdrawAndKeep,
}

/// What a [`Stream`] came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct StreamTally {
    /// The MSDUs laid.
    pub laid: u16,
    /// The frames withdrawn before they went.
    pub withdrawn: u16,
    /// The chains that went as one MPDU, and as an A-MPDU.
    pub singles: u16,
    pub aggregates: u16,
    /// The most frames an A-MPDU went with.
    pub largest: u8,
    /// The frames an answer acknowledged, by what the plane was told.
    pub acknowledged: u16,
    /// The times a frame was kept for another publication.
    pub kept: u16,
    /// The frames the plane gave up.
    pub lost: u16,
    /// The chains no answer came for.
    pub unanswered: u16,
    /// The chains that ended in any other way.
    pub other: u16,
    /// The anomalies the sender's device raised since its start.
    pub raised: u32,
}

impl StreamTally {
    /// Nothing yet.
    pub const NONE: Self = Self {
        laid: 0,
        withdrawn: 0,
        singles: 0,
        aggregates: 0,
        largest: 0,
        acknowledged: 0,
        kept: 0,
        lost: 0,
        unanswered: 0,
        other: 0,
        raised: 0,
    };
}

/// Spans of the sender's cycle counter.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct CycleSpans {
    pub count: u16,
    pub least: u32,
    pub most: u32,
    pub sum: u32,
}

impl CycleSpans {
    /// None yet.
    pub const NONE: Self = Self {
        count: 0,
        least: 0,
        most: 0,
        sum: 0,
    };

    /// `cycles` counted.
    pub const fn add(&mut self, cycles: u32) {
        if self.count == 0 || cycles < self.least {
            self.least = cycles;
        }
        if cycles > self.most {
            self.most = cycles;
        }
        self.count = self.count.saturating_add(1);
        self.sum = self.sum.saturating_add(cycles);
    }
}

/// A BlockAck as the sender's MAC captured it, beside the aggregate it
/// answered.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct BlockAckSeen {
    /// The window's head the aggregate went at.
    pub head: u16,
    /// The newest number laid when it went: no frame of it is newer.
    pub newest: u16,
    /// Its frames.
    pub members: u8,
    /// The starting sequence number captured.
    pub start: u16,
    /// The bitmap captured, bit 0 the start's.
    pub bitmap: u64,
}

/// The BlockAcks a [`Streamed`] names: a stream's first ones.
pub const BLOCK_ACKS: usize = 22;

/// The answer to [`Stream`]: how it ended, and what it came to until then.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Streamed {
    pub ended: StreamEnded,
    pub tally: StreamTally,
    /// The plane's intake of one MSDU, laid.
    pub intake: CycleSpans,
    /// The plane's publication of one chain.
    pub publication: CycleSpans,
    pub block_acks: heapless::Vec<BlockAckSeen, BLOCK_ACKS>,
}

impl Streamed {
    /// A stream that ended as `ended` before anything was laid.
    pub const fn of(ended: StreamEnded) -> Self {
        Self {
            ended,
            tally: StreamTally::NONE,
            intake: CycleSpans::NONE,
            publication: CycleSpans::NONE,
            block_acks: heapless::Vec::new(),
        }
    }
}

/// How a [`Stream`] ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum StreamEnded {
    /// Every MSDU was laid and left the book.
    Sent,
    /// A step failed: a chain may still be the hardware's.
    Failed(Failure),
    Refused(Refusal),
}

/// The most octets of a frame that the host builds or reads.
pub const FRAME_OCTETS: usize = 112;
/// The most frames a window captures.
pub const CAPTURES: usize = 8;

/// A frame of the host's octets, sent once at 6 Mb/s.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct SendFrame {
    pub octets: heapless::Vec<u8, FRAME_OCTETS>,
    pub cipher: FrameCipher,
    /// Whether an acknowledgement is awaited.
    pub awaits: FrameAwaits,
    /// A frame that goes right before each, awaiting nothing; none where empty.
    pub before: heapless::Vec<u8, 32>,
    /// How often it goes, `gap_micros` apart.
    pub times: u16,
    pub gap_micros: u32,
}

/// What the sender's MAC awaits after the frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum FrameAwaits {
    Ack,
    Nothing,
}

/// MEASURE (`tasks/754`, H): each of the peer's frames goes back to it out of the buffer that it
/// came in, until `frames` came or `millis` are over.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Relay {
    pub frames: u16,
    pub millis: u32,
    pub rate: Rate,
    pub behind: Behind,
    pub body: RelayedBody,
}

/// The twelve octets behind the frame, where the MIC and the FCS have their room.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Behind {
    Zeroed,
    Garbage,
}

/// Whether one octet of the body changes on its way: the control.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum RelayedBody {
    AsItCame,
    OneOctetChanged,
}

/// The answer to [`Relay`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Relayed {
    Done(RelayCounts),
    Failed(Failure),
    Refused(Refusal),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct RelayCounts {
    /// The peer's frames of the asked length.
    pub came: u16,
    /// Of them, those whose `RX_STATE` was not zero: not sent back.
    pub refused: u16,
    /// The ends of those sent back.
    pub acknowledged: u16,
    pub otherwise: u16,
    /// The transmit entry in the received buffer differed from the lent one after the end.
    pub entries_other: u16,
    /// What the ring held besides.
    pub ring: RingCounts,
}

/// What a probe's own service of its ring saw besides the peer's frames.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct RingCounts {
    pub foreign: u32,
    pub chains: u32,
    pub blocked: u32,
    pub anomalies: u32,
}

/// MEASURE (`tasks/754`, H): `frames` sealed frames to the peer, one at a time, and what comes back
/// of each within 40 ms.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Echo {
    pub frames: u16,
    pub rate: Rate,
}

/// The answer to [`Echo`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Echoed {
    Done(EchoCounts),
    Failed(Failure),
    Refused(Refusal),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct EchoCounts {
    pub acknowledged: u16,
    /// The frames that came back, by their number.
    pub back: u16,
    /// Of them, those whose `RX_STATE` was not zero, and the last such.
    pub states_other: u16,
    pub last_state: u32,
    /// Those with an octet of the body other than sent, and how many octets in all.
    pub bodies_other: u16,
    pub octets_other: u32,
    pub first_other: Option<OtherOctet>,
    /// The octets the engine wrote of the last one.
    pub written: u16,
    /// The peer's frames with another number.
    pub stale: u16,
    pub ring: RingCounts,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct OtherOctet {
    pub frame: u16,
    pub offset: u16,
    pub sent: u8,
    pub found: u8,
}

/// MEASURE (`tasks/750`, G): a group key of the station's in an entry of the key table.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum GroupKey {
    /// In place of what `entry` held; `address` is what the entry has as its peer.
    Install {
        entry: u8,
        key_id: u8,
        key: [u8; 16],
        address: [u8; 6],
    },
    Clear {
        entry: u8,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum GroupKeyIs {
    /// The entry's first two words and the table's valid bits, read back.
    Words([u32; 3]),
    Rejected,
    Refused(Refusal),
}

/// MEASURE (`tasks/750`, G): the peer's protected group frames for `millis`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Hear {
    pub millis: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Heard {
    Done(HeardCounts),
    Refused(Refusal),
}

/// What of the peer's protected group frames lay in the ring.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct HeardCounts {
    /// Those whose body lay clear behind the CCMP header, and those among them whose `RX_STATE`
    /// was zero.
    pub opened: u16,
    pub opened_well: u16,
    /// Those whose body did not, the same.
    pub closed: u16,
    pub closed_well: u16,
    /// The last `RX_STATE` that was not zero.
    pub state: u32,
    pub ring: RingCounts,
}

/// The first octets of a group frame's body: LLC and SNAP of an experimental EtherType.
pub const GROUP_BODY: [u8; 8] = [0xaa, 0xaa, 0x03, 0, 0, 0, 0x88, 0xb5];

/// The octets of a frame of [`Echo`] before its MIC: 26 of header, 8 of CCMP, 8 of LLC and SNAP
/// and 1 500.
pub const ECHO_OCTETS: usize = 26 + 8 + 8 + 1_500;
/// Where its body begins: the frame's number, low octet first.
pub const ECHO_BODY: usize = 26 + 8;

/// The octet of frame `frame` at `offset`, past its header.
pub const fn echo_octet(frame: u16, offset: usize) -> u8 {
    let [low, high] = frame.to_le_bytes();
    match offset {
        ECHO_BODY => low,
        35 => high,
        _ => {
            let mixed = (offset as u32)
                .wrapping_mul(0x9e37_79b1)
                .wrapping_add((frame as u32).wrapping_mul(0x85eb_ca6b));
            (mixed >> 24) as u8
        }
    }
}

/// The receiver's HE state (`tasks/750`): asked for, then its words are read.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum HeAsk {
    /// The words alone.
    Read,
    /// The association with `bssid` as its access point, its identifier `aid`.
    Install { aid: u16, bssid: [u8; 6] },
    /// The association's removal, as the vendor's.
    Remove,
    /// The station's rule for the network `bssid` alone, HE never touched: a station
    /// joined by HT.
    Join { bssid: [u8; 6] },
    /// The identifier's two words cleared: what a leave would write beyond the
    /// vendor's.
    Forget,
    /// 0xc7c, 0xc80, 0xc90 and 0xdb8 as the start leaves them.
    Known,
    /// Those, and 0x004, 0x020 and 0x038, but for the BSSID and its check: the leave as decided.
    Started,
    /// The buffer status and the answer count this identifier's frames.
    Tid(u8),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum HeIs {
    Words(HeWords),
    Refused(Refusal),
}

/// Words of `WIFI_MAC`, by their offsets.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct HeWords {
    /// 0x39c, 0x3a0, 0x3a4, 0x3a8: the Triggers and the answers.
    pub counts: [u32; 4],
    /// 0x4f4, 0x4f8, 0x4fc, 0x500: the last answer.
    pub last: [u32; 4],
    /// 0x020, 0xc78, 0xc7c, 0xc80, 0xc90, 0xc94, 0xdb8, 0xdbc, 0x004, 0x038, 0x03c, 0xc84.
    pub state: [u32; 12],
    /// The CTS and the acknowledgements the MAC sent.
    pub tx_cts: u32,
    pub track: u32,
    pub trcts: u32,
}

/// How the sender's MAC takes the frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum FrameCipher {
    /// As it is.
    AsItIs,
    /// Sealed by the MAC under the receiver's pairwise key in entry zero.
    EntryZero,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum FrameSent {
    Sent(FrameEnd),
    /// Of several, those that went (or were acknowledged) and the rest.
    Several {
        went: u16,
        rest: u16,
    },
    Failed(Failure),
    Refused(Refusal),
}

/// MEASURE (`tasks/750`, R11): whose receive rule the receiver has.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Stand {
    /// A station's that joined the network `bssid`; the access point's is off.
    Joined { bssid: [u8; 6] },
    /// An access point's, at its own address; the station's is off.
    Serves,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum StandIs {
    /// The address that the interface answers at.
    At([u8; 6]),
    Refused(Refusal),
}

/// The entry of the key table that a pair's key lies in, of whose interface and of which kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum KeyAt {
    /// Entry 0, the station's pairwise key: where R9 had it.
    First,
    /// Entry 4, the station's pairwise key.
    Station,
    /// Entry 8, the access point's key of a client.
    Client,
    /// Entry 0, the station's group key of Key ID 1.
    StationGroup,
}

/// The pair's pairwise key in the receiver's key entry zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum PairKey {
    /// Installed for the sender, the interface's `MGMT_RX_CRYPTO_ENABLED` as said after it.
    Install {
        management: Bit,
        at: KeyAt,
    },
    Remove,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Bit {
    Clear,
    Set,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum PairKeyIs {
    /// Installed; the bit as it reads.
    Installed(Bit),
    Removed,
    Rejected,
    Refused(Refusal),
}

/// The frame at `index` of the last window's captures: the sender's frames to the receiver that
/// are no case's.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Captured {
    pub index: u8,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Capture {
    pub octets: heapless::Vec<u8, FRAME_OCTETS>,
    /// The octets the walker wrote behind the receive header.
    pub written: u16,
    /// The receive header's last eight octets.
    pub tail: [u8; 8],
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum CapturedIs {
    Frame(Capture),
    /// The window captured so many, and `index` is past them.
    Past(u8),
    Refused(Refusal),
}

/// The access point's TSF of the receiver: started from zero, or read.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum TsfRead {
    Start,
    Read,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum TsfIs {
    Read {
        /// The system timer's microseconds before and after the TSF was read.
        before: u64,
        tsf: u64,
        after: u64,
    },
    Refused(Refusal),
}

/// The receiver's Block Ack agreement with the sender, in its MAC's
/// recipient entry zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Agreement {
    /// Program the entry: the sender's frames of `tid` from `start`, a
    /// window of `window`.
    Open { tid: u8, start: u16, window: u8 },
    /// Read the entry, then remove it.
    Close,
}

/// The receiver's recipient entry as its MAC holds it: after the
/// programming, or before the removal.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct AgreementEntry {
    /// Whether the entry is enabled.
    pub live: EntryIs,
    pub tid: u8,
    pub window: u8,
    /// The window's start the MAC holds.
    pub current: u16,
    /// The start last loaded.
    pub loaded: u16,
    /// The scoreboard.
    pub bitmap: u64,
}

/// Whether a recipient entry is enabled.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum EntryIs {
    Live,
    Empty,
}

/// The answer to [`Agreement`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Agreed {
    Entry(AgreementEntry),
    Refused(Refusal),
}

/// The sender's [`Stream`] frames a window saw.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct StreamUnits {
    /// Open frames, every octet of the MSDU its offset's.
    pub frames: u32,
    /// Of them, those with Retry set.
    pub retried: u32,
    /// Open frames with another octet.
    pub mismatched: u32,
    /// Protected frames, unread.
    pub protected: u32,
    /// How the first of them all came.
    pub air: Option<UnitAir>,
    /// Those that came otherwise: in another format, or in an HE SU PPDU
    /// with another HE-SIG-A1.
    pub otherwise: u32,
    /// How the port says they were carried.
    pub carried: Carried,
}

/// Frames by the evidence the port gives of their aggregate.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Carried {
    /// In no A-MPDU.
    pub single: u32,
    /// In an A-MPDU, not its sole MPDU.
    pub ampdu: u32,
    /// The sole MPDU of an A-MPDU.
    pub sole: u32,
    /// Without evidence.
    pub untold: u32,
}

/// How a frame came, by its receive header (`WIFI_RX_CONTROL_PREFIX`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct UnitAir {
    pub format: UnitFormat,
    /// HE-SIG-A1 of an HE PPDU, HT-SIG of an HT one, as the MAC captured it.
    pub sig_a1: u32,
    /// HE-SIG-A2 of an HE PPDU, as the MAC captured it.
    pub sig_a2: u16,
}

/// A PPDU's format, as the baseband names it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum UnitFormat {
    DsssCck,
    Ofdm,
    Ht,
    HeSu,
    /// Another's code: no sender of the pair sends one.
    Other(u8),
}

/// One case's ends by the frame before it: acknowledged, ACK timeouts,
/// and every other end in all.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct CaseEnds {
    pub tag: u32,
    pub acknowledged: [u32; BEFORE],
    pub timeouts: [u32; BEFORE],
    pub other: u32,
}

/// Move the receiver's channel and move it back, with its ring up: the MAC
/// quiet, the PHY tuned away and tuned home, the MAC running again.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Move;

/// The answer to [`Move`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Moved {
    Moved {
        /// From the MAC's stop request to its idle, the vendor's waits
        /// included, in CPU cycles.
        quiet_cycles: u32,
        /// From the quiet's end to the MAC's release: the two tunes.
        deaf_micros: u32,
    },
    Failed(Failure),
    Refused(Refusal),
}

/// Ask for the words of the MAC's block that the vendor's stop takes back and
/// ours leaves to the block's reset, as the receiver's last turn read them.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ResetWords;

/// The answer to [`ResetWords`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum ResetWordsRead {
    Read {
        /// After the bring-up's first reset, before any preparation.
        first: TakenBack,
        /// While the MAC ran, before the last turn's stop.
        running: TakenBack,
        /// After that stop's reset.
        reset: TakenBack,
    },
    /// No turn has stopped the MAC since the bring-up.
    NoTurn,
    Refused(Refusal),
}

/// The words `hal_deinit` writes in the MAC's block, by their fields.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct TakenBack {
    pub rx_active: u8,
    pub rx_ack: u8,
    pub wifi_default: u8,
    /// The bits that read set, from bit 0: the default priority's enable,
    /// `AUX_ENABLE` bits 0 and 1, the cold handshake's request and its ready.
    pub set: u32,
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

/// One frame a repeat on `lane`'s queue, or, against another lane, one on
/// each at once. The frames are the sender's Probe Requests
/// ([`To::ProbeRequest`]), which nobody acknowledges, each with its
/// [`mark`].
///
/// Against another lane both queues are published while the MAC is told the
/// channel is busy, then the channel is released: they contend from one
/// moment, whichever was published first, and the two change places every
/// repeat.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct QueueRun {
    pub lane: Lane,
    pub against: Option<Lane>,
    pub repeats: u8,
}

/// The most repeats of a [`QueueRun`].
pub const QUEUE_REPEATS: u8 = 100;

/// A transmit queue and its contention: the AIFSN, 1 to 15, and the backoff
/// in slots, up to 1 023.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Lane {
    pub queue: u8,
    pub aifsn: u8,
    pub backoff: u16,
}

/// The mark of the frame queue `queue` sends at repeat `repeat`.
pub const fn mark(queue: u8, repeat: u8) -> u16 {
    u16::from_le_bytes([repeat, queue])
}

/// Where a marked Probe Request holds its [`mark`], low octet first: past
/// the MAC header, the SSID element and the Supported Rates element of one
/// rate, in the first Vendor Specific element's body.
pub const MARK_AT: usize = PROBE_LENGTH + 2;

/// The octets of the shortest Probe Request of the sender's: its header and
/// its two elements.
pub const PROBE_LENGTH: usize = 24 + 2 + PROBE_SSID.len() + 3;

/// The answer to [`QueueRun`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum QueueRan {
    Ran {
        lane: LaneEnds,
        against: Option<LaneEnds>,
        /// Which frame ended first, in the repeats that published `lane`
        /// first, then in the others.
        published_first: Order,
        published_second: Order,
        /// The repeat after whose stop queue 0 sent no more: the run ended
        /// there.
        hung: Option<u8>,
    },
    Failed(Failure),
    Refused(Refusal),
}

/// How one lane's frames ended.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct LaneEnds {
    /// The queue's completion bit rose.
    pub completed: u16,
    /// The queue's collision bit rose, and no completion.
    pub collided: u16,
    /// The queue's timeout bit rose, and neither of the two.
    pub timed_out: u16,
    /// Nothing rose within the bound: the queue was stopped.
    pub silent: u16,
    /// Of them, those whose VALID was still set at the stop.
    pub valid_at_stop: u16,
    /// The completions with which the MAC's one completion interrupt rose.
    pub interrupted: u16,
    /// From the publication, or the channel's release, to the completion
    /// seen, in microseconds: polled every 20.
    pub shortest_micros: u32,
    pub longest_micros: u32,
    /// The completions whose status or detail was not zero, a frame sent
    /// whole ending with both zero.
    pub otherwise: u16,
}

/// Which of two frames ended first.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Order {
    pub lane: u16,
    pub against: u16,
    /// Both ends in one poll.
    pub together: u16,
    /// Not both completed.
    pub neither: u16,
}

/// The marks of the last window's Probe Requests, in the order the ring
/// gave them, which is the air's: page `page` of them.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Marks {
    pub page: u8,
}

/// The marks of one page.
pub const PAGE_MARKS: usize = 50;
/// The marks a window keeps: both lanes' of the longest [`QueueRun`].
pub const WINDOW_MARKS: usize = 2 * QUEUE_REPEATS as usize;

/// The answer to [`Marks`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Marked {
    Page {
        /// The marks of the whole window, those not kept too.
        seen: u16,
        marks: heapless::Vec<u16, PAGE_MARKS>,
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
        /// The fewest places of the ring that held no completed unit at a
        /// service's start, since the last window's end.
        least_free: u8,
        /// When the window took its units.
        rounds: Rounds,
        chains: heapless::Vec<ChainCase, CASES>,
        /// The sender's [`Stream`] frames.
        stream: StreamUnits,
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

/// The rounds in which a window took units, one an entry of its task.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Rounds {
    /// The units its first round found: sent down before it opened.
    pub waiting: u32,
    /// From its opening to the first round after it that took a unit.
    pub first_micros: u32,
    /// The most units such a round took.
    pub most: u32,
    /// The longest between two such rounds.
    pub longest_gap_micros: u32,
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

/// One turn: a window of `millis`, the port's stop, the MAC home and Wi-Fi's
/// power off, what `kind` names, the next run, a window of `millis`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Turn {
    pub millis: u32,
    pub kind: TurnKind,
}

/// When a turn's next run is asked for.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum TurnKind {
    /// At once: Wi-Fi's power goes off and on with RF open, and nothing wakes.
    Restart,
    /// After the session closed RF for want of a user: the power on, then RF
    /// woken with the registration kept.
    PowerTurn,
}

/// Set the receiver's tracking passes, and take what the passes before did.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct SetPasses {
    pub passes: Passes,
}

/// When a run's tracking passes are made, and at which threshold.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Passes {
    /// The vendor's period and thresholds.
    Vendor,
    /// Every so many milliseconds, the calibration's branches at `threshold`.
    Every {
        millis: u32,
        threshold: PassThreshold,
    },
}

/// The answer to [`SetPasses`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum PassesSet {
    /// What the passes since the last [`SetPasses`] did.
    Set(PassTally),
    Refused(Refusal),
}

/// The tracking passes of a run, counted.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct PassTally {
    /// The passes that ended.
    pub passes: u32,
    /// Those that recalibrated: the common branch or the transmit one ran.
    pub recalibrated: u32,
    /// The longest pass that recalibrated nothing, from its first temperature
    /// read's end to the pass's, in microseconds, what entered above it among it.
    pub longest_light_micros: u32,
    /// The longest pass that recalibrated, as the light one.
    pub longest_heavy_micros: u32,
    /// The power detector's conversions.
    pub conversions: Conversions,
}

/// The calibration threshold of the tracking passes.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum PassThreshold {
    /// Zero, so that the common and the transmit branches are due (the
    /// vendor's debug policy's forcing).
    Zero,
    /// The vendor's: a branch runs only when the temperature moved by it
    /// since the branch's reference; the light pass, the references fresh.
    Vendor,
}

/// What the session did between a turn's two runs, in microseconds each.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum TurnedRf {
    /// RF stayed open.
    Kept {
        /// From Wi-Fi's level down to its level up.
        power_micros: u32,
    },
    /// RF was closed, and woken under Wi-Fi's level.
    PowerTurned {
        close_micros: u32,
        /// The session's begin of the run: RF's wake, the question of a due
        /// pass, the MAC's first reset, and the port's answer, which enters
        /// above the session.
        begin_micros: u32,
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
        /// From the port's question for its MAC to its receive.
        start_micros: u32,
        /// From the port's question for the channel to its answer, in
        /// microseconds.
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
/// did: the ring stopped, Wi-Fi switched off, then the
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

/// What the PHY's take-down's bounded writes did.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct TakeDownRecord {
    pub close_control: Written,
}

/// A bounded write of the take-down.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Written {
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

/// Ask for the boot's table of the written-back fields: the fields the
/// PHY's calibrations change and write back, read at each point the receiver passed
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

/// The written-back fields, each as the PAC types it.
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
/// the tone level writes back.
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
        ReceiveCounters(ReceiveCounters) => command receive_counters,
        Stop(Stop) => command stop,
        Target(Target) => command target,
        Round(Round) => command round,
        Single(Single) => command single,
        Burst(Burst) => command burst,
        Keyed(Keyed) => command keyed,
        Stream(Stream) => command stream,
        QueueRun(QueueRun) => command queue_run,
        LevelRestart(LevelRestart) => command level_restart,
        SendFrame(SendFrame) => command send_frame,
        HeAsk(HeAsk) => command he_ask,
        Relay(Relay) => command relay,
        GroupKey(GroupKey) => command group_key,
        Hear(Hear) => command hear,
        Echo(Echo) => command echo,
    }
}

oer_protocols_hil_agent::service! {
    /// The receiver's requests: the radio's and its own, as the sender's.
    pub enum ReceiverRequest (sessions = false, observer = ReceiverObserver, commands = ReceiverCommand) {
        SnapshotCold(SnapshotCold) => observe snapshot_cold,
        SnapshotUp(SnapshotUp) => command snapshot_up,
        BringUp(BringUp) => command bring_up,
        RegistrationWaits(RegistrationWaits) => command registration_waits,
        PhySearches(PhySearches) => command phy_searches,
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
        SetPasses(SetPasses) => command set_passes,
        Move(Move) => command moved,
        ResetWords(ResetWords) => command reset_words,
        Agreement(Agreement) => command agreement,
        Marks(Marks) => command marks,
        Stand(Stand) => command stand,
        PairKey(PairKey) => command pair_key,
        Captured(Captured) => command captured,
        TsfRead(TsfRead) => command tsf_read,
        HeAsk(HeAsk) => command he_ask,
    }
}

#[cfg(test)]
mod tests;
