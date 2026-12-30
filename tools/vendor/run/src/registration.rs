//! The registration: the library's `register_chipv7_phy` run over the ROM,
//! given ESP-IDF's default `init_data` and a zeroed `cal_data`, against our
//! `register_state`, each on a journal of its own over the same models.

use core::cell::Cell;
use oer_analysis_journal_run::{
    image::{Image, LoadError},
    planes::{self, Mark, Viewed},
    run,
};
use oer_analysis_riscv_execute::{Contents, Reg, Segment};
use oer_ip_espressif_fe_model::estimator::{
    Accumulators, DcoCodes, Estimator, EstimatorScript, Readiness, Signal,
};
use oer_ip_espressif_fe_model::frequency::FrequencyReadiness;
use oer_ip_espressif_fe_model::frequency::FrequencySynthesizer;
use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_ip_espressif_fe_model::power_detector::Conversion;
use oer_ip_espressif_fe_model::power_detector::Samples;
use oer_ip_espressif_fe_model::power_detector::Sar;
use oer_ip_espressif_fe_model::power_detector::SarScript;
use oer_ip_espressif_fe_model::transmit_dc_offset::{
    Comparator, Measurement, TxDcMeasurement, TxDcScript,
};
use oer_ip_espressif_tsens_driver::TemperatureSensor;
use oer_portable_machine_model::JournalPlaces;
use oer_portable_machine_model::{Answers, EntryIndex, JournalLog, Region, RunInstant, offset};
use oer_portable_values_address_space::{Address as ImageAddress, Image as Space, Offset};
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    NoopPhyObserver, PhyConfig, PhyState, fault::PhyFault, register_state,
};
use oer_soc_espressif_esp32s31_hal::analog_i2c;
use oer_soc_espressif_esp32s31_hal::analog_i2c::Address;
use oer_soc_espressif_esp32s31_hal::{
    radio::clocks::WithCalibration,
    radio::owner::{CalibrationAccess, SensedHardware},
};
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::AnalogAsWritten;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::AnalogMaster;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::AnalogSpace;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::HostScript;
use oer_soc_espressif_esp32s31_ip_modem_syscon_model::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::radio::stand;
use oer_soc_espressif_esp32s31_testing_radio::with_hardware_and_sensor;

use crate::ours::{Counting, to_end};
use crate::within::Within;

/// The library's function.
pub const FUNCTION: &str = "register_chipv7_phy";
/// Ours, by its path.
pub const PROCEDURE: &str = "oer_soc_espressif_esp32s31_drivers_radio_phy::register_state";

/// The names the library calls that neither it nor the ROM defines, each
/// at an address no segment holds.
pub const OUTSIDE: [(&str, ImageAddress<Space>); 3] = [
    ("phy_printf", ImageAddress::new(0xfffe_0000)),
    ("sprintf", ImageAddress::new(0xfffe_0010)),
    ("rtc_clk_xtal_freq_get", ImageAddress::new(0xfffe_0020)),
];

/// `rtc_clk_xtal_freq_get`'s answer: the crystal's frequency in MHz, as
/// `soc_xtal_freq_t` names it.
///
/// SOURCE: the register model's `XTAL` (ESP-IDF 4d80c1b2
/// `soc/esp32s31/include/soc/clk_tree_defs.h:126`, `SOC_XTAL_FREQ_40M =
/// 40`, the enum's value in MHz).
const XTAL_MHZ: u32 = oer_soc_espressif_esp32s31_hal::clock_sources::XTAL.get() / 1_000_000;

/// The calls of [`OUTSIDE`] the run answers: `rtc_clk_xtal_freq_get`.
const ANSWERED: [(ImageAddress<Space>, run::Answered); 1] =
    [(OUTSIDE[2].1, run::Answered::By(XTAL_MHZ))];

/// The address given as `init_data`, where the table lies as constants.
pub const INIT_DATA: ImageAddress<Space> = ImageAddress::new(0xfffc_0000);
/// The address given as `cal_data`, where its zeroed bytes lie as data.
pub const CAL_DATA: ImageAddress<Space> = ImageAddress::new(0xfffc_8000);
/// `cal_data`'s length.
///
/// SOURCE: ESP-IDF `components/esp_phy/include/esp_phy_init.h`,
/// `esp_phy_calibration_data_t`: `version[4]`, `mac[6]`, `opaque[1894]`.
pub const CAL_DATA_BYTES: usize = 4 + 6 + 1894;
/// The bytes after each of the two addresses a stop is named by.
const ARGUMENT_BYTES: u32 = 0x8000;
/// `cal_mode`: a full calibration.
///
/// SOURCE: ESP-IDF `components/esp_phy/include/esp_phy_init.h`,
/// `esp_phy_calibration_mode_t`: `PHY_RF_CAL_FULL = 0x00000002`.
pub const PHY_RF_CAL_FULL: u32 = 2;

/// The arguments: `init_data`, `cal_data`, `cal_mode`.
///
/// SOURCE: ESP-IDF `components/esp_phy/include/esp_private/phy.h`,
/// `int register_chipv7_phy(const esp_phy_init_data_t* init_data,
/// esp_phy_calibration_data_t *cal_data, esp_phy_calibration_mode_t
/// cal_mode)`.
pub const ARGUMENTS: [(Reg, u32); 3] = [
    (Reg::A0, INIT_DATA.get()),
    (Reg::A1, CAL_DATA.get()),
    (Reg::constant::<12>(), PHY_RF_CAL_FULL),
];

/// The analog registers as written, but two reads that end a wait, each
/// read as the hardware reads it once ready:
///
/// - the SDM's sample reads stable, the analog supply settled. SOURCE: rev0
///   ROM `phy_wait_i2c_sdm_stable` samples the byte until it reads the PHY
///   crate's `PHY_I2C_SDM_STABLE_VALUE`, or until the MAC's microsecond
///   counter has moved 9 999 µs, a counter the models do not move: without
///   this answer the wait has no end;
/// - the RFPLL charge pump's status reads locked, its result field as
///   written. SOURCE: rev0 ROM `phy_rfpll_chgp_cal` reads the lock status
///   up to 100 times, 20 µs apart, and prints when it never sees it
///   (`CHARGE_PUMP_POLL` in the PHY crate).
pub struct Settled {
    space: AnalogAsWritten,
    /// The reads of either, since the last write to the space, that find it not there yet.
    unsettled: u32,
    /// Those reads so far.
    reads: Cell<u32>,
}

impl Settled {
    /// Over `space`, each there behind `unsettled` reads.
    pub const fn behind(unsettled: u32, space: AnalogAsWritten) -> Self {
        Self {
            space,
            unsettled,
            reads: Cell::new(0),
        }
    }

    /// Whether this read of one of the two finds it there.
    fn is_there(&self) -> bool {
        let earlier = self.reads.get();
        self.reads.set(earlier.saturating_add(1));
        earlier >= self.unsettled
    }
}

impl AnalogSpace for Settled {
    fn written(&self, address: Address, byte: u8, now: RunInstant) {
        self.reads.set(0);
        self.space.written(address, byte, now);
    }

    fn answer(&self, address: Address, now: RunInstant) -> u8 {
        use analog_i2c::rfpll::charge_pump_lock_status::{ADDRESS, CHARGE_PUMP_LOCK_STATUS};
        let byte = self.space.answer(address, now);
        if address == analog_i2c::sdm::update_enable::UPDATE_ENABLE.address() {
            let stable = oer_soc_espressif_esp32s31_drivers_radio_phy::PHY_I2C_SDM_STABLE_VALUE;
            if self.is_there() { stable } else { !stable }
        } else if address == ADDRESS {
            CHARGE_PUMP_LOCK_STATUS
                .place(u8::from(self.is_there()))
                .map_or(byte, |locked| locked.apply(byte))
        } else {
            byte
        }
    }
}

/// The eFuse block, which `phy_get_mac_addr` reads for the station's MAC
/// address: on the journal, reading zero, a block never programmed. The
/// address is a per-chip value; the run keeps what it read and compares
/// nothing that follows from it.
const EFUSE: Region = oer_soc_espressif_esp32s31_testing_models::regions::efuse::REGION;

/// The models' type.
pub type Devices = PhyDevices<FromFacts, Settled>;

/// What the devices measure in a comparison. Each answers by what it was given and not by how often
/// it was read, for the two sides read a word unequally often where a pair says so.
#[derive(Clone, Copy, Debug, Eq, PartialEq, clap::ValueEnum)]
pub enum World {
    /// Every measurement reads zero.
    Still,
    /// Every measurement moves with the codes that a calibration forces, or has a value of its own,
    /// of either sign: the searches come to an end inside their range, and what is computed of a
    /// measurement shows. Made up for the comparison but for the power detector's curve ([`Detector`]).
    Moving,
    /// As [`Self::Moving`], the power detector's least further than a spacing from the search's start:
    /// there the two sides part by a decision (the pair `txdc-search` says which).
    Far,
}

impl World {
    /// The worlds that every comparison is made in, once a day.
    pub const DAILY: [Self; 2] = [Self::Still, Self::Moving];

    /// Its name in the table.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Still => "still",
            Self::Moving => "moving",
            Self::Far => "far",
        }
    }

    /// Made up: more than one read each, and no length that a side gives up at.
    const fn takes(self) -> Takes {
        match self {
            Self::Still => Takes {
                pbus: 0,
                analog: 0,
                settling: 0,
                synthesizer: 0,
                detector: 0,
                estimator: 0,
                tx_dc: 0,
            },
            Self::Moving | Self::Far => Takes {
                pbus: 2,
                analog: 3,
                settling: 2,
                synthesizer: 4,
                detector: 2,
                estimator: 3,
                tx_dc: 2,
            },
        }
    }

    const fn detector(self) -> Detector {
        match self {
            Self::Still => Detector::Quiet,
            Self::Moving => Detector::Near,
            Self::Far => Detector::Far,
        }
    }

    const fn estimator(self) -> EstimatorScript {
        match self {
            Self::Still => EstimatorScript::QUIET,
            Self::Moving | Self::Far => MOVING_ESTIMATOR,
        }
    }

    const fn tx_dc(self) -> TxDcScript {
        match self {
            Self::Still => TxDcScript::QUIET,
            Self::Moving | Self::Far => MOVING_TX_DC,
        }
    }
}

/// How long each device takes: the reads of its status that find it busy behind what started it. Counted in reads and
/// not in time, for the two sides' clocks move otherwise; and the hold that a side makes between them is its own.
struct Takes {
    /// PBUS, behind a force test.
    pbus: u32,
    /// A host of the analog bus, behind a command.
    analog: u32,
    /// The analog supply's settling and the charge pump's lock.
    settling: u32,
    /// The frequency synthesizer, behind a channel's switch.
    synthesizer: u32,
    /// The power detector's conversion.
    detector: u32,
    /// The receive estimator's measurement.
    estimator: u32,
    /// The TX DC's measurement.
    tx_dc: u32,
}

/// A receiver whose offset lies a little off the middle of each DCO's range, on either side of it, and a
/// signal whose two halves have not one sign.
const MOVING_ESTIMATOR: EstimatorScript = EstimatorScript {
    accumulators: Accumulators::OfDcos(moving_offset),
    signal: Signal::Constant([0x5000, -0x140, 0x230, 0x4e00]),
    ..EstimatorScript::QUIET
};

/// The accumulators of a receiver whose offset the codes 248 and 263 of the first paths cancel with the
/// second paths at their middle, 256, or as much less at either as the other has more.
///
/// A calibration divides them by its window and by 64. So a code of a first path is about 16 of its units
/// and one of a second path 4: more than it lets be and less than its smallest shift keeps, so that a
/// search's last steps are of one code.
fn moving_offset(codes: DcoCodes) -> [i32; 3] {
    const FIRST: i32 = 1 << 22;
    const SECOND: i32 = 1 << 20;
    let off = |codes: [u16; 2], side: usize, cancels: i32, weight: i32| {
        let code = codes.get(side).copied().map_or(0, i32::from);
        code.saturating_sub(cancels).saturating_mul(weight)
    };
    let left = |side, cancels| {
        off(codes.first, side, cancels, FIRST).saturating_add(off(codes.second, side, 256, SECOND))
    };
    [left(0, 248), left(1, 263), 0x0080_0000]
}

/// A transmitter whose offset the codes 262 and 251 cancel.
const MOVING_TX_DC: TxDcScript = TxDcScript {
    i: Comparator::OfDcos(|[a, _]| a > 262),
    q: Comparator::OfDcos(|[_, b]| b > 251),
    ..TxDcScript::QUIET
};

/// What the power detector reads in a comparison: every sample zero, or
/// a parabola over the DCO codes PBUS forced, its least a little or more
/// than a spacing from the TX DC search's start (256 at the registration).
///
/// SOURCE (the parabola's floor and curvature):
/// HW_S31_TX_DC_DENSE_SCAN_20261212, floor about 1 646, 0.182 a code
/// squared.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Detector {
    /// Every sample zero.
    Quiet,
    /// The least at 261 and 253: within a spacing of the start.
    Near,
    /// The least at 276 and 239: beyond a spacing from the start.
    Far,
}

impl Detector {
    /// The SAR's script.
    pub fn script(self) -> SarScript {
        let samples = match self {
            Self::Quiet => return SarScript::QUIET,
            Self::Near => Samples::OfDcos(near),
            Self::Far => Samples::OfDcos(far),
        };
        SarScript {
            ready: Conversion::After(0),
            samples,
        }
    }
}

/// The detector's reading of codes `[a, b]` over a bowl whose least is at
/// `least`: the floor and 0.182 a code squared from it, rounded.
fn bowl([a, b]: [u16; 2], least: [u16; 2]) -> u16 {
    let [first, second] = least;
    let squared = |code: u16, least: u16| u32::from(code.abs_diff(least)).pow(2);
    let rise = squared(a, first)
        .saturating_add(squared(b, second))
        .saturating_mul(182)
        .saturating_add(500)
        / 1_000;
    u16::try_from(rise.saturating_add(1_646)).unwrap_or(u16::MAX)
}

fn near(codes: [u16; 2]) -> u16 {
    bowl(codes, [261, 253])
}

fn far(codes: [u16; 2]) -> u16 {
    bowl(codes, [276, 239])
}

/// The models: the Wi-Fi baseband enabled, the analog registers behind a power cycle; the measurements, and how long
/// each device takes, as `world` says.
pub fn devices(world: World) -> Devices {
    let takes = world.takes();
    let mut devices = PhyDevices::with_analog(
        PbusScript::BusyReads(takes.pbus),
        WifiBaseband::Enabled,
        AnalogMaster::new(
            HostScript::BusyReads(takes.analog),
            Settled::behind(takes.settling, behind_a_power_cycle()),
        ),
        FromFacts,
    );
    devices.fe.frequency =
        FrequencySynthesizer::with_readiness(0, FrequencyReadiness::After(takes.synthesizer));
    devices.fe.sar = Sar::new(SarScript {
        ready: Conversion::After(takes.detector),
        ..world.detector().script()
    });
    devices.fe.estimator = Estimator::new(EstimatorScript {
        ready: Readiness::After(takes.estimator),
        ..world.estimator()
    });
    devices.fe.tx_dc = TxDcMeasurement::new(TxDcScript {
        ready: Measurement::After(takes.tx_dc),
        ..world.tx_dc()
    });
    devices
}

/// The analog registers of a chip that no registration has run on since its power came, but for zero where nothing
/// was read there: the sensor's range, and the crystal's duty, which the vendor's search begins at.
///
/// SOURCE: HW_S31_CRYSTAL_DUTY_POWERS_20261229 (63 behind each of ten power cycles).
fn behind_a_power_cycle() -> AnalogAsWritten {
    let space = AnalogAsWritten::behind_the_sensor_s_power_on();
    space.written(
        analog_i2c::ulp_bod::xtal_duty_initial::ADDRESS,
        63,
        RunInstant::from_micros(0),
    );
    space
}

/// `image` given the two tables: `init_data` as constants, `cal_data`
/// zeroed as data, a full calibration's input with no data kept before.
///
/// # Errors
///
/// A table shares an address with the image.
pub fn give(image: &mut Image, init_data: [u8; crate::init_data::LENGTH]) -> Result<(), LoadError> {
    image.give(Segment::new(
        INIT_DATA,
        Contents::ReadOnly(init_data.to_vec()),
    ))?;
    image.give(Segment::new(
        CAL_DATA,
        Contents::Data(vec![0; CAL_DATA_BYTES]),
    ))
}

/// What an address the run stopped at is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Owner {
    /// `init_data`'s byte at this offset.
    InitData(Within),
    /// `cal_data`'s byte at this offset.
    CalData(Within),
    /// A name of [`OUTSIDE`].
    Outside(&'static str),
    /// Nothing the run was given.
    Nothing,
}

/// What `address` is.
pub fn owner(address: ImageAddress<Space>) -> Owner {
    let within = |base: ImageAddress<Space>| Within::of(address, base, ARGUMENT_BYTES);
    if let Some(offset) = within(INIT_DATA) {
        return Owner::InitData(offset);
    }
    if let Some(offset) = within(CAL_DATA) {
        return Owner::CalData(offset);
    }
    OUTSIDE
        .iter()
        .find(|&&(_, at)| at == address)
        .map_or(Owner::Nothing, |&(name, _)| Owner::Outside(name))
}

/// Our side's end: what its procedure returned or its failure, each as
/// the report prints it, or none where it did not end within its polls.
pub type OursEnded = Option<Result<String, String>>;

/// What the two sides left: of a second entry, what it made after the
/// registration.
pub struct Compared {
    /// Our side's end.
    pub ours: OursEnded,
    pub ours_view: Vec<Viewed>,
    /// Our models' state at the entry's start and at its end.
    pub ours_state: (State, State),
    pub vendor: run::Run,
    pub vendor_view: Vec<Viewed>,
    /// The vendor's models' state at the entry's start and at its end.
    pub vendor_state: (State, State),
    /// Each side's entries, where the comparison splits the entry by the
    /// procedures its parent calls.
    pub split: Option<crate::procedures::Sides>,
    /// Each call the vendor's run marked, by its record entry: where the
    /// comparison cuts the vendor's record into procedures.
    pub vendor_calls: Vec<(EntryIndex, ImageAddress<Space>)>,
    /// Each side's record at the bus's level, by which a pair's call is
    /// compared.
    pub ours_bus: crate::pairs::Bus,
    pub vendor_bus: crate::pairs::Bus,
    /// Each call of a pair's function, by its record entries: where the
    /// pair's expectation stands ([`crate::standing`]).
    pub vendor_paired: Vec<crate::pairs::Extent>,
    /// What ours made before the compared part and after its last entry, as steps: where a pair's
    /// operation stands that ours makes ahead of it.
    pub ours_before: Vec<crate::pairs::Step>,
}

/// What a side's models hold at its end: each journal memory's words (the
/// MMIO registers as the run left them) and each analog register written
/// behind the bus, with its last byte.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct State {
    pub memories: Vec<(Region, Vec<u32>)>,
    pub analog: Vec<(Address, u8)>,
}

/// The state `log`'s models hold.
pub fn state(log: &JournalLog<Devices, Mark>) -> State {
    State {
        memories: log.memories(),
        analog: log.answers().analog.space().space.written_bytes(),
    }
}

/// The state of `log`'s models over the analog register file alone.
pub fn state_as_written<A: Answers>(log: &JournalLog<PhyDevices<A>, Mark>) -> State {
    State {
        memories: log.memories(),
        analog: log.answers().analog.space().written_bytes(),
    }
}

/// The polls a future of ours is given to end: every wait of ours ends at
/// once on the journal, and nothing yields.
pub const POLLS: u32 = 1_000;

/// What every word that no model answers holds as a comparison begins.
///
/// A bit that one side clears and the other keeps shows from ones alone, and one that it sets from zeros alone.
#[derive(Clone, Copy, Debug, Eq, PartialEq, clap::ValueEnum)]
pub enum Start {
    Zeros,
    Ones,
}

impl Start {
    /// Both, for the daily table.
    pub const EVERY: [Self; 2] = [Self::Zeros, Self::Ones];

    /// Its name in the table.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Zeros => "zeros",
            Self::Ones => "ones",
        }
    }

    /// The word.
    pub const fn fill(self) -> u32 {
        match self {
            Self::Zeros => 0,
            Self::Ones => u32::MAX,
        }
    }
}

/// The fields that a registration finds at zero, whatever the rest of the words hold.
///
/// - The measurement of the TX DC, the estimator's and the two transmit clocks: a failed registration of ours alone
///   leaves one on, and ours writes them, where the vendor keeps what he finds. What each does from ones is the
///   pair `open-i2c-xpd`'s (item 5 there).
/// - The RX DC offset's control: zero at every point where a stand run read it, and ours writes zero where the vendor
///   writes back what he read. SOURCE: HW_S31_RX_DCO_CONTROL_ZERO_20261203. From ones it is the pairs' `dco-*`.
fn found_at_zero() -> [(Offset, u32); 4] {
    use oer_ip_espressif_fe_block::registers::{
        estimator_control as estimator, status_clock_force as force,
        tx_dc_measurement_control_status as tx_dc,
    };
    [
        (
            offset!(tx_dc::OFFSET),
            tx_dc::MEASUREMENT_ENABLE_MASK | tx_dc::MEASUREMENT_START_MASK,
        ),
        (
            offset!(estimator::OFFSET),
            estimator::MEASUREMENT_START_MASK | estimator::ESTIMATOR_ENABLE_MASK,
        ),
        (offset!(force::OFFSET), force::TX_CLOCK_ENABLE_PAIR_MASK),
        (
            crate::pairs::dco_control::CONTROL,
            crate::pairs::dco_control::FIELD,
        ),
    ]
}

/// The journal of one side: the models, the PHY's blocks and the eFuse
/// block, from `start`.
pub fn journal(world: World, start: Start) -> JournalLog<Devices, Mark> {
    let log = JournalLog::marked(devices(world));
    stand(&log, start.fill());
    log.block(EFUSE, start.fill());
    log.lend(
        oer_soc_espressif_esp32s31_testing_models::regions::fe::Instance,
        |words| {
            for (offset, bits) in found_at_zero() {
                words.put(offset, bits, 0);
            }
        },
    );
    log
}

/// Our registration, `register_state`, over `hardware`, `state` made
/// fresh, its waits on `counter`: the channel it tuned.
pub async fn ours<
    R: CalibrationAccess + oer_soc_espressif_esp32s31_hal::radio::owner::SensorAccess,
    A: oer_portable_machine_model::Answers,
>(
    counter: &Counting<'_, A>,
    hardware: &mut R,
    state: &mut PhyState,
) -> Result<oer_soc_espressif_esp32s31_drivers_radio_phy::ChannelRequest, PhyFault> {
    register_state::<_, _>(counter, hardware, state, NoopPhyObserver).await
}

/// The vendor's calls taken in `image`: the hold, the answered names and the
/// functions the pairs hold.
pub fn calls<'c>(
    image: &'c Image,
    hold: Option<ImageAddress<Space>>,
    paired: &'c [ImageAddress<Space>],
) -> run::Calls<'c> {
    run::Calls {
        hold,
        answered: &ANSWERED,
        marked: &[],
        paired,
        weak: image.weak(),
    }
}

/// The hold of the sensor's power-on, asked of `counter`, as the image's composition gives it.
pub fn settle_the_sensor<A: oer_portable_machine_model::Answers>(counter: &Counting<'_, A>) {
    oer_soc_espressif_esp32s31_drivers_radio_phy::wait::short_settle(
        counter,
        oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::SAR_I2C_RESET_SETTLE,
    );
}

/// The PHY's registers beside the temperature sensor, which its driver took and powered for a
/// registration on the same journal first, as the image's composition does; its hold is `settle`,
/// on the run's clock, and it goes off after `run`. `run` is told the count of the
/// journal's entries when the power-on began, behind the sensor's take, and marks the part it
/// compares itself.
pub fn with_powered_sensor<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    settle: impl FnOnce(),
    run: impl FnOnce(usize, &mut SensedHardware<'_, JournalPlaces<'l, A, M>, WithCalibration>) -> R,
) -> R {
    with_hardware_and_sensor(log, |hardware, sensor, supply| {
        let mut sensor = TemperatureSensor::take(sensor, supply);
        let power_on = log.entries().len();
        let mut powered = sensor.power_on(settle, log);
        // The vendor's run has no wait here, and the models need none.
        let Ok(mut settled) = powered.settled_by(log, |_| Ok::<_, core::convert::Infallible>(()));
        run(
            power_on,
            &mut SensedHardware::new(hardware, settled.reader()),
        )
    })
}

/// The PHY's registers beside the temperature sensor, which its driver switched off and powered
/// again on the same journal, as the owner of the closed RF does before it wakes it. `run` and
/// `settle` are [`with_powered_sensor`]'s.
pub fn with_sensor_on_again<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    settle: impl FnOnce(),
    run: impl FnOnce(usize, &mut SensedHardware<'_, JournalPlaces<'l, A, M>, WithCalibration>) -> R,
) -> R {
    with_hardware_and_sensor(log, |hardware, sensor, supply| {
        // Its take writes the switch-off.
        let mut sensor = TemperatureSensor::take(sensor, supply);
        let power_on = log.entries().len();
        let mut powered = sensor.power_on(settle, log);
        // The vendor's run has no wait here, and the models need none.
        let Ok(mut settled) = powered.settled_by(log, |_| Ok::<_, core::convert::Infallible>(()));
        run(
            power_on,
            &mut SensedHardware::new(hardware, settled.reader()),
        )
    })
}

/// The vendor's functions whose calls cut the registration's record into
/// procedures: the registration, its two procedures that call most (the
/// RF's set-up and the baseband's), and theirs of more than a thousand
/// accesses.
pub const PARENTS: [&str; 10] = [
    "register_chipv7_phy",
    "phy_rf_init",
    "phy_bb_init",
    "phy_xtal_duty_cal_init",
    "phy_tx_cap_init",
    "phy_tx_pwctrl_init",
    "phy_txiq_cal_init",
    "phy_bt_tx_gain_init",
    "phy_rxiq_cal_init",
    "phy_set_rx_gain_table",
];

/// The extents of `names` in `image` (each function's first address and
/// the one past its end), those it has.
pub fn extents(image: &Image, names: &[&str]) -> Vec<(ImageAddress<Space>, ImageAddress<Space>)> {
    names
        .iter()
        .filter_map(|name| {
            let start = image.function(name)?;
            image
                .function_at(start)
                .map(|function| (start, function.end))
        })
        .collect()
}

/// Both sides: ours, then `register_chipv7_phy` at `entry` of `image`,
/// each call to `hold` taken as `ets_delay_us`, the measurements as
/// `world` says, from `start`.
pub fn compare(
    image: &Image,
    entry: ImageAddress<Space>,
    hold: Option<ImageAddress<Space>>,
    (world, start): (World, Start),
) -> Compared {
    let ours_log = journal(world, start);
    // The sensor's owner powers it before the registration, as the image's
    // composition does before `register`: its power-on lies before the
    // compared part of our record, its switch-off after it.
    let mut power_on = 0;
    let mut part = 0..0;
    let mut ours_start = State::default();
    let mut ours_end = State::default();
    let ours = {
        let counter = Counting::new(&ours_log);
        let mut phy = PhyState::new(PhyConfig::production());
        with_powered_sensor(
            &ours_log,
            || settle_the_sensor(&counter),
            |began, hardware| {
                power_on = began;
                part.start = ours_log.entries().len();
                ours_start = state(&ours_log);
                let ended = to_end(ours(&counter, hardware, &mut phy), POLLS).map(|ended| {
                    ended
                        .map(|_tuned| "registered".to_owned())
                        .map_err(|failed| format!("{failed:?}"))
                });
                part.end = ours_log.entries().len();
                ours_end = state(&ours_log);
                ended
            },
        )
    };
    let vendor_log = journal(world, start);
    let vendor_start = state(&vendor_log);
    let parents = extents(image, &PARENTS);
    let standing = crate::pairs::standing(image, start.fill());
    let paired: Vec<_> = standing.iter().map(|(at, _)| *at).collect();
    let vendor = run::run(
        image,
        entry,
        &ARGUMENTS,
        run::Calls {
            marked: &parents,
            ..calls(image, hold, &paired)
        },
        &vendor_log,
    );
    let ours_all = ours_log.entries();
    let ours_before = crate::pairs::steps(ours_all.get(power_on..part.start).unwrap_or_default());
    let ours_entries = ours_all.get(part).unwrap_or_default().to_vec();
    let vendor_entries = vendor_log.entries();
    let (ours_view, vendor_view) = (planes::view(&ours_entries), planes::view(&vendor_entries));
    let vendor_paired = crate::pairs::extents(&vendor_entries, &standing, "register_chipv7_phy");
    let vendor_end = crate::standing::reordered(
        state(&vendor_log),
        &vendor_start,
        &crate::pairs::numbered_steps(&vendor_entries),
        &vendor_paired,
    );
    Compared {
        ours,
        ours_before,
        ours_state: (ours_start, ours_end),
        vendor,
        vendor_state: (vendor_start, vendor_end),
        split: None,
        vendor_calls: crate::blocks::calls(&vendor_entries),
        ours_bus: crate::pairs::Bus::of(&ours_entries),
        vendor_bus: crate::pairs::Bus::of(&vendor_entries),
        vendor_paired,
        ours_view,
        vendor_view,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settled_devices_answer_stable_and_locked_and_the_rest_as_written() {
        use analog_i2c::rfpll::charge_pump_lock_status::{ADDRESS, CHARGE_PUMP_LOCK_STATUS};
        let space = Settled::behind(0, AnalogAsWritten::behind_the_sensor_s_power_on());
        let sdm = analog_i2c::sdm::update_enable::UPDATE_ENABLE.address();
        assert_eq!(
            space.answer(sdm, oer_portable_machine_model::RunInstant::from_micros(0)),
            oer_soc_espressif_esp32s31_drivers_radio_phy::PHY_I2C_SDM_STABLE_VALUE
        );
        space.written(
            sdm,
            0x11,
            oer_portable_machine_model::RunInstant::from_micros(0),
        );
        assert_eq!(
            space.answer(sdm, oer_portable_machine_model::RunInstant::from_micros(1)),
            oer_soc_espressif_esp32s31_drivers_radio_phy::PHY_I2C_SDM_STABLE_VALUE,
            "a write does not unsettle the sample"
        );
        // The lock status: its lock bit set, every other bit as written.
        let unlocked = CHARGE_PUMP_LOCK_STATUS
            .place(0)
            .expect("one bit")
            .apply(0xff);
        space.written(
            ADDRESS,
            unlocked,
            oer_portable_machine_model::RunInstant::from_micros(0),
        );
        assert_eq!(
            space.answer(
                ADDRESS,
                oer_portable_machine_model::RunInstant::from_micros(0)
            ),
            0xff
        );
        space.written(
            ADDRESS,
            0,
            oer_portable_machine_model::RunInstant::from_micros(0),
        );
        assert_eq!(
            space.answer(
                ADDRESS,
                oer_portable_machine_model::RunInstant::from_micros(0)
            ),
            CHARGE_PUMP_LOCK_STATUS.place(1).expect("one bit").apply(0)
        );
        // Another address reads as written.
        let other = analog_i2c::rfpll::charge_pump_calibration_enable::ADDRESS;
        space.written(
            other,
            0x2a,
            oer_portable_machine_model::RunInstant::from_micros(0),
        );
        assert_eq!(
            space.answer(
                other,
                oer_portable_machine_model::RunInstant::from_micros(0)
            ),
            0x2a
        );
    }

    #[test]
    fn a_stop_s_address_is_named_by_what_the_run_was_given() {
        // A word of the tests, as the run's address.
        let at = |base: ImageAddress<Space>, from: i64| {
            ImageAddress::new(u32::try_from(i64::from(base.get()) + from).unwrap())
        };
        let bytes = i64::from(ARGUMENT_BYTES);
        assert_eq!(owner(INIT_DATA), Owner::InitData(Within::START));
        assert_eq!(
            owner(at(INIT_DATA, 0x7f)),
            Owner::InitData(Within::octets(0x7f))
        );
        assert_eq!(
            owner(at(CAL_DATA, -1)),
            Owner::InitData(Within::octets(ARGUMENT_BYTES - 1))
        );
        assert_eq!(owner(at(CAL_DATA, 4)), Owner::CalData(Within::octets(4)));
        assert_eq!(owner(at(CAL_DATA, bytes)), Owner::Nothing);
        assert_eq!(owner(at(INIT_DATA, -1)), Owner::Nothing);
        for (name, address) in OUTSIDE {
            assert_eq!(owner(address), Owner::Outside(name));
            assert_eq!(owner(at(address, 2)), Owner::Nothing);
        }
    }
}
