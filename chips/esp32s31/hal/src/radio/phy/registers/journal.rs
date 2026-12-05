//! The PHY owner over a journal of register accesses: one memory a block
//! of the chip, named by its instance and as large as its window, with
//! every part of the block over it, as the parts stand over the device's
//! words.

use crate::regions;
use oer_chips_esp32s31_pac::{self as pac, instances};
use oer_portable_mmio::{Block, HostTooSmall, hook::Hooked};
use oer_portable_time::Duration;
use oer_tools_test_journal::{Answers, JournalBlock, JournalLog, Read, Write};

extern crate alloc;
use alloc::vec::Vec;

use super::{
    AgcRegisters, BasebandRegisters, ClockRegisters, FrequencyRegisters, PhyPlacement,
    RadioPhyParts, RadioPhyRegisters, RadioPlacement,
};
use crate::radio::{domain::PhyHardware, phy::restore::PhyRouteState};

/// A register block's placement over one memory of a journal whose test
/// marks it with `M`.
type Journal<'a, A, M> = Hooked<'a, JournalLog<A, M>>;

/// The placement of every block over one journal.
pub struct JournalPlacement<'a, A: Answers, M>(core::marker::PhantomData<&'a JournalLog<A, M>>);

impl<'a, A: Answers, M: Copy> PhyPlacement for JournalPlacement<'a, A, M> {
    type Fe = Journal<'a, A, M>;
    type WifiBb = Journal<'a, A, M>;
    type WifiBbBrx = Journal<'a, A, M>;
    type WifiMac = Journal<'a, A, M>;
}

impl<'a, A: Answers, M: Copy> RadioPlacement for JournalPlacement<'a, A, M> {
    type HpClock = Journal<'a, A, M>;
    type Pmu = Journal<'a, A, M>;
    type ModemSyscon = Journal<'a, A, M>;
    type ModemLpcon = Journal<'a, A, M>;
    type LpAon = Journal<'a, A, M>;
    type LpPeri = Journal<'a, A, M>;
    type Tsens = Journal<'a, A, M>;
    type I2c = Journal<'a, A, M>;
    type I2cRam = Journal<'a, A, M>;
    type ModemPwr = Journal<'a, A, M>;
    type BtBb = Journal<'a, A, M>;
    type ModemDatadump = Journal<'a, A, M>;
}

/// The memories of the blocks the PHY's parts stand over, one a block.
#[derive(Clone, Copy, Debug)]
pub struct RadioMemories {
    bt_bb: JournalBlock,
    fe: JournalBlock,
    hp_sys_clkrst: JournalBlock,
    i2c_ana_mst: JournalBlock,
    i2c_ana_mst_mem: JournalBlock,
    lp_aon_clkrst: JournalBlock,
    lp_periclkrst: JournalBlock,
    lp_tsens: JournalBlock,
    modem_datadump: JournalBlock,
    modem_lpcon: JournalBlock,
    modem_pwr: JournalBlock,
    modem_syscon: JournalBlock,
    pmu: JournalBlock,
    wifi_bb: JournalBlock,
    wifi_bb_brx: JournalBlock,
    wifi_mac: JournalBlock,
}

impl RadioMemories {
    /// Add to `log` a memory for each block, every word `fill`.
    pub fn new<A: Answers, M: Copy>(log: &mut JournalLog<A, M>, fill: u32) -> Self {
        Self {
            bt_bb: log.block(regions::bt_bb::REGION, fill),
            fe: log.block(regions::fe::REGION, fill),
            hp_sys_clkrst: log.block(regions::hp_sys_clkrst::REGION, fill),
            i2c_ana_mst: log.block(regions::i2c_ana_mst::REGION, fill),
            i2c_ana_mst_mem: log.block(regions::i2c_ana_mst_mem::REGION, fill),
            lp_aon_clkrst: log.block(regions::lp_aon_clkrst::REGION, fill),
            lp_periclkrst: log.block(regions::lp_periclkrst::REGION, fill),
            lp_tsens: log.block(regions::lp_tsens::REGION, fill),
            modem_datadump: log.block(regions::modem_datadump::REGION, fill),
            modem_lpcon: log.block(regions::modem_lpcon::REGION, fill),
            modem_pwr: log.block(regions::modem_pwr::REGION, fill),
            modem_syscon: log.block(regions::modem_syscon::REGION, fill),
            pmu: log.block(regions::pmu::REGION, fill),
            wifi_bb: log.block(regions::wifi_bb::REGION, fill),
            wifi_bb_brx: log.block(regions::wifi_bb_brx::REGION, fill),
            wifi_mac: log.block(regions::wifi_mac::REGION, fill),
        }
    }
}

/// Lend `run` the PHY's registers over `memories` of `log`, with a fresh
/// route state, as the radio domain lends them to the PHY's right.
pub fn with_hardware<A: Answers, M: Copy, R>(
    log: &JournalLog<A, M>,
    memories: RadioMemories,
    run: impl FnOnce(&mut PhyHardware<'_, JournalPlacement<'_, A, M>>) -> R,
) -> Result<R, HostTooSmall> {
    macro_rules! parts {
        ($($name:ident: $module:ident::$part:ident @ $memory:ident),* $(,)?) => {
            $(
                let $name = pac::$module::$part::new(Block::hooked(log, memories.$memory)?);
            )*
        };
    }
    parts! {
        phy_agc_oracle_fe: fe::PhyAgcOracleFe @ fe,
        phy_agc_oracle_wifi_bb: wifi_bb::PhyAgcOracleWifiBb @ wifi_bb,
        phy_agc_oracle_wifi_bb_brx: wifi_bb_brx::PhyAgcOracleWifiBbBrx @ wifi_bb_brx,
        phy_baseband_config_oracle_fe: fe::PhyBasebandConfigOracleFe @ fe,
        phy_baseband_config_oracle_wifi_bb: wifi_bb::PhyBasebandConfigOracleWifiBb @ wifi_bb,
        phy_baseband_config_oracle_wifi_mac: wifi_mac::PhyBasebandConfigOracleWifiMac @ wifi_mac,
        phy_clock_oracle_fe: fe::PhyClockOracleFe @ fe,
        phy_clock_oracle_wifi_bb: wifi_bb::PhyClockOracleWifiBb @ wifi_bb,
        phy_frequency_channel_oracle_fe: fe::PhyFrequencyChannelOracleFe @ fe,
        phy_frequency_channel_oracle_wifi_bb: wifi_bb::PhyFrequencyChannelOracleWifiBb @ wifi_bb,
        phy_frequency_channel_oracle_wifi_mac: wifi_mac::PhyFrequencyChannelOracleWifiMac @ wifi_mac,
        hp_sys_clkrst_radio: hp_sys_clkrst::HpSysClkrstRadio @ hp_sys_clkrst,
        pmu_radio: pmu::PmuRadio @ pmu,
        pmu_active_ck_power: pmu::PmuActiveCkPower @ pmu,
        modem_syscon_radio: modem_syscon::ModemSysconRadio @ modem_syscon,
        modem_syscon_clock_reset: modem_syscon::ModemSysconClockReset @ modem_syscon,
        phy_agc_recovered_gaps: wifi_bb::PhyAgcRecoveredGaps @ wifi_bb,
        phy_bb_recovered_gaps: wifi_bb::PhyBbRecoveredGaps @ wifi_bb,
        phy_brx_recovered_gaps: wifi_bb_brx::PhyBrxRecoveredGaps @ wifi_bb_brx,
        phy_btagc_recovered: bt_bb::PhyBtagcRecovered @ bt_bb,
        phy_fectrl_recovered: fe::PhyFectrlRecovered @ fe,
        phy_adc_dump_recovered_fe: fe::PhyAdcDumpRecoveredFe @ fe,
        phy_adc_dump_recovered_bt_bb: bt_bb::PhyAdcDumpRecoveredBtBb @ bt_bb,
        phy_adc_dump_recovered_wifi_bb: wifi_bb::PhyAdcDumpRecoveredWifiBb @ wifi_bb,
        phy_adc_dump_recovered_modem_datadump: modem_datadump::PhyAdcDumpRecoveredModemDatadump @ modem_datadump,
        phy_fedata_recovered: fe::PhyFedataRecovered @ fe,
        phy_fedata_wifi_recovered: fe::PhyFedataWifiRecovered @ fe,
        phy_i2c_command_ram: i2c_ana_mst_mem::PhyI2cCommandRam @ i2c_ana_mst_mem,
        phy_iq_estimator_oracle: fe::PhyIqEstimatorOracle @ fe,
        bluetooth_lp_timer_clock: modem_lpcon::BluetoothLpTimerClock @ modem_lpcon,
        coex_lp_clock: modem_lpcon::CoexLpClock @ modem_lpcon,
        modem_lpcon_power: modem_lpcon::ModemLpconPower @ modem_lpcon,
        modem_lpcon_phy_tick: modem_lpcon::ModemLpconPhyTick @ modem_lpcon,
        lp_aon_radio_clock: lp_aonclkrst::LpAonRadioClock @ lp_aon_clkrst,
        lp_aon_clkrst: lp_aonclkrst::LpAonClkrst @ lp_aon_clkrst,
        lp_periclkrst: lp_peri_clkrst::LpPericlkrst @ lp_periclkrst,
        lp_tsens: tsens::LpTsens @ lp_tsens,
        i2c_ana_mst: i2c_ana_mst::I2cAnaMst @ i2c_ana_mst,
        phy_memory: fe::PhyMemory @ fe,
        phy_nrx_recovered_gaps: wifi_bb::PhyNrxRecoveredGaps @ wifi_bb,
        phy_pbus: fe::PhyPbus @ fe,
        phy_rx_dco_oracle: fe::PhyRxDcoOracle @ fe,
    }
    let mac_local_time =
        crate::radio::ieee80211::registers::MacLocalTime::hooked(log, memories.modem_pwr)?;
    let mut registers = RadioPhyRegisters {
        peripherals: RadioPhyParts {
            phy_agc_oracle: AgcRegisters {
                fe: phy_agc_oracle_fe,
                wifi_bb: phy_agc_oracle_wifi_bb,
                wifi_bb_brx: phy_agc_oracle_wifi_bb_brx,
            },
            phy_baseband_config_oracle: BasebandRegisters {
                fe: phy_baseband_config_oracle_fe,
                wifi_bb: phy_baseband_config_oracle_wifi_bb,
                wifi_mac: phy_baseband_config_oracle_wifi_mac,
            },
            phy_clock_oracle: ClockRegisters {
                fe: phy_clock_oracle_fe,
                wifi_bb: phy_clock_oracle_wifi_bb,
            },
            phy_frequency_channel_oracle: FrequencyRegisters {
                fe: phy_frequency_channel_oracle_fe,
                wifi_bb: phy_frequency_channel_oracle_wifi_bb,
                wifi_mac: phy_frequency_channel_oracle_wifi_mac,
            },
            hp_sys_clkrst_radio,
            pmu_radio,
            active_power: crate::power::active_power::ActivePower::new(pmu_active_ck_power),
            modem_syscon_radio,
            modem_syscon_clock_reset,
            phy_agc_recovered_gaps,
            phy_bb_recovered_gaps,
            phy_brx_recovered_gaps,
            phy_btagc_recovered,
            phy_fectrl_recovered,
            phy_adc_dump_recovered_fe,
            phy_adc_dump_recovered_bt_bb,
            phy_adc_dump_recovered_wifi_bb,
            phy_adc_dump_recovered_modem_datadump,
            phy_fedata_recovered,
            phy_fedata_wifi_recovered,
            phy_i2c_command_ram,
            phy_iq_estimator_oracle,
            bluetooth_lp_timer_clock,
            coex_lp_clock,
            modem_lpcon_power,
            modem_lpcon_phy_tick,
            lp_aon_radio_clock,
            lp_aon_clkrst,
            lp_periclkrst,
            lp_tsens,
            i2c_ana_mst,
            phy_memory,
            phy_nrx_recovered_gaps,
            phy_pbus,
            phy_rx_dco_oracle,
        },
        mac_local_time,
    };
    let mut restore = PhyRouteState::new(crate::radio::phy::registration::PhyRegistration::new());
    Ok(run(&mut PhyHardware {
        registers: &mut registers,
        restore: &mut restore,
    }))
}

/// The answers of hardware whose every wait is over at its first read:
/// each analog-I2C host reads idle, with the byte `analog` gives for a
/// read of an analog register (none: the command's own data), the
/// frequency synthesizer reads ready, the MAC's local time moves a
/// microsecond at each read of it, and every other word reads as written.
#[derive(Clone, Copy, Debug)]
pub struct ReadyAtOnce<F> {
    analog: F,
}

impl<F: Fn(crate::radio::phy::i2c::Address) -> Option<u8>> ReadyAtOnce<F> {
    /// Answers whose analog registers read as `analog` gives.
    pub const fn new(analog: F) -> Self {
        Self { analog }
    }

    /// A host's control word as a read finds it: idle, and for a read
    /// command the analog register's byte in its data field.
    fn host(&self, written: u32, host: crate::radio::phy::i2c::Host) -> u32 {
        host_word(&self.analog, written, host, true)
    }
}

/// When a device's status reads idle, by the run's time (made up for a
/// test: no device gives a figure here). A command is a write of the
/// device's command word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostIdle {
    /// From the first read.
    AtFirstRead,
    /// From this long after the run's start on.
    After(Duration),
    /// Idle until its first command; after each command, busy for this
    /// long, then idle until the next.
    AfterEachCommand(Duration),
    /// Idle until its first command, busy from it on.
    NeverAfterCommand,
    /// Never: every read finds the device busy.
    Never,
}

impl HostIdle {
    /// The scripts a comparison runs over a wait of `bound`: idle at once,
    /// after 5 µs, never; busy for each length from 0 to two microseconds
    /// past `bound` after every command, so that the bound passes at every
    /// point of a transaction (a poll's last read is a microsecond past its
    /// bound); and idle at the start and never after a command.
    pub fn every_for(bound: Duration) -> impl Iterator<Item = Self> {
        [
            Self::AtFirstRead,
            Self::After(Duration::from_micros(5)),
            Self::Never,
            Self::NeverAfterCommand,
        ]
        .into_iter()
        .chain(
            (0..=bound.as_micros().saturating_add(2))
                .map(|micros| Self::AfterEachCommand(Duration::from_micros(micros))),
        )
    }

    /// Whether a read at the run's time `now` finds the device idle, its
    /// last command made at `command`; none before the first.
    pub(crate) fn idle(self, now: u32, command: Option<u32>) -> bool {
        let at_least = |since: u32, length: Duration| u64::from(since) >= length.as_micros();
        match self {
            Self::AtFirstRead => true,
            Self::After(length) => at_least(now, length),
            Self::AfterEachCommand(length) => {
                command.is_none_or(|at| at_least(now.wrapping_sub(at), length))
            }
            Self::NeverAfterCommand => command.is_none(),
            Self::Never => false,
        }
    }
}

/// The answers of PBUS alone: its status reads busy as the answers say, a
/// command being a write of the command word that sets its transaction bit
/// and a read one of the status word; every other word reads as written.
#[derive(Clone, Copy, Debug)]
pub enum PbusAnswers {
    /// Idle as `HostIdle` says, a command being a write of the command word.
    Idle(HostIdle),
    /// Idle for the commands before this one, counted from 0, and busy from
    /// it on.
    StuckFrom(usize),
}

impl Answers for PbusAnswers {
    fn written(&self, _: &Write) {}

    fn answer(&self, read: &Read<'_>) -> u32 {
        use oer_tools_test_journal::Direction;
        use pac::fe::{pbus_command, status_clock_force};
        if read.region != regions::fe::REGION || read.offset != status_clock_force::OFFSET {
            return read.written();
        }
        let idle = match *self {
            Self::Idle(idle) => idle.idle(read.now, read.written_at_of(pbus_command::OFFSET)),
            Self::StuckFrom(command) => {
                read.history()
                    .iter()
                    .filter(|access| {
                        access.region == regions::fe::REGION
                            && access.offset == pbus_command::OFFSET
                            && access.direction == Direction::Write
                            && access.value & pbus_command::TRANSACTION_START_MASK != 0
                    })
                    .count()
                    <= command
            }
        };
        if idle {
            read.written() & !status_clock_force::BUSY_MASK
        } else {
            read.written() | status_clock_force::BUSY_MASK
        }
    }
}

/// PBUS's status answered as `pbus` says, every other word as `rest`.
#[derive(Clone, Copy, Debug)]
pub struct PbusOver<A> {
    /// The status's answers.
    pub pbus: PbusAnswers,
    /// Every other word's.
    pub rest: A,
}

impl<A: Answers> Answers for PbusOver<A> {
    fn written(&self, _: &Write) {}

    fn answer(&self, read: &Read<'_>) -> u32 {
        use pac::fe::status_clock_force;
        if read.region == regions::fe::REGION && read.offset == status_clock_force::OFFSET {
            self.pbus.answer(read)
        } else {
            self.rest.answer(read)
        }
    }
}

/// Where a run left PBUS, read from its journal: the commands it published,
/// whether the last write of the command word left a transaction open, and
/// whether the last read of the status found it busy (none without such a
/// read), and the work mode the mode word was last written with after the
/// last command (none without such a write).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, PartialOrd, Ord)]
pub struct PbusEnd {
    /// The writes of the command word that set its transaction bit.
    pub commands: usize,
    /// Whether the last write of the command word set its transaction bit.
    pub open: bool,
    /// Whether the last read of the status found it busy.
    pub busy_at_last_read: Option<bool>,
    /// Whether the last write of the mode word after the last command
    /// enabled the work mode.
    pub work_mode_after_last_command: Option<bool>,
}

impl PbusEnd {
    /// Where the run of `accesses` left PBUS.
    pub fn of(accesses: &[oer_tools_test_journal::Access]) -> Self {
        use oer_tools_test_journal::Direction;
        use pac::fe::{mode, pbus_command, status_clock_force};
        let mut end = Self {
            commands: 0,
            open: false,
            busy_at_last_read: None,
            work_mode_after_last_command: None,
        };
        for access in accesses
            .iter()
            .filter(|access| access.region == regions::fe::REGION)
        {
            match (access.offset, access.direction) {
                (pbus_command::OFFSET, Direction::Write) => {
                    end.open = access.value & pbus_command::TRANSACTION_START_MASK != 0;
                    if end.open {
                        end.commands = end.commands.saturating_add(1);
                        end.work_mode_after_last_command = None;
                    }
                }
                (mode::OFFSET, Direction::Write) => {
                    end.work_mode_after_last_command =
                        Some(access.value & mode::WORK_MODE_ENABLE_MASK != 0);
                }
                (status_clock_force::OFFSET, Direction::Read) => {
                    end.busy_at_last_read = Some(access.value & status_clock_force::BUSY_MASK != 0);
                }
                _ => {}
            }
        }
        end
    }
}

/// One force test a run published to PBUS, read from its journal: the
/// fields of a write of the command word that sets its transaction bit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PbusCommand {
    /// Whether the write left the debug mode enabled.
    pub debug: bool,
    /// The selector field.
    pub selector: u8,
    /// The test value field: its nine bits.
    pub value: u16,
    /// The path field: its two bits.
    pub path: u8,
}

impl PbusCommand {
    /// The force tests of `accesses`, in their order.
    pub fn of(accesses: &[oer_tools_test_journal::Access]) -> Vec<Self> {
        use oer_tools_test_journal::Direction;
        use pac::fe::pbus_command as command;
        let field = |value: u32, mask: u32| (value & mask) >> mask.trailing_zeros();
        accesses
            .iter()
            .filter(|access| {
                access.region == regions::fe::REGION
                    && access.offset == command::OFFSET
                    && access.direction == Direction::Write
                    && access.value & command::TRANSACTION_START_MASK != 0
            })
            .filter_map(|access| {
                Some(Self {
                    debug: access.value & command::DEBUG_MODE_ENABLE_MASK != 0,
                    selector: u8::try_from(field(access.value, command::SELECTOR_MASK)).ok()?,
                    value: u16::try_from(field(access.value, command::TEST_VALUE_MASK)).ok()?,
                    path: u8::try_from(field(access.value, command::PATH_MASK)).ok()?,
                })
            })
            .collect()
    }
}

impl From<crate::radio::phy::pbus::ForceTest> for PbusCommand {
    /// The fields the publication of `test` writes in the debug mode, as
    /// every force test is published: the value's bits above the test
    /// value's nine land on the path.
    fn from(test: crate::radio::phy::pbus::ForceTest) -> Self {
        use pac::fe::pbus_command as command;
        let value = u32::from(test.value);
        let low = |bits: u32, width: u32| bits & ((1 << width) - 1);
        let selector = pac::Bits::<4>::from(test.point.selector).get();
        let path =
            pac::Bits::<2>::from(test.point.path).get() | (value >> command::TEST_VALUE_WIDTH);
        Self {
            debug: true,
            selector: u8::try_from(low(selector, command::SELECTOR_WIDTH)).unwrap_or(u8::MAX),
            value: low(value, command::TEST_VALUE_WIDTH)
                .try_into()
                .unwrap_or(u16::MAX),
            path: u8::try_from(low(path, command::PATH_WIDTH)).unwrap_or(u8::MAX),
        }
    }
}

/// One write of the DC/IQ estimator's control word, read from its journal:
/// the control value, the start's enable and the measurement's enable it
/// leaves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EstimatorControl {
    /// The control value: the word's bits 2 to 16.
    pub control: u16,
    /// The start's enable.
    pub start: bool,
    /// The measurement's enable.
    pub measurement: bool,
}

impl EstimatorControl {
    /// The control word's writes of `accesses`, in their order.
    pub fn of(accesses: &[oer_tools_test_journal::Access]) -> Vec<Self> {
        use oer_tools_test_journal::Direction;
        use pac::fe::estimator_control as control;
        let field = |value: u32, mask: u32| (value & mask) >> mask.trailing_zeros();
        accesses
            .iter()
            .filter(|access| {
                access.region == regions::fe::REGION
                    && access.offset == control::OFFSET
                    && access.direction == Direction::Write
            })
            .map(|access| Self {
                control: u16::try_from(field(access.value, control::BITS_2_16_OPAQUE_MASK))
                    .unwrap_or(u16::MAX),
                start: access.value & control::START_ENABLE_MASK != 0,
                measurement: access.value & control::MEASUREMENT_ENABLE_MASK != 0,
            })
            .collect()
    }
}

/// The values `accesses` wrote to the word at `offset` of `region`, in
/// their order.
fn written<'a>(
    accesses: &'a [oer_tools_test_journal::Access],
    region: oer_tools_test_journal::Region,
    offset: usize,
) -> impl Iterator<Item = u32> + 'a {
    use oer_tools_test_journal::Direction;
    accesses
        .iter()
        .filter(move |access| {
            access.region == region
                && access.offset == offset
                && access.direction == Direction::Write
        })
        .map(|access| access.value)
}

/// The RX-DCO control field's writes of `accesses`, in their order: the
/// value each write of its word left in the field.
pub fn rx_dco_controls(accesses: &[oer_tools_test_journal::Access]) -> Vec<u8> {
    use pac::fe::control;
    let mask = control::BITS_22_23_OPAQUE_MASK;
    written(accesses, regions::fe::REGION, control::OFFSET)
        .map(|value| ((value & mask) >> mask.trailing_zeros()) as u8)
        .collect()
}

/// The power detector's first table's low byte at each write of its word
/// in `accesses`, in their order.
pub fn power_detector_table_lows(accesses: &[oer_tools_test_journal::Access]) -> Vec<u8> {
    use pac::fe::power_detector_table_1 as table;
    let mask = table::BITS_0_7_OPAQUE_MASK;
    written(accesses, regions::fe::REGION, table::OFFSET)
        .map(|value| ((value & mask) >> mask.trailing_zeros()) as u8)
        .collect()
}

/// The power detector control's calibration field (11:4) at each write of
/// its word in `accesses`, in their order.
pub fn power_detector_calibrations(accesses: &[oer_tools_test_journal::Access]) -> Vec<u8> {
    use pac::fe::power_detector_control as control;
    let mask = control::BITS_4_11_OPAQUE_MASK;
    written(accesses, regions::fe::REGION, control::OFFSET)
        .map(|value| ((value & mask) >> mask.trailing_zeros()) as u8)
        .collect()
}

/// One write of the PHY's clock-force word, read from its journal: the
/// RX and the TX clock pair it leaves, each none when its two bits differ.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClockPairs {
    /// The RX clock pair.
    pub rx: Option<crate::types::PhyClockPair>,
    /// The TX clock pair.
    pub tx: Option<crate::types::PhyClockPair>,
}

impl ClockPairs {
    /// The clock-force word's writes of `accesses`, in their order.
    pub fn of(accesses: &[oer_tools_test_journal::Access]) -> Vec<Self> {
        use crate::types::PhyClockPair;
        use pac::fe::status_clock_force as force;
        let pair = |value: u32, mask: u32| match value & mask {
            0 => Some(PhyClockPair::Disabled),
            bits if bits == mask => Some(PhyClockPair::Enabled),
            _ => None,
        };
        written(accesses, regions::fe::REGION, force::OFFSET)
            .map(|value| Self {
                rx: pair(value, force::BIT_14_OPAQUE_MASK | force::BIT_15_OPAQUE_MASK),
                tx: pair(value, force::TX_CLOCK_ENABLE_PAIR_MASK),
            })
            .collect()
    }
}

/// The RX gain's DC calibration selections of `accesses`, in their order:
/// each write of its field's word, by the generated name it holds (none
/// for a code without one).
pub fn rx_gain_dc_calibrations(
    accesses: &[oer_tools_test_journal::Access],
) -> Vec<Option<crate::types::PhyRxGainDcCalibration>> {
    use crate::types::PhyRxGainDcCalibration as Calibration;
    use pac::fe::rx_gain_dc_control as control;
    written(accesses, regions::fe::REGION, control::OFFSET)
        .map(|value| {
            [Calibration::Disabled, Calibration::Enabled]
                .into_iter()
                .find(|named| value & control::BITS_5_6_OPAQUE_MASK == named.register_bits())
        })
        .collect()
}

/// The steps the first tone path's control word was written with, in
/// their order: each write's negated step, negated back.
pub fn tone_path_0_steps(accesses: &[oer_tools_test_journal::Access]) -> Vec<u8> {
    use pac::fe::tone_path_0_control as control;
    let mask = control::NEGATED_STEP_OR_ATTENUATION_MASK;
    written(accesses, regions::fe::REGION, control::OFFSET)
        .map(|value| (((value & mask) >> mask.trailing_zeros()) as u8).wrapping_neg())
        .collect()
}

/// Whether `access` reaches the first tone path's control word, and in
/// which direction: none for an access of another word.
pub fn tone_path_0_control(
    access: &oer_tools_test_journal::Access,
) -> Option<oer_tools_test_journal::Direction> {
    use pac::fe::tone_path_0_control as control;
    (access.region == regions::fe::REGION && access.offset == control::OFFSET)
        .then_some(access.direction)
}

/// The IQ correction's modes as the last write of each of their words left
/// them: whether both RX and both TX mode bits are set; none for a word
/// not written.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IqCorrectionModes {
    /// Both RX modes set, by the RX word's last write.
    pub rx: Option<bool>,
    /// Both TX modes set, by the TX word's last write.
    pub tx: Option<bool>,
}

impl IqCorrectionModes {
    /// The modes `accesses` left.
    pub fn of(accesses: &[oer_tools_test_journal::Access]) -> Self {
        use pac::fe::{iq_correction_aux as tx, iq_correction_control as rx};
        let both = |value: u32, mask: u32| value & mask == mask;
        Self {
            rx: written(accesses, regions::fe::REGION, rx::OFFSET)
                .last()
                .map(|value| {
                    both(
                        value,
                        rx::RX_IQ_CORRECTION_MODE_LOW_MASK | rx::RX_IQ_CORRECTION_MODE_HIGH_MASK,
                    )
                }),
            tx: written(accesses, regions::fe::REGION, tx::OFFSET)
                .last()
                .map(|value| {
                    both(
                        value,
                        tx::TX_IQ_CORRECTION_MODE_LOW_MASK | tx::TX_IQ_CORRECTION_MODE_HIGH_MASK,
                    )
                }),
        }
    }
}

/// The RX gain table's limits as the last write of each of their words
/// left them: the Wi-Fi bank's largest gain index and the initial gain
/// index; none for a word not written.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RxGainLimits {
    /// The Wi-Fi bank's largest gain index.
    pub max_index: Option<u8>,
    /// The initial gain index.
    pub initial_index: Option<u8>,
}

impl RxGainLimits {
    /// The limits `accesses` left.
    pub fn of(accesses: &[oer_tools_test_journal::Access]) -> Self {
        use pac::wifi_bb::{agc_shared_control as shared, rx_gain_limit_control as limit};
        let field = |value: u32, mask: u32| ((value & mask) >> mask.trailing_zeros()) as u8;
        Self {
            max_index: written(accesses, regions::wifi_bb::REGION, shared::OFFSET)
                .last()
                .map(|value| field(value, shared::WIFI_MAX_GAIN_INDEX_MASK)),
            initial_index: written(accesses, regions::wifi_bb::REGION, limit::OFFSET)
                .last()
                .map(|value| field(value, limit::INITIAL_GAIN_INDEX_MASK)),
        }
    }
}

/// One entry the PBUS table's programming published, read from its
/// journal: the index its command named, the command's bits 8 and 9, the
/// data word written since the command before it, and the group boundaries
/// written since then, each as the pair of the half it changed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PbusTableEntry {
    /// The table index the command named.
    pub index: u8,
    /// The command's bits 8 and 9.
    pub command: (bool, bool),
    /// The last data word written since the command before it.
    pub data: Option<u32>,
    /// The group boundaries written since the command before it.
    pub boundaries: Vec<GroupBoundaryWrite>,
}

/// A write of a group-boundary word: the pair (first entry, last entry)
/// of the half it changed against the read before it, none when not
/// exactly one half changed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GroupBoundaryWrite {
    /// The pair the write changed.
    pub changed: Option<(u8, u8)>,
}

impl PbusTableEntry {
    /// The entries the run of `accesses` published, in their order.
    pub fn of(accesses: &[oer_tools_test_journal::Access]) -> Vec<Self> {
        use oer_tools_test_journal::Direction;
        use pac::fe::{data_0, group_boundary as boundary, memory_command as command};
        let field = |value: u32, mask: u32| (value & mask) >> mask.trailing_zeros();
        // Every field read here is eight bits wide: its low byte is all of it.
        let byte = |value: u32, mask: u32| {
            let [low, ..] = field(value, mask).to_le_bytes();
            low
        };
        let mut entries = Vec::new();
        let (mut data, mut boundaries, mut read) = (None, Vec::new(), None);
        for access in accesses
            .iter()
            .filter(|access| access.region == regions::fe::REGION)
        {
            match access.direction {
                Direction::Read => read = Some(*access),
                Direction::Write if access.offset == data_0::OFFSET => data = Some(access.value),
                Direction::Write if is_group_boundary(access.offset) => {
                    let before = read
                        .filter(|read| read.offset == access.offset)
                        .map_or(0, |read| read.value);
                    let half = |first, last| {
                        (field(before, first | last) != field(access.value, first | last))
                            .then(|| (byte(access.value, first), byte(access.value, last)))
                    };
                    let changed = match (
                        half(
                            boundary::EVEN_GROUP_FIRST_ENTRY_MASK,
                            boundary::EVEN_GROUP_LAST_ENTRY_MASK,
                        ),
                        half(
                            boundary::ODD_GROUP_FIRST_ENTRY_MASK,
                            boundary::ODD_GROUP_LAST_ENTRY_MASK,
                        ),
                    ) {
                        (Some(pair), None) | (None, Some(pair)) => Some(pair),
                        _ => None,
                    };
                    boundaries.push(GroupBoundaryWrite { changed });
                }
                Direction::Write if access.offset == command::OFFSET => entries.push(Self {
                    index: byte(access.value, command::MEMORY_INDEX_MASK),
                    command: (
                        access.value & command::GAIN_WRITE_OR_PBUS_COMMAND_BIT_8_MASK != 0,
                        access.value & command::PBUS_COMMAND_BIT_9_MASK != 0,
                    ),
                    data: data.take(),
                    boundaries: core::mem::take(&mut boundaries),
                }),
                Direction::Write => {}
            }
        }
        entries
    }
}

/// One word the frequency memory was written, read from its journal: the
/// address the write pulse carried, and the data word and mode written
/// before it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrequencyMemoryWrite {
    /// The memory address the pulse's control word carried.
    pub address: crate::radio::phy::frequency::FrequencyMemoryAddress,
    /// The data written before the pulse: its 24 bits.
    pub data: u32,
    /// The mode written with the data.
    pub mode: u8,
}

impl FrequencyMemoryWrite {
    /// The memory writes of `accesses`, in their order: each write of the
    /// control word with its write pulse set.
    pub fn of(accesses: &[oer_tools_test_journal::Access]) -> Vec<Self> {
        use crate::radio::phy::frequency::FrequencyMemoryAddress;
        use oer_tools_test_journal::Direction;
        use pac::fe::{frequency_control as control, frequency_memory_data as memory};
        let field = |value: u32, mask: u32| (value & mask) >> mask.trailing_zeros();
        let pulse = |access: &&oer_tools_test_journal::Access| {
            access.offset == control::OFFSET && access.value & control::MEMORY_WRITE_PULSE_MASK != 0
        };
        let written: Vec<_> = accesses
            .iter()
            .filter(|access| {
                access.region == regions::fe::REGION && access.direction == Direction::Write
            })
            .collect();
        written
            .iter()
            .enumerate()
            .filter(|(_, access)| pulse(access))
            .filter_map(|(at, access)| {
                // The data word of this pulse: the last one written since
                // the pulse before it.
                let word = written
                    .get(..at)?
                    .iter()
                    .rev()
                    .take_while(|before| !pulse(before))
                    .find(|before| before.offset == memory::OFFSET)?
                    .value;
                let address = field(access.value, control::MEMORY_ADDRESS_LOW_MASK)
                    | (field(access.value, control::MEMORY_ADDRESS_HIGH_MASK)
                        << control::MEMORY_ADDRESS_LOW_MASK.count_ones());
                Some(Self {
                    address: u16::try_from(address)
                        .ok()
                        .and_then(FrequencyMemoryAddress::new)?,
                    data: field(word, memory::DATA_MASK),
                    mode: u8::try_from(field(word, memory::MODE_MASK)).ok()?,
                })
            })
            .collect()
    }
}

/// The frequency indices the channel switches of `accesses` started, in
/// their order: each write of the frequency control word with its switch
/// pulse set.
pub fn channel_switches(accesses: &[oer_tools_test_journal::Access]) -> Vec<u8> {
    use oer_tools_test_journal::Direction;
    use pac::fe::frequency_control as control;
    accesses
        .iter()
        .filter(|access| {
            access.region == regions::fe::REGION
                && access.direction == Direction::Write
                && access.offset == control::OFFSET
                && access.value & control::CHANNEL_SWITCH_PULSE_MASK != 0
        })
        .filter_map(|access| {
            u8::try_from(
                (access.value & control::CHANNEL_INDEX_MASK)
                    >> control::CHANNEL_INDEX_MASK.trailing_zeros(),
            )
            .ok()
        })
        .collect()
}

/// The channel index the last write of the frequency control word in
/// `accesses` left, none without such a write.
pub fn last_channel_index(accesses: &[oer_tools_test_journal::Access]) -> Option<u8> {
    use oer_tools_test_journal::Direction;
    use pac::fe::frequency_control as control;
    accesses
        .iter()
        .rev()
        .find(|access| {
            access.region == regions::fe::REGION
                && access.direction == Direction::Write
                && access.offset == control::OFFSET
        })
        .and_then(|access| {
            u8::try_from(
                (access.value & control::CHANNEL_INDEX_MASK)
                    >> control::CHANNEL_INDEX_MASK.trailing_zeros(),
            )
            .ok()
        })
}

/// Whether `offset` in the FE block is one of the group-boundary words.
fn is_group_boundary(offset: usize) -> bool {
    use pac::fe::group_boundary as boundary;
    (0..boundary::COUNT).any(|word| offset == boundary::OFFSET + word * boundary::STRIDE)
}

/// Where a run left the analog master's hosts, read from its journal: how
/// many commands it published, and whether the last read of a host's
/// control word found the host busy (none without such a read).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, PartialOrd, Ord)]
pub struct HostEnd {
    /// The commands published: the writes of a host's control word.
    pub commands: usize,
    /// Whether the last read of a host's control word found it busy.
    pub busy_at_last_read: Option<bool>,
}

impl HostEnd {
    /// Where the run of `accesses` left the master's hosts.
    pub fn of(accesses: &[oer_tools_test_journal::Access]) -> Self {
        use oer_tools_test_journal::Direction;
        use pac::i2c_ana_mst::{i2c0_ctrl, i2c1_ctrl};
        let busy = |offset| match offset {
            i2c0_ctrl::OFFSET => Some(i2c0_ctrl::I2C0_BUSY_MASK),
            i2c1_ctrl::OFFSET => Some(i2c1_ctrl::I2C1_BUSY_MASK),
            _ => None,
        };
        let mut end = Self {
            commands: 0,
            busy_at_last_read: None,
        };
        for access in accesses
            .iter()
            .filter(|access| access.region == regions::i2c_ana_mst::REGION)
        {
            let Some(mask) = busy(access.offset) else {
                continue;
            };
            match access.direction {
                Direction::Write => end.commands = end.commands.saturating_add(1),
                Direction::Read => end.busy_at_last_read = Some(access.value & mask != 0),
            }
        }
        end
    }
}

/// The answers of the analog I2C master alone: each host reads busy until
/// `idle` says, then idle with the byte `analog` gives for a read command
/// (none: the command's own data); every other word reads as written.
#[derive(Clone, Copy, Debug)]
pub struct HostAnswers<F> {
    analog: F,
    idle: HostBusy,
}

/// When the hosts read busy: as a [`HostIdle`] says of each word, or from
/// a command of the run on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HostBusy {
    Idle(HostIdle),
    /// Idle for the commands of either host before this one, counted from
    /// 0, and busy from it on.
    StuckFrom(usize),
    /// Idle but for `busy` after each of `commands`, counted from 0 over
    /// both hosts.
    BusyAfter {
        commands: &'static [usize],
        busy: Duration,
    },
}

impl<F: Fn(crate::radio::phy::i2c::Address) -> Option<u8>> HostAnswers<F> {
    /// Answers whose hosts read idle as `idle` says.
    pub const fn new(idle: HostIdle, analog: F) -> Self {
        Self {
            analog,
            idle: HostBusy::Idle(idle),
        }
    }

    /// Answers whose hosts read idle for the commands before `command`,
    /// counted from 0 over both hosts, and busy from it on.
    pub const fn stuck_from(command: usize, analog: F) -> Self {
        Self {
            analog,
            idle: HostBusy::StuckFrom(command),
        }
    }

    /// Answers whose hosts read idle but for `busy` after each of
    /// `commands`, counted from 0 over both hosts: completions that run
    /// out, each host idle again after them.
    pub const fn busy_after(commands: &'static [usize], busy: Duration, analog: F) -> Self {
        Self {
            analog,
            idle: HostBusy::BusyAfter { commands, busy },
        }
    }
}

impl<F: Fn(crate::radio::phy::i2c::Address) -> Option<u8>> Answers for HostAnswers<F> {
    fn written(&self, _: &Write) {}

    fn answer(&self, read: &Read<'_>) -> u32 {
        use oer_tools_test_journal::Direction;
        use pac::i2c_ana_mst::{i2c0_ctrl, i2c1_ctrl};
        let commands = || {
            read.history()
                .iter()
                .filter(|access| {
                    access.region == regions::i2c_ana_mst::REGION
                        && matches!(access.offset, i2c0_ctrl::OFFSET | i2c1_ctrl::OFFSET)
                        && access.direction == Direction::Write
                })
                .count()
        };
        let idle = match self.idle {
            HostBusy::Idle(idle) => idle.idle(read.now, read.written_at),
            HostBusy::StuckFrom(command) => commands() <= command,
            HostBusy::BusyAfter {
                commands: listed,
                busy,
            } => {
                let published = commands();
                !listed
                    .iter()
                    .any(|command| published == command.saturating_add(1))
                    || HostIdle::AfterEachCommand(busy).idle(read.now, read.written_at)
            }
        };
        match read.region {
            regions::i2c_ana_mst::REGION if read.offset == i2c0_ctrl::OFFSET => host_word(
                &self.analog,
                read.written(),
                crate::radio::phy::i2c::Host::Host0,
                idle,
            ),
            regions::i2c_ana_mst::REGION if read.offset == i2c1_ctrl::OFFSET => host_word(
                &self.analog,
                read.written(),
                crate::radio::phy::i2c::Host::Host1,
                idle,
            ),
            _ => read.written(),
        }
    }
}

/// One command a run published to an analog host, read from its journal:
/// the analog register it addresses and, for a write, the byte written.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AnalogCommand {
    /// The analog register the command addresses.
    pub address: crate::radio::phy::i2c::Address,
    /// The byte a write command carries; none for a read.
    pub written: Option<u8>,
}

impl AnalogCommand {
    /// The commands of `accesses`, in their order: each write of a host's
    /// control word.
    pub fn of(accesses: &[oer_tools_test_journal::Access]) -> Vec<Self> {
        use crate::radio::phy::i2c::Host;
        use oer_tools_test_journal::Direction;
        use pac::i2c_ana_mst::{dictionaries::ReadWrite, i2c0_ctrl, i2c1_ctrl};
        accesses
            .iter()
            .filter(|access| {
                access.region == regions::i2c_ana_mst::REGION
                    && access.direction == Direction::Write
            })
            .filter_map(|access| {
                let host = match access.offset {
                    i2c0_ctrl::OFFSET => Host::Host0,
                    i2c1_ctrl::OFFSET => Host::Host1,
                    _ => return None,
                };
                let (direction, address, data) = host_command(access.value, host)?;
                let written = match direction {
                    ReadWrite::Write => Some(data),
                    ReadWrite::Read => None,
                };
                Some(Self { address, written })
            })
            .collect()
    }
}

/// The command a host's control word holds, read by the PAC's accessors
/// over a copy of the master's words: its direction, its analog byte and
/// its data.
fn host_command(
    written: u32,
    host: crate::radio::phy::i2c::Host,
) -> Option<(
    pac::i2c_ana_mst::dictionaries::ReadWrite,
    crate::radio::phy::i2c::Address,
    u8,
)> {
    use crate::radio::phy::i2c::{Address, Host};
    use pac::i2c_ana_mst::{I2cAnaMst, i2c0_ctrl, i2c1_ctrl};
    const WORDS: usize = instances::i2c_ana_mst::SIZE / 4;
    let offset = match host {
        Host::Host0 => i2c0_ctrl::OFFSET,
        Host::Host1 => i2c1_ctrl::OFFSET,
    };
    let mut words = [0; WORDS];
    *words.get_mut(offset / 4)? = written;
    let master = I2cAnaMst::host(&mut words).ok()?;
    let (direction, block, register, data) = match host {
        Host::Host0 => {
            let command = master.read_i2c0_ctrl();
            (
                command.read_write(),
                command.slave_addr(),
                command.slave_reg_addr(),
                command.data(),
            )
        }
        Host::Host1 => {
            let command = master.read_i2c1_ctrl();
            (
                command.read_write(),
                command.slave_addr(),
                command.slave_reg_addr(),
                command.data(),
            )
        }
    };
    Some((direction, Address::new(block, register), data))
}

/// A host's control word as a read finds it: busy, or idle and, for a read
/// command, the analog register's byte in its data field.
fn host_word<F: Fn(crate::radio::phy::i2c::Address) -> Option<u8>>(
    analog: &F,
    written: u32,
    host: crate::radio::phy::i2c::Host,
    idle: bool,
) -> u32 {
    use crate::radio::phy::i2c::Host;
    use pac::i2c_ana_mst::{dictionaries::ReadWrite, i2c0_ctrl, i2c1_ctrl};
    let (busy, data) = match host {
        Host::Host0 => (i2c0_ctrl::I2C0_BUSY_MASK, i2c0_ctrl::DATA_MASK),
        Host::Host1 => (i2c1_ctrl::I2C1_BUSY_MASK, i2c1_ctrl::DATA_MASK),
    };
    if !idle {
        return written | busy;
    }
    let idle = written & !busy;
    match host_command(idle, host) {
        Some((ReadWrite::Read, address, _)) => match analog(address) {
            Some(value) => (idle & !data) | (u32::from(value) << data.trailing_zeros()),
            None => idle,
        },
        Some((ReadWrite::Write, ..)) | None => idle,
    }
}

/// The answers of the analog I2C master alone, as [`HostAnswers`] gives
/// them, with the byte of a read command given by `analog` from its
/// address and the count of read commands of that address the run
/// published before it.
#[derive(Clone, Copy, Debug)]
pub struct CountedHostAnswers<G> {
    analog: G,
    idle: HostIdle,
}

impl<G: Fn(crate::radio::phy::i2c::Address, u32) -> Option<u8>> CountedHostAnswers<G> {
    /// Answers whose hosts read idle as `idle` says.
    pub const fn new(idle: HostIdle, analog: G) -> Self {
        Self { analog, idle }
    }
}

impl<G: Fn(crate::radio::phy::i2c::Address, u32) -> Option<u8>> Answers for CountedHostAnswers<G> {
    fn written(&self, _: &Write) {}

    fn answer(&self, read: &Read<'_>) -> u32 {
        use crate::radio::phy::i2c::Host;
        use oer_tools_test_journal::Direction;
        use pac::i2c_ana_mst::{dictionaries::ReadWrite, i2c0_ctrl, i2c1_ctrl};
        let host_of = |offset| match offset {
            i2c0_ctrl::OFFSET => Some(Host::Host0),
            i2c1_ctrl::OFFSET => Some(Host::Host1),
            _ => None,
        };
        let host = match (read.region, host_of(read.offset)) {
            (regions::i2c_ana_mst::REGION, Some(host)) => host,
            _ => return read.written(),
        };
        let written = read.written();
        let earlier = match host_command(written, host) {
            Some((ReadWrite::Read, address, _)) => read
                .history()
                .iter()
                .filter(|access| {
                    access.region == regions::i2c_ana_mst::REGION
                        && access.direction == Direction::Write
                })
                .filter_map(|access| host_command(access.value, host_of(access.offset)?))
                .filter(|&(direction, command, _)| {
                    direction == ReadWrite::Read && command == address
                })
                .count()
                .saturating_sub(1),
            Some((ReadWrite::Write, ..)) | None => 0,
        };
        let earlier = u32::try_from(earlier).unwrap_or(u32::MAX);
        host_word(
            &|address| (self.analog)(address, earlier),
            written,
            host,
            self.idle.idle(read.now, read.written_at),
        )
    }
}

impl<F: Fn(crate::radio::phy::i2c::Address) -> Option<u8>> Answers for ReadyAtOnce<F> {
    fn written(&self, _: &Write) {}

    fn answer(&self, read: &Read<'_>) -> u32 {
        use pac::{
            fe::frequency_parameter_1_status as frequency,
            i2c_ana_mst::{i2c0_ctrl, i2c1_ctrl},
        };
        match read.region {
            regions::i2c_ana_mst::REGION if read.offset == i2c0_ctrl::OFFSET => {
                self.host(read.written(), crate::radio::phy::i2c::Host::Host0)
            }
            regions::i2c_ana_mst::REGION if read.offset == i2c1_ctrl::OFFSET => {
                self.host(read.written(), crate::radio::phy::i2c::Host::Host1)
            }
            regions::fe::REGION if read.offset == frequency::OFFSET => {
                read.written() | frequency::FREQUENCY_READY_MASK
            }
            regions::modem_pwr::REGION => read.earlier,
            _ => read.written(),
        }
    }
}

/// When the frequency control reads its selected frequency ready: from
/// which read of its status after the last write of its control word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrequencyReady {
    /// From the read that follows this many reads since the control word's
    /// last write (none written: since the journal's beginning).
    After(u32),
    /// Ready at once for the channel switches before this one, counted
    /// from 0, and never from it on.
    StuckFrom(usize),
    /// Never: every read finds the frequency busy.
    Never,
}

/// The frequency control's status as `ready` says, every other word as
/// `rest` answers it.
#[derive(Clone, Copy, Debug)]
pub struct FrequencyAnswers<A> {
    /// When the status reads ready.
    pub ready: FrequencyReady,
    /// The answers of every other word.
    pub rest: A,
}

impl<A: Answers> Answers for FrequencyAnswers<A> {
    fn written(&self, _: &Write) {}

    fn answer(&self, read: &Read<'_>) -> u32 {
        use pac::fe::{frequency_control, frequency_parameter_1_status as status};
        if read.region != regions::fe::REGION || read.offset != status::OFFSET {
            return self.rest.answer(read);
        }
        let since = read
            .since_write_of(frequency_control::OFFSET)
            .unwrap_or(read.earlier);
        let ready = match self.ready {
            FrequencyReady::After(reads) => since >= reads,
            FrequencyReady::StuckFrom(switch) => {
                read.history()
                    .iter()
                    .filter(|access| {
                        access.region == regions::fe::REGION
                            && access.offset == frequency_control::OFFSET
                            && access.direction == oer_tools_test_journal::Direction::Write
                            && access.value & frequency_control::CHANNEL_SWITCH_PULSE_MASK != 0
                    })
                    .count()
                    <= switch
            }
            FrequencyReady::Never => false,
        };
        if ready {
            read.written() | status::FREQUENCY_READY_MASK
        } else {
            read.written() & !status::FREQUENCY_READY_MASK
        }
    }
}

/// The answers of `rest`, with the temperature sensor's code reading
/// `code`.
#[derive(Clone, Copy, Debug)]
pub struct SensorCode<A> {
    /// The code a read of the sensor's output finds.
    pub code: u8,
    /// The answers of every other word.
    pub rest: A,
}

impl<A: Answers> Answers for SensorCode<A> {
    fn written(&self, _: &Write) {}

    fn answer(&self, read: &Read<'_>) -> u32 {
        use pac::tsens::ctrl;
        if read.region == regions::lp_tsens::REGION && read.offset == ctrl::OFFSET {
            (read.written() & !ctrl::OUT_MASK) | u32::from(self.code)
        } else {
            self.rest.answer(read)
        }
    }
}

/// When the DC/IQ estimator reads ready: from which read of its ready
/// status after the last write of its control word (the measurement's
/// enable).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EstimatorReady {
    /// From the read that follows this many reads since the control word's
    /// last write.
    After(u32),
    /// Never: every read finds the estimator busy.
    Never,
    /// Ready for this many reads of the status, then never: with each
    /// estimate ready at its first read, the first this many estimates.
    For(u32),
}

/// The DC/IQ estimator's words: its ready status as `ready` says, its
/// activity indication active for its first `active` reads, its three DC
/// accumulators and its four signal-power words reading their values, and
/// every other word as `rest` answers it.
#[derive(Clone, Copy, Debug)]
pub struct EstimatorAnswers<A> {
    /// When the ready status reads ready.
    pub ready: EstimatorReady,
    /// How many reads of the activity indication find it active, from the
    /// journal's beginning.
    pub active: u32,
    /// The I, Q and power accumulators.
    pub dc: [i32; 3],
    /// The signal-power words.
    pub signal: SignalWords,
    /// The answers of every other word.
    pub rest: A,
}

/// The four signal-power words a measurement reads: the sum of I, the
/// difference of I, the difference of Q and the sum of Q. A measurement is
/// a read of each word; the measurements are counted by the reads of each
/// word from the journal's beginning.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SignalWords {
    /// The same words at every measurement.
    Constant([i32; 4]),
    /// The first words at two measurements, the second at the next two,
    /// and so on in turn.
    InPairs([i32; 4], [i32; 4]),
    /// The `low` words at `count` measurements from the measurement `from`
    /// on, counted from 0, and `words` at every other.
    Dip {
        /// The words outside the dip.
        words: [i32; 4],
        /// The words inside it.
        low: [i32; 4],
        /// The first measurement inside it.
        from: u32,
        /// How many measurements it holds.
        count: u32,
    },
}

impl SignalWords {
    /// The words of the measurement that follows `earlier` ones.
    const fn at(self, earlier: u32) -> [i32; 4] {
        match self {
            Self::Constant(words) => words,
            Self::InPairs(first, second) => {
                if (earlier / 2).is_multiple_of(2) {
                    first
                } else {
                    second
                }
            }
            Self::Dip {
                words,
                low,
                from,
                count,
            } => {
                if earlier >= from && earlier - from < count {
                    low
                } else {
                    words
                }
            }
        }
    }
}

/// What a run asked of the DC/IQ estimator, read from its journal: the
/// reads of its ready status and of its activity indication, the DC/IQ
/// captures (the reads of the I accumulator) and the signal-power
/// measurements (the reads of the sum of I).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EstimatorReads {
    /// The reads of the ready status.
    pub ready: usize,
    /// The reads of the activity indication.
    pub activity: usize,
    /// The DC/IQ captures.
    pub accumulators: usize,
    /// The signal-power measurements.
    pub measurements: usize,
}

impl EstimatorReads {
    /// What the run of `accesses` asked of the estimator.
    pub fn of(accesses: &[oer_tools_test_journal::Access]) -> Self {
        use oer_tools_test_journal::Direction;
        use pac::fe::{
            dc_i_accumulator, estimator_ready_status, signal_power_sum_i, word_08d0_opaque,
        };
        let reads = |offset| {
            accesses
                .iter()
                .filter(|access| {
                    access.region == regions::fe::REGION
                        && access.offset == offset
                        && access.direction == Direction::Read
                })
                .count()
        };
        Self {
            ready: reads(estimator_ready_status::OFFSET),
            activity: reads(word_08d0_opaque::OFFSET),
            accumulators: reads(dc_i_accumulator::OFFSET),
            measurements: reads(signal_power_sum_i::OFFSET),
        }
    }
}

/// The answers of `rest`, with the BB group's two PBUS results reading
/// `first` and `second`: their nine bits each.
#[derive(Clone, Copy, Debug)]
pub struct BbResults<A> {
    /// The result of the BB group's first path.
    pub first: u16,
    /// The result of its second path.
    pub second: u16,
    /// The answers of every other word.
    pub rest: A,
}

impl<A: Answers> Answers for BbResults<A> {
    fn written(&self, _: &Write) {}

    fn answer(&self, read: &Read<'_>) -> u32 {
        use pac::fe::read_result_0 as result;
        if read.region != regions::fe::REGION || read.offset != result::OFFSET {
            return self.rest.answer(read);
        }
        let place = |value: u16, mask: u32| (u32::from(value) << mask.trailing_zeros()) & mask;
        (read.written() & !(result::BITS_9_17_OPAQUE_MASK | result::RESULT_WINDOW_0_RX_DCO_MASK))
            | place(self.first, result::BITS_9_17_OPAQUE_MASK)
            | place(self.second, result::RESULT_WINDOW_0_RX_DCO_MASK)
    }
}

/// The answers of `rest`, with the DC/IQ estimator's I, Q and power
/// accumulators reading `dc` from their read `from` on, counted from 0 and
/// from the journal's beginning: from the estimate `from` on.
#[derive(Clone, Copy, Debug)]
pub struct DcFrom<A> {
    /// The first estimate that reads `dc`.
    pub from: u32,
    /// The I, Q and power accumulators.
    pub dc: [i32; 3],
    /// The answers of every other word, and of the accumulators before.
    pub rest: A,
}

impl<A: Answers> Answers for DcFrom<A> {
    fn written(&self, _: &Write) {}

    fn answer(&self, read: &Read<'_>) -> u32 {
        use pac::fe::{dc_i_accumulator, dc_q_accumulator, power_accumulator};
        let [i, q, power] = self.dc;
        let value = match read.offset {
            _ if read.region != regions::fe::REGION || read.earlier < self.from => None,
            dc_i_accumulator::OFFSET => Some(i),
            dc_q_accumulator::OFFSET => Some(q),
            power_accumulator::OFFSET => Some(power),
            _ => None,
        };
        value.map_or_else(|| self.rest.answer(read), i32::cast_unsigned)
    }
}

/// The answers of `rest`, with the DC/IQ estimator's activity indication
/// read active from the estimate `from` on: from the read after the I
/// accumulator's `from` reads, counted from the journal's beginning.
#[derive(Clone, Copy, Debug)]
pub struct ActiveFrom<A> {
    /// The first estimate whose readiness poll reads the indication active.
    pub from: usize,
    /// The answers of every other word, and of the indication before.
    pub rest: A,
}

impl<A: Answers> Answers for ActiveFrom<A> {
    fn written(&self, _: &Write) {}

    fn answer(&self, read: &Read<'_>) -> u32 {
        use oer_tools_test_journal::Direction;
        use pac::fe::{dc_i_accumulator, word_08d0_opaque};
        let answer = self.rest.answer(read);
        if read.region != regions::fe::REGION || read.offset != word_08d0_opaque::OFFSET {
            return answer;
        }
        let estimates = read
            .history()
            .iter()
            .filter(|access| {
                access.region == regions::fe::REGION
                    && access.offset == dc_i_accumulator::OFFSET
                    && access.direction == Direction::Read
            })
            .count();
        if estimates < self.from {
            answer
        } else {
            answer | word_08d0_opaque::BITS_20_21_OPAQUE_MASK
        }
    }
}

/// The answers of `rest`, with the DC/IQ estimator's I, Q and power
/// accumulators reading `raised` while the last force test of the BB
/// group's second path (its level) forced a value other than 0, and `rest`'s
/// while none did or it forced 0.
#[derive(Clone, Copy, Debug)]
pub struct DcByLevel<A> {
    /// The accumulators under a raised level.
    pub raised: [i32; 3],
    /// The answers of every other word, and of the accumulators at level 0.
    pub rest: A,
}

impl<A: Answers> Answers for DcByLevel<A> {
    fn written(&self, _: &Write) {}

    fn answer(&self, read: &Read<'_>) -> u32 {
        use crate::radio::phy::pbus::{ForceTest, PbusPath, PbusPoint, Selector};
        use pac::fe::{dc_i_accumulator, dc_q_accumulator, power_accumulator};
        let accumulator = read.region == regions::fe::REGION
            && [
                dc_i_accumulator::OFFSET,
                dc_q_accumulator::OFFSET,
                power_accumulator::OFFSET,
            ]
            .contains(&read.offset);
        let level = PbusCommand::from(ForceTest::new(
            PbusPoint::new(Selector::Bb, PbusPath::Second),
            0,
        ));
        let raised = accumulator
            && PbusCommand::of(read.history())
                .iter()
                .rev()
                .find(|command| command.selector == level.selector && command.path == level.path)
                .is_some_and(|command| command.value != 0);
        if !raised {
            return self.rest.answer(read);
        }
        let [i, q, power] = self.raised;
        match read.offset {
            dc_i_accumulator::OFFSET => i,
            dc_q_accumulator::OFFSET => q,
            _ => power,
        }
        .cast_unsigned()
    }
}

/// The answers of `rest`, with the DC/IQ estimator's I and Q accumulators
/// those of a receiver whose offset the DCO codes cancel: at each
/// estimate, the codes forced last at the DCO's second path less
/// `second`, and, while the BB group's second path (its level) was forced
/// last to a value other than 0, the codes forced last at the first path
/// less `first`, each code `scale` in the accumulators. Its power
/// accumulator reads as `rest` answers it.
#[derive(Clone, Copy, Debug)]
pub struct DcByCodes<A> {
    /// The I and Q codes that cancel the first path's offset.
    pub first: [u16; 2],
    /// The I and Q codes that cancel the second path's offset.
    pub second: [u16; 2],
    /// One code's step in the I and Q accumulators.
    pub scale: i32,
    /// The answers of every other word.
    pub rest: A,
}

impl<A: Answers> Answers for DcByCodes<A> {
    fn written(&self, _: &Write) {}

    fn answer(&self, read: &Read<'_>) -> u32 {
        use crate::radio::phy::pbus::{ForceTest, PbusPath, PbusPoint, Selector};
        use pac::fe::{dc_i_accumulator, dc_q_accumulator};
        let side = match read.offset {
            _ if read.region != regions::fe::REGION => return self.rest.answer(read),
            dc_i_accumulator::OFFSET => 0,
            dc_q_accumulator::OFFSET => 1,
            _ => return self.rest.answer(read),
        };
        let commands = PbusCommand::of(read.history());
        let last = |selector: Selector, path: PbusPath| {
            let point = PbusCommand::from(ForceTest::new(PbusPoint::new(selector, path), 0));
            commands
                .iter()
                .rev()
                .find(|command| command.selector == point.selector && command.path == point.path)
                .map(|command| command.value)
        };
        let dco = [Selector::DcoA, Selector::DcoB];
        let offset = |path: PbusPath, cancel: [u16; 2]| {
            let code = dco.get(side).and_then(|selector| last(*selector, path));
            let cancel = cancel.get(side).copied().unwrap_or(0);
            code.map_or(0, |code| i32::from(code).wrapping_sub(i32::from(cancel)))
        };
        let raised = last(Selector::Bb, PbusPath::Second).is_some_and(|level| level != 0);
        let mut codes = offset(PbusPath::Second, self.second);
        if raised {
            codes = codes.wrapping_add(offset(PbusPath::First, self.first));
        }
        codes.wrapping_mul(self.scale).cast_unsigned()
    }
}

impl<A: Answers> Answers for EstimatorAnswers<A> {
    fn written(&self, _: &Write) {}

    fn answer(&self, read: &Read<'_>) -> u32 {
        use pac::fe::{
            dc_i_accumulator, dc_q_accumulator, estimator_control, estimator_ready_status,
            power_accumulator, signal_power_difference_i, signal_power_difference_q,
            signal_power_sum_i, signal_power_sum_q, word_08d0_opaque,
        };
        if read.region != regions::fe::REGION {
            return self.rest.answer(read);
        }
        let [i, q, power] = self.dc;
        let [sum_i, difference_i, difference_q, sum_q] = self.signal.at(read.earlier);
        let value = match read.offset {
            estimator_ready_status::OFFSET => {
                let ready = match self.ready {
                    EstimatorReady::After(reads) => {
                        read.since_write_of(estimator_control::OFFSET)
                            .unwrap_or(read.earlier)
                            >= reads
                    }
                    EstimatorReady::Never => false,
                    EstimatorReady::For(reads) => read.earlier < reads,
                };
                return if ready {
                    read.written() | estimator_ready_status::READY_MASK
                } else {
                    read.written() & !estimator_ready_status::READY_MASK
                };
            }
            word_08d0_opaque::OFFSET => {
                return if read.earlier < self.active {
                    read.written() | word_08d0_opaque::BITS_20_21_OPAQUE_MASK
                } else {
                    read.written() & !word_08d0_opaque::BITS_20_21_OPAQUE_MASK
                };
            }
            dc_i_accumulator::OFFSET => i,
            dc_q_accumulator::OFFSET => q,
            power_accumulator::OFFSET => power,
            signal_power_sum_i::OFFSET => sum_i,
            signal_power_difference_i::OFFSET => difference_i,
            signal_power_difference_q::OFFSET => difference_q,
            signal_power_sum_q::OFFSET => sum_q,
            _ => return self.rest.answer(read),
        };
        value.cast_unsigned()
    }
}

/// When a status reads ready: from which read of it after the last write
/// of its command word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadyAfter {
    /// From the read that follows this many reads since the command's
    /// last write.
    After(u32),
    /// Never.
    Never,
}

impl ReadyAfter {
    fn at(self, since: Option<u32>) -> bool {
        match self {
            Self::After(reads) => since.is_some_and(|since| since >= reads),
            Self::Never => false,
        }
    }
}

/// The power detector's SAR: its ready status ready as `ready` says from
/// the last write of the power detector's control (the conversion's
/// trigger), its sample reading `sample` of how many samples were read
/// before, and every other word as `rest` answers it.
#[derive(Clone, Copy, Debug)]
pub struct SarAnswers<A, S = fn(u32) -> u16> {
    /// When the SAR's status reads ready.
    pub ready: ReadyAfter,
    /// The sample of each read of the result, by the reads before it.
    pub sample: S,
    /// The answers of every other word.
    pub rest: A,
}

impl<A: Answers, S: Fn(u32) -> u16> Answers for SarAnswers<A, S> {
    fn written(&self, _: &Write) {}

    fn answer(&self, read: &Read<'_>) -> u32 {
        use pac::fe::{
            power_detector_control, power_detector_sar_control_status as status,
            power_detector_sar_result as result,
        };
        if read.region != regions::fe::REGION {
            return self.rest.answer(read);
        }
        match read.offset {
            status::OFFSET => {
                if self
                    .ready
                    .at(read.since_write_of(power_detector_control::OFFSET))
                {
                    read.written() | status::SAR_READY_MASK
                } else {
                    read.written() & !status::SAR_READY_MASK
                }
            }
            result::OFFSET => {
                let sample = u32::from((self.sample)(read.earlier));
                (read.written() & !result::SAR_SAMPLE_MASK)
                    | ((sample << result::SAR_SAMPLE_MASK.trailing_zeros())
                        & result::SAR_SAMPLE_MASK)
            }
            _ => self.rest.answer(read),
        }
    }
}

/// The TX DC comparators' word: ready as `ready` says from its own last
/// write (the measurement's trigger), its I and Q comparators reading
/// `comparators` of how many reads of the word came before, and every
/// other word as `rest` answers it.
#[derive(Clone, Copy, Debug)]
pub struct TxDcAnswers<A, C = fn(u32) -> [bool; 2]> {
    /// When the measurement reads ready.
    pub ready: ReadyAfter,
    /// The I and Q comparators of each read, by the reads before it.
    pub comparators: C,
    /// The answers of every other word.
    pub rest: A,
}

impl<A: Answers, C: Fn(u32) -> [bool; 2]> Answers for TxDcAnswers<A, C> {
    fn written(&self, _: &Write) {}

    fn answer(&self, read: &Read<'_>) -> u32 {
        use pac::fe::tx_dc_measurement_control_status as word;
        if read.region != regions::fe::REGION || read.offset != word::OFFSET {
            return self.rest.answer(read);
        }
        let [i, q] = (self.comparators)(read.earlier);
        let mut value = read.written()
            & !(word::MEASUREMENT_READY_MASK
                | word::I_COMPARATOR_HIGH_MASK
                | word::Q_COMPARATOR_HIGH_MASK);
        if self.ready.at(read.since_write) {
            value |= word::MEASUREMENT_READY_MASK;
        }
        if i {
            value |= word::I_COMPARATOR_HIGH_MASK;
        }
        if q {
            value |= word::Q_COMPARATOR_HIGH_MASK;
        }
        value
    }
}

/// PBUS's read result of the baseband's first path reading `first`, and
/// every other word as `rest` answers it.
#[derive(Clone, Copy, Debug)]
pub struct BasebandFirstResult<A> {
    /// The point's nine bits.
    pub first: u16,
    /// The other words' answers.
    pub rest: A,
}

impl<A: Answers> Answers for BasebandFirstResult<A> {
    fn written(&self, _: &Write) {}

    fn answer(&self, read: &Read<'_>) -> u32 {
        use pac::fe::read_result_0 as result;
        if read.region != regions::fe::REGION || read.offset != result::OFFSET {
            return self.rest.answer(read);
        }
        (self.rest.answer(read) & !result::BITS_9_17_OPAQUE_MASK)
            | ((u32::from(self.first) << result::BITS_9_17_OPAQUE_MASK.trailing_zeros())
                & result::BITS_9_17_OPAQUE_MASK)
    }
}

/// The SAR's result reading `sample` of the two codes last forced at the
/// second paths of DCO A and DCO B (none forced: 0), and every other word,
/// the SAR's ready included, as `rest` answers it.
#[derive(Clone, Copy, Debug)]
pub struct DcoSamples<A, S> {
    /// A conversion's result of the codes the hardware is forced to.
    pub sample: S,
    /// The other words' answers.
    pub rest: A,
}

impl<A: Answers, S: Fn([u16; 2]) -> u16> Answers for DcoSamples<A, S> {
    fn written(&self, _: &Write) {}

    fn answer(&self, read: &Read<'_>) -> u32 {
        use crate::radio::phy::pbus::{ForceTest, PbusPath, PbusPoint, Selector};
        use pac::fe::power_detector_sar_result as result;
        if read.region != regions::fe::REGION || read.offset != result::OFFSET {
            return self.rest.answer(read);
        }
        let forced = PbusCommand::of(read.history());
        let last = |selector| {
            let point = PbusCommand::from(ForceTest::new(
                PbusPoint::new(selector, PbusPath::Second),
                0,
            ));
            forced
                .iter()
                .rev()
                .find(|command| command.selector == point.selector && command.path == point.path)
                .map_or(0, |command| command.value)
        };
        let sample = u32::from((self.sample)([last(Selector::DcoA), last(Selector::DcoB)]));
        (self.rest.answer(read) & !result::SAR_SAMPLE_MASK)
            | ((sample << result::SAR_SAMPLE_MASK.trailing_zeros()) & result::SAR_SAMPLE_MASK)
    }
}

/// One access of the transmit calibration's words a run made, read from
/// its journal: the tone's first path and its stop, the power detector's
/// control, reference, SAR status and result, the TX DC measurement's
/// word and PBUS's mode word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransmitEvent {
    /// A write of the first tone path's control: its arm, the step its
    /// negated field holds, negated back, and the selector's upper byte.
    TonePath0 {
        /// The arm.
        armed: bool,
        /// The step.
        step: u8,
        /// The selector's upper byte: the selector over four.
        selector_high: u8,
    },
    /// A write of the tone selectors' word: each path's selector's lower
    /// two bits.
    ToneSelectors {
        /// The first path's.
        path_0: u8,
        /// The second path's.
        path_1: u8,
    },
    /// A write of the power detector's circuit mode (`LP_AON`).
    PowerDetectorCircuit(u8),
    /// A write of the tone's stop field.
    ToneStop(u8),
    /// A write of the power detector's control: its SAR trigger.
    SarTrigger(bool),
    /// A read of the SAR's ready status.
    SarReady,
    /// A read of the SAR's result.
    SarSample,
    /// A write of the power detector's reference code.
    Reference(u16),
    /// A write of the TX DC measurement's word: its enable and its start.
    TxDcMeasure {
        /// The measurement's enable.
        enable: bool,
        /// The measurement's start.
        start: bool,
    },
    /// A read of the TX DC measurement's word: its ready status or its
    /// comparators.
    TxDcRead,
    /// A write of PBUS's mode word: its work mode's enable.
    PbusMode {
        /// The work mode's enable.
        work: bool,
    },
}

impl TransmitEvent {
    /// The transmit events of `accesses`, in their order.
    pub fn of(accesses: &[oer_tools_test_journal::Access]) -> Vec<Self> {
        use oer_tools_test_journal::Direction;
        use pac::fe::{
            front_end_and_tone_stop_control as stop, mode, power_detector_control as control,
            power_detector_reference as reference, power_detector_sar_control_status as status,
            power_detector_sar_result as result, tone_path_0_control as path,
            tone_selector_control as selectors, tx_dc_measurement_control_status as tx_dc,
        };
        use pac::lp_aonclkrst::rtc_sar2_pwdet_cct as circuit;
        let field = |value: u32, mask: u32| (value & mask) >> mask.trailing_zeros();
        accesses
            .iter()
            .filter_map(|access| {
                let value = access.value;
                if access.region == regions::lp_aon_clkrst::REGION {
                    return (access.direction == Direction::Write
                        && access.offset == circuit::OFFSET)
                        .then(|| {
                            Self::PowerDetectorCircuit(field(
                                value,
                                circuit::RTC_SAR2_PWDET_CCT_MASK,
                            ) as u8)
                        });
                }
                if access.region != regions::fe::REGION {
                    return None;
                }
                Some(match (access.direction, access.offset) {
                    (Direction::Write, path::OFFSET) => Self::TonePath0 {
                        armed: value & path::TONE_ENABLE_OR_ARM_MASK != 0,
                        step: (field(value, path::NEGATED_STEP_OR_ATTENUATION_MASK) as u8)
                            .wrapping_neg(),
                        selector_high: field(value, path::SELECTOR_HIGH_MASK) as u8,
                    },
                    (Direction::Write, selectors::OFFSET) => Self::ToneSelectors {
                        path_0: field(value, selectors::PATH_0_SELECTOR_LOW_MASK) as u8,
                        path_1: field(value, selectors::PATH_1_SELECTOR_LOW_MASK) as u8,
                    },
                    (Direction::Write, stop::OFFSET) => {
                        Self::ToneStop(field(value, stop::BITS_0_1_OPAQUE_MASK) as u8)
                    }
                    (Direction::Write, control::OFFSET) => {
                        Self::SarTrigger(value & control::SAR_TRIGGER_MASK != 0)
                    }
                    (Direction::Read, status::OFFSET) => Self::SarReady,
                    (Direction::Read, result::OFFSET) => Self::SarSample,
                    (Direction::Write, reference::OFFSET) => {
                        Self::Reference(field(value, reference::REFERENCE_CODE_MASK) as u16)
                    }
                    (Direction::Write, tx_dc::OFFSET) => Self::TxDcMeasure {
                        enable: value & tx_dc::MEASUREMENT_ENABLE_MASK != 0,
                        start: value & tx_dc::MEASUREMENT_START_MASK != 0,
                    },
                    (Direction::Read, tx_dc::OFFSET) => Self::TxDcRead,
                    (Direction::Write, mode::OFFSET) => Self::PbusMode {
                        work: value & mode::WORK_MODE_ENABLE_MASK != 0,
                    },
                    _ => return None,
                })
            })
            .collect()
    }
}

/// One write of the calibration tone's words a run made, read from its
/// journal: what a tone's start and stop write, and nothing else. The
/// tone's two paths' arms, its stop field, the TX gain compensation's two
/// words and the DAC scale's two fields.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToneEvent {
    /// A write of the first tone path's control: its arm.
    Path0 {
        /// The arm.
        armed: bool,
    },
    /// A write of the second tone path's control: its arm.
    Path1 {
        /// The arm.
        armed: bool,
    },
    /// A write of the tone's stop field.
    Stop(u8),
    /// A write of the TX gain compensation's first word, whole.
    Compensation(u32),
    /// A write of the TX gain compensation's second word, whole.
    CompensationAux(u32),
    /// A write of the DAC scale's word: its two scale fields.
    DacScale {
        /// The field at bits 16 to 23.
        high: u8,
        /// The field at bits 8 to 15.
        low: u8,
    },
}

impl ToneEvent {
    /// The tone events of `accesses`, in their order.
    pub fn of(accesses: &[oer_tools_test_journal::Access]) -> Vec<Self> {
        use oer_tools_test_journal::Direction;
        use pac::fe::{
            dac_scale_control as dac, front_end_and_tone_stop_control as stop,
            tone_path_0_control as path_0, tone_path_1_control as path_1,
            tx_gain_compensation as compensation, tx_gain_compensation_aux as compensation_aux,
        };
        let field = |value: u32, mask: u32| (value & mask) >> mask.trailing_zeros();
        accesses
            .iter()
            .filter(|access| {
                access.region == regions::fe::REGION && access.direction == Direction::Write
            })
            .filter_map(|access| {
                let value = access.value;
                Some(match access.offset {
                    path_0::OFFSET => Self::Path0 {
                        armed: value & path_0::TONE_ENABLE_OR_ARM_MASK != 0,
                    },
                    path_1::OFFSET => Self::Path1 {
                        armed: value & path_1::TONE_ENABLE_OR_ARM_MASK != 0,
                    },
                    stop::OFFSET => Self::Stop(field(value, stop::BITS_0_1_OPAQUE_MASK) as u8),
                    compensation::OFFSET => Self::Compensation(value),
                    compensation_aux::OFFSET => Self::CompensationAux(value),
                    dac::OFFSET => Self::DacScale {
                        high: field(value, dac::BITS_16_23_OPAQUE_MASK) as u8,
                        low: field(value, dac::BITS_8_15_OPAQUE_MASK) as u8,
                    },
                    _ => return None,
                })
            })
            .collect()
    }
}

/// One write of the IQ calibrations' words a run made, read from its
/// journal: either IQ correction word, with its two coefficients as their
/// fields hold them (signed) and its two modes, or the first tone path's
/// control with its mismatch mode and polarity image.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IqEvent {
    /// A write of the TX IQ's correction word.
    TxCorrection {
        /// The gain coefficient: six bits, signed.
        gain: i8,
        /// The phase coefficient: seven bits, signed.
        phase: i8,
        /// The low mode bit.
        low: bool,
        /// The high mode bit.
        high: bool,
    },
    /// A write of the RX IQ's correction word.
    RxCorrection {
        /// The gain coefficient: six bits, signed.
        gain: i8,
        /// The phase coefficient: seven bits, signed.
        phase: i8,
        /// The low mode bit.
        low: bool,
        /// The high mode bit.
        high: bool,
    },
    /// A write of the first tone path's control: its mismatch mode (bits
    /// 19 to 21) and its polarity image.
    ToneMismatch {
        /// The mismatch mode.
        mode: u8,
        /// The polarity image.
        polarity: u8,
    },
}

impl IqEvent {
    /// The IQ events of `accesses`, in their order.
    pub fn of(accesses: &[oer_tools_test_journal::Access]) -> Vec<Self> {
        use oer_tools_test_journal::Direction;
        use pac::fe::{
            iq_correction_aux as tx, iq_correction_control as rx, tone_path_0_control as path,
        };
        let field = |value: u32, mask: u32| (value & mask) >> mask.trailing_zeros();
        // A field of `width` bits, sign-extended.
        let signed = |value: u32, mask: u32| {
            let width = mask.count_ones();
            ((field(value, mask) << (32 - width)) as i32 >> (32 - width)) as i8
        };
        accesses
            .iter()
            .filter(|access| {
                access.region == regions::fe::REGION && access.direction == Direction::Write
            })
            .filter_map(|access| {
                let value = access.value;
                Some(match access.offset {
                    tx::OFFSET => Self::TxCorrection {
                        gain: signed(value, tx::TX_IQ_GAIN_COEFFICIENT_MASK),
                        phase: signed(value, tx::TX_IQ_PHASE_COEFFICIENT_MASK),
                        low: value & tx::TX_IQ_CORRECTION_MODE_LOW_MASK != 0,
                        high: value & tx::TX_IQ_CORRECTION_MODE_HIGH_MASK != 0,
                    },
                    rx::OFFSET => Self::RxCorrection {
                        gain: signed(value, rx::RX_IQ_GAIN_COEFFICIENT_MASK),
                        phase: signed(value, rx::RX_IQ_PHASE_COEFFICIENT_MASK),
                        low: value & rx::RX_IQ_CORRECTION_MODE_LOW_MASK != 0,
                        high: value & rx::RX_IQ_CORRECTION_MODE_HIGH_MASK != 0,
                    },
                    path::OFFSET => Self::ToneMismatch {
                        mode: field(value, path::BITS_19_21_OPAQUE_MASK) as u8,
                        polarity: field(value, path::TXIQ_POLARITY_IMAGE_MASK) as u8,
                    },
                    _ => return None,
                })
            })
            .collect()
    }
}
