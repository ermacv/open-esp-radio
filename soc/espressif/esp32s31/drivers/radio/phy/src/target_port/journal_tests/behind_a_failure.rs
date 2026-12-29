//! A registration behind one that failed.
//!
//! Two registrations stand over one chip, whose words and analog registers stay between them. In the first a wait
//! runs out, at each stage and in each take-down that touches the bus or PBUS; the second is good. While it reads a
//! result, every place of the chip is as a cold chip's registration has it there, or as one behind a
//! good one has it: but for the settings of [`SETTINGS`], none of which a result depends on.

use core::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::vec::Vec;

use oer_ip_espressif_fe_block::registers as fe;
use oer_ip_espressif_fe_model::{
    estimator::{Accumulators, Activity, Estimator, EstimatorScript, Readiness, Signal},
    frequency::{FrequencyReadiness, FrequencySynthesizer},
    pbus::{PbusScript, Published},
    power_detector::{Conversion, Samples, Sar, SarScript},
    transmit_dc_offset::{Comparator, Measurement, TxDcMeasurement, TxDcScript},
};
use oer_ip_espressif_tsens_driver::TemperatureSensor;
use oer_portable_machine_model::Place as WordPlace;
use oer_portable_machine_model::{
    Access, Answers, BlockFacts, BlockWords, Direction, JournalLog, Read, Region, RunInstant,
    Write, host_idle::HostIdle,
};
use oer_portable_time_values::Duration;
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_hal::analog_i2c::{Address, bbtop, rfpll, sdm, txrf, ulp_bod};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::{
    with_phy_module, words::POWER_DETECTOR_MODE,
};
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::{
    AnalogAsWritten, AnalogMaster, AnalogSpace, Command, HostScript, ReadWrite, command_of,
};
use oer_soc_espressif_esp32s31_ip_modem_syscon_model::{
    is_a_reset_of_the_baseband, resets_the_baseband,
};
use oer_soc_espressif_esp32s31_testing_models::{facts, phy::devices::pbus_of, regions};

use super::{Devices, ready_at_once, run};
use crate::record::WaitSite;
use crate::target_port::{NoopPhyObserver, PhyPlace, register};

/// The wait of the first registration that runs out, counted from 0.
#[derive(Clone, Copy, Debug)]
pub(super) enum Late {
    None,
    /// The completion of this command of the analog bus.
    Command(usize),
    /// The completions from this command on: the bus is silent to the end.
    CommandsFrom(usize),
    /// This force test of PBUS.
    Force(usize),
    /// This estimate and those behind it.
    Estimate(u32),
    /// This conversion of the power detector and those behind it.
    Conversion(u32),
    /// This measurement of the transmitter's DC offset and those behind it.
    Measurement(u32),
    /// This switch of the channel and those behind it.
    Switch(usize),
}

/// Longer than one wait of the bus or of PBUS, and over before a second one's end.
const LATE_BY: Duration = Duration::from_micros(22);

/// The ordinals, for a script that borrows the one it is given.
static ORDINALS: [usize; 4096] = {
    let mut ordinals = [0; 4096];
    let mut at = 0;
    while at < ordinals.len() {
        ordinals[at] = at;
        at += 1;
    }
    ordinals
};

/// Devices whose every answer is the same whenever it is asked for, but for the wait of `late`.
fn devices(late: Late) -> Devices {
    let mut devices = ready_at_once();
    let hosts = match late {
        Late::Command(command) => HostScript::BusyAfter {
            commands: core::slice::from_ref(&ORDINALS[command]),
            busy: LATE_BY,
        },
        Late::CommandsFrom(command) => HostScript::StuckFrom(command),
        _ => HostScript::Idle(HostIdle::AtFirstRead),
    };
    devices.analog = AnalogMaster::new(hosts, super::settled());
    if let Late::Force(command) = late {
        devices.fe.pbus = pbus_of(PbusScript::BusyAfter {
            command,
            busy: LATE_BY,
        });
    }
    if let Late::Switch(switch) = late {
        devices.fe.frequency =
            FrequencySynthesizer::with_readiness(0, FrequencyReadiness::StuckFrom(switch));
    }
    devices.fe.sar = Sar::new(SarScript {
        ready: match late {
            Late::Conversion(conversion) => Conversion::StuckFrom(conversion),
            _ => Conversion::After(0),
        },
        samples: Samples::Constant(0x0f0),
    });
    devices.fe.tx_dc = TxDcMeasurement::new(TxDcScript {
        ready: match late {
            Late::Measurement(measurement) => Measurement::StuckFrom(measurement),
            _ => Measurement::After(0),
        },
        i: Comparator::Constant(true),
        q: Comparator::Constant(false),
    });
    devices.fe.estimator = Estimator::new(EstimatorScript {
        ready: match late {
            Late::Estimate(estimate) => Readiness::For(estimate),
            _ => Readiness::After(0),
        },
        activity: Activity::First(0),
        accumulators: Accumulators::Constant([0, 0, 0x0080_0000]),
        signal: Signal::Constant([0x10; 4]),
        beside: 0,
    });
    devices
}

/// One chip under two registrations: the devices of each are told of every write, and those of the
/// one that runs answer.
pub(super) struct Chip {
    first: Devices,
    next: Devices,
    runs: Cell<Runs>,
    /// The bits to turn over in each block as the second registration first reaches it, by the word's place.
    turned: RefCell<Turned>,
}

/// Bits of words.
pub(super) type Turned = BTreeMap<WordPlace, u32>;

impl Chip {
    /// The first registration's waits as `late` has them, and the second's good.
    pub(super) fn new(late: Late) -> Self {
        Self {
            first: devices(late),
            next: devices(Late::None),
            runs: Cell::new(Runs::First),
            turned: RefCell::default(),
        }
    }

    /// The second registration comes next, and finds the bits of `turned` turned over.
    pub(super) fn begins_the_next(&self, turned: Turned) {
        self.runs.set(Runs::Next);
        self.turned.replace(turned);
    }

    /// The analog registers.
    pub(super) fn analog(&self) -> &AnalogAsWritten {
        &self.next.analog.space().0
    }

    /// The commands of the analog bus and the force tests of PBUS that the first devices were given.
    pub(super) fn given(&self) -> [usize; 2] {
        [
            self.first.analog.commands(),
            self.first.fe.pbus.published().len(),
        ]
    }

    /// The bits of `region` turned over, if it is reached for the first time; `written` is the word that a
    /// store has just made.
    fn turn_over(&self, block: &mut BlockWords<'_>, region: Region, written: Option<Offset>) {
        let mut turned = self.turned.borrow_mut();
        if !turned.keys().any(|place| place.region() == region) {
            return;
        }
        for offset in (0..region.bytes()).step_by(4).filter_map(Offset::of_usize) {
            let bits = turned.remove(&WordPlace::at(region, offset));
            if let Some(bits) = bits.filter(|_| written != Some(offset)) {
                let word = block.word(offset);
                block.put(offset, bits, !word);
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Runs {
    First,
    Next,
}

impl Answers for Chip {
    fn lost_with_the_clock_shut(
        &self,
        region: oer_portable_machine_model::Region,
        offset: oer_portable_values_address_space::Offset,
    ) -> bool {
        self.next.lost_with_the_clock_shut(region, offset)
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        self.turn_over(block, read.region, None);
        match self.runs.get() {
            Runs::First => self.first.read(block, read),
            Runs::Next => self.next.read(block, read),
        }
    }

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        self.turn_over(block, write.region, Some(write.offset));
        self.first.written(block, write);
        self.next.written(block, write);
    }

    fn facts(&self, region: Region) -> Option<&'static BlockFacts> {
        facts::of(region)
    }

    fn resets(&self, write: &Write) -> &'static [Region] {
        if resets_the_baseband(write.region, write.offset, write.word) {
            &[regions::wifi_bb::REGION]
        } else {
            &[]
        }
    }

    fn reset(&self, region: Region, block: &mut BlockWords<'_>) {
        block.replace(&facts::at_reset(region));
    }
}

/// A place of the chip: a word of a block, or an analog register.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Place {
    Word(WordPlace),
    Analog(Address),
}

/// The blocks of the analog bus's master: their words carry its commands, of which each is a step of its register's.
pub(super) const BUS: [Region; 2] = [
    regions::i2c_ana_mst::REGION,
    regions::i2c_ana_mst_mem::REGION,
];

pub(super) type State = BTreeMap<Place, u32>;

/// What the chip holds.
pub(super) fn state(log: &JournalLog<Chip>) -> State {
    let words = log
        .words()
        .into_iter()
        .filter(|(place, _)| !BUS.contains(&place.region()))
        .map(|(place, word)| (Place::Word(place), word));
    let analog = log.answers().next.analog.space();
    words
        .chain(
            analog
                .0
                .written_bytes()
                .into_iter()
                .map(|(address, byte)| (Place::Analog(address), byte.into())),
        )
        .collect()
}

/// A registration of the two: what the chip held before it, and what it made.
pub(super) struct Registration {
    pub(super) before: State,
    pub(super) accesses: Vec<Access>,
}

/// The registration in which `late` runs out, and the good one behind it; the stage at which
/// the first failed, if it did.
pub(super) fn behind(late: Late) -> (Registration, Registration, Option<WaitSite>) {
    let log = JournalLog::<Chip>::new(Chip::new(late));
    log.begins_at_the_reset();
    let log = &log;
    with_phy_module(log, |module, (mut sensor, mut supply)| {
        let mut sensor = TemperatureSensor::take(&mut sensor, &mut supply);
        let mut slot = core::mem::MaybeUninit::uninit();
        let place = PhyPlace::over(&mut slot, module, log);
        let mut register = || {
            let before = state(log);
            let made = log.accesses().len();
            let mut powered = sensor.power_on(|| (), log);
            let ended = run(register(place, run(powered.settled(log)), NoopPhyObserver)).map(drop);
            let last = place.state.record().last().map(|last| last.site);
            let accesses = log.accesses().split_off(made);
            (Registration { before, accesses }, ended.err().and(last))
        };
        let (first, failed) = register();
        log.answers().begins_the_next(Turned::new());
        let (next, failed_too) = register();
        assert_eq!(failed_too, None, "behind {late:?}");
        (first, next, failed)
    })
}

/// A step of a registration: a write that leaves a place at a value, a reset of the baseband, or a result's read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    Holds(Place, u32),
    BasebandReset,
    Result(Place),
}

/// Whether `place` is read by a wait or to be kept and not for a result: PBUS's status beside the clocks, and the
/// SDM's stability.
fn is_a_wait(place: Place) -> bool {
    place == front_end(fe::status_clock_force::OFFSET)
        || place == Place::Analog(sdm::update_enable::ADDRESS)
}

/// The place of the word at `offset` of the front end's block.
pub(super) fn front_end(offset: usize) -> Place {
    word_at(
        regions::fe::REGION,
        Offset::of_usize(offset).expect("an offset in a block"),
    )
}

/// The place of the word at `offset` of `region`.
pub(super) fn word_at(region: Region, offset: Offset) -> Place {
    Place::Word(WordPlace::at(region, offset))
}

/// The steps of `accesses`: each transaction of the analog bus is its register's, and a read
/// behind which the same place is written is a part of that write.
fn steps(accesses: &[Access]) -> Vec<Step> {
    let mut made = Vec::with_capacity(accesses.len());
    let mut resets = Vec::new();
    // The stores made once more, whose memory says what each left.
    let again = JournalLog::<facts::FromFacts>::new(facts::FromFacts);
    again.fill(0);
    for access in accesses {
        let is_write = access.direction == Direction::Write;
        if let Some(Command {
            direction,
            address,
            byte,
            ..
        }) = command_of(access)
        {
            if is_write {
                made.push((
                    direction == ReadWrite::Write,
                    Place::Analog(address),
                    byte.into(),
                ));
            }
            continue;
        }
        if !BUS.contains(&access.region) {
            if is_write {
                again.repeat(access);
            }
            let place = access.place();
            made.push((
                is_write,
                Place::Word(place),
                again.stands_at(place).unwrap_or(0),
            ));
            if is_a_reset_of_the_baseband(access) {
                resets.push(made.len());
            }
        }
    }
    let of_the_bus = |place: &Place| matches!(place, Place::Analog(_));
    let mut steps = Vec::with_capacity(made.len());
    for (at, &(is_write, place, value)) in made.iter().enumerate() {
        if resets.contains(&at) {
            steps.push(Step::BasebandReset);
        }
        let is_modified = made[at + 1..]
            .iter()
            .find(|(_, next, _)| of_the_bus(next) == of_the_bus(&place))
            .is_some_and(|(writes, next, _)| *writes && *next == place);
        if is_write {
            steps.push(Step::Holds(place, value));
            continue;
        }
        if !is_modified && !is_a_wait(place) {
            steps.push(Step::Result(place));
        }
    }
    steps
}

/// The baseband's words as its reset leaves them.
fn baseband_at_reset() -> BTreeMap<WordPlace, u32> {
    let region = regions::wifi_bb::REGION;
    let words = facts::at_reset(region).into_iter().enumerate();
    words
        .filter_map(|(at, word)| Some((WordPlace::at(region, Offset::of_usize(at * 4)?), word)))
        .collect()
}

/// A registration followed from result to result, the chip's places beside it.
#[derive(Clone)]
pub(super) struct Walk {
    state: State,
    steps: std::vec::IntoIter<Step>,
}

impl Walk {
    pub(super) fn of(registration: Registration) -> Self {
        Self {
            state: registration.before,
            steps: steps(&registration.accesses).into_iter(),
        }
    }

    /// The places where this chip holds other than `usual`, with the bits.
    pub(super) fn parts_from(&self, usual: &Self) -> BTreeMap<Place, u32> {
        let places = self.state.keys().chain(usual.state.keys()).copied();
        places
            .map(|place| (place, self.holds(place) ^ usual.holds(place)))
            .filter(|(_, bits)| *bits != 0)
            .collect()
    }

    /// To its end.
    pub(super) fn ended(mut self) -> Self {
        while self.next_result(&mut BTreeSet::new()).is_some() {}
        self
    }

    /// To the next result, the places written on the way told to `touched`; none at the end.
    fn next_result(&mut self, touched: &mut BTreeSet<Place>) -> Option<Place> {
        loop {
            match self.steps.next()? {
                Step::Holds(place, value) => {
                    self.state.insert(place, value);
                    touched.insert(place);
                }
                Step::BasebandReset => {
                    let baseband = baseband_at_reset();
                    for (place, word) in &mut self.state {
                        if let Place::Word(at) = *place
                            && at.region() == regions::wifi_bb::REGION
                        {
                            *word = baseband.get(&at).copied().unwrap_or(0);
                            touched.insert(*place);
                        }
                    }
                }
                Step::Result(place) => return Some(place),
            }
        }
    }

    pub(super) fn holds(&self, place: Place) -> u32 {
        self.state
            .get(&place)
            .copied()
            .unwrap_or_else(|| match place {
                // An analog register that nobody wrote.
                Place::Analog(address) => super::settled()
                    .answer(address, RunInstant::from_micros(0))
                    .into(),
                Place::Word(..) => 0,
            })
    }
}

/// The settings that a result can be read under other than usual, with the bits of each: every one of
/// them has one value in a cold chip and another behind a registration, and both calibrate through it;
/// or it is written before the first result that it can touch. A field that switches something on is none of
/// them.
pub(super) fn settings() -> Vec<(Place, u32)> {
    use fe::{
        agc_parameter_control as agc, data_0, data_1, data_2, estimator_control as estimator,
        frequency_control as frequency, memory_command, power_detector_reference as reference,
        tone_path_0_control as tone,
    };
    let analog = |address: Address| (Place::Analog(address), 0xff);
    std::vec![
        // The last frequency's: its number and the memory's address, and what the synthesizer had of it.
        (
            front_end(frequency::OFFSET),
            frequency::CHANNEL_INDEX_MASK | frequency::MEMORY_ADDRESS_LOW_MASK
        ),
        analog(sdm::most_significant_byte::ADDRESS),
        analog(sdm::upper_middle_byte::ADDRESS),
        analog(sdm::lower_middle_byte::ADDRESS),
        analog(sdm::low::ADDRESS),
        analog(sdm::update_enable::ADDRESS),
        analog(rfpll::capacitor_low::ADDRESS),
        // The port of the tables' memory: written before each of its commands.
        (
            front_end(memory_command::OFFSET),
            memory_command::MEMORY_INDEX_MASK
        ),
        (front_end(data_0::OFFSET), u32::MAX),
        (front_end(data_1::OFFSET), u32::MAX),
        (front_end(data_2::OFFSET), u32::MAX),
        // The ends of the gain control's tables, with the gain control off.
        (
            front_end(agc::OFFSET),
            agc::BITS_4_11_OPAQUE_MASK | agc::BITS_12_19_OPAQUE_MASK
        ),
        // The estimator's window, the tone's selector and attenuation, the detector's
        // reference and its mode: each written with its use.
        (
            front_end(estimator::OFFSET),
            estimator::BITS_2_16_OPAQUE_MASK
        ),
        (
            front_end(tone::OFFSET),
            tone::SELECTOR_HIGH_MASK | tone::NEGATED_STEP_OR_ATTENUATION_MASK
        ),
        (front_end(reference::OFFSET), u32::MAX),
        (
            word_at(POWER_DETECTOR_MODE.region, POWER_DETECTOR_MODE.offset),
            u32::MAX
        ),
        // The RC calibration's own setting.
        analog(txrf::rc_configuration_1::ADDRESS),
        // The crystal's duty, written as each pass of its search begins.
        analog(ulp_bod::xtal_duty_candidate::ADDRESS),
        // The transmitter's capacitor, filters and powers, before the first stage of the analog settings.
        analog(txrf::tx_stage_capacitors::ADDRESS),
        analog(bbtop::bluetooth_filter_capacitor_4::ADDRESS),
        analog(bbtop::bluetooth_filter_capacitor_5::ADDRESS),
        analog(bbtop::bluetooth_tx_filter_capacitor_0::ADDRESS),
        analog(bbtop::bluetooth_tx_filter_capacitor_1::ADDRESS),
        analog(bbtop::bluetooth_tx_filter_capacitor_2::ADDRESS),
        analog(bbtop::bluetooth_tx_filter_capacitor_3::ADDRESS),
        // PBUS's command, each written before it is given.
        (front_end(fe::pbus_command::OFFSET), u32::MAX),
    ]
}

/// `next`, held against `references`, a cold chip's registration and that behind a good one, from result to
/// result: while a result is read, every place is as in one of them, but for the bits of `settings`. What the
/// chip holds at its end.
pub(super) fn begins_from_one_state(
    next: Registration,
    references: &[Walk; 2],
    settings: &BTreeMap<Place, u32>,
    behind: &str,
) -> Walk {
    let [cold, usual] = references.clone();
    let mut walks = [Walk::of(next), cold, usual];
    let mut to_compare: BTreeSet<Place> = walks
        .iter()
        .flat_map(|walk| walk.state.keys().copied())
        .collect();
    let mut other = BTreeSet::new();
    let mut results = 0;
    loop {
        let read = walks
            .each_mut()
            .map(|walk| walk.next_result(&mut to_compare));
        let [ours, cold, usual] = &walks;
        for place in core::mem::take(&mut to_compare) {
            let held = ours.holds(place);
            let allowed = settings.get(&place).copied().unwrap_or(0);
            let bits = (held ^ cold.holds(place)) & (held ^ usual.holds(place)) & !allowed;
            if bits == 0 {
                other.remove(&place)
            } else {
                other.insert(place)
            };
        }
        assert_eq!(read, [read[0]; 3], "one order of results behind {behind}");
        let Some(read) = read[0] else { break };
        results += 1;
        assert!(
            other.is_empty(),
            "behind {behind}, result {results}, of {read:x?}, is read with other than usual: {other:x?}"
        );
    }
    assert!(results > 0);
    let [ours, ..] = walks;
    ours
}

/// The registration behind each of `failures` begins from one state; the stages that failed.
fn each_begins_from_one_state(
    failures: impl IntoIterator<Item = Late>,
) -> BTreeSet<std::string::String> {
    let settings: BTreeMap<Place, u32> = settings().into_iter().collect();
    let (cold, usual, _) = behind(Late::None);
    let references = [cold, usual].map(Walk::of);
    let mut stages = BTreeSet::new();
    for late in failures {
        let (_, next, failed) = behind(late);
        stages.extend(failed.map(|stage| std::format!("{stage:?}")));
        let behind = std::format!("{late:?}, failed at {failed:?}");
        let _end = begins_from_one_state(next, &references, &settings, &behind);
    }
    stages
}

/// The ordinals of the first and of the last of each kind of `made`.
fn first_and_last<K: Ord>(made: impl Iterator<Item = K>) -> BTreeSet<usize> {
    let mut found: BTreeMap<K, [usize; 2]> = BTreeMap::new();
    for (at, kind) in made.enumerate() {
        found.entry(kind).or_insert([at; 2])[1] = at;
    }
    found.into_values().flatten().collect()
}

/// The commands of the analog bus in a good registration and its take-down.
fn commands() -> Vec<Command> {
    let (first, ..) = behind(Late::None);
    let writes = first
        .accesses
        .iter()
        .filter(|access| access.direction == Direction::Write);
    writes.filter_map(command_of).collect()
}

/// Its force tests of PBUS.
fn forces() -> Vec<Published> {
    let (first, ..) = behind(Late::None);
    let again = JournalLog::<Devices>::new(devices(Late::None));
    for access in first.accesses {
        if access.region == regions::fe::REGION && access.direction == Direction::Write {
            again.repeat(&access);
        }
    }
    again.answers().fe.pbus.published()
}

/// Each of `failures` leaves the next registration one state, and they are of the stages `of`: every one that
/// such a wait has.
fn at_each_stage(failures: impl IntoIterator<Item = Late>, of: &[WaitSite]) {
    let of: BTreeSet<_> = of.iter().map(|stage| std::format!("{stage:?}")).collect();
    assert_eq!(each_begins_from_one_state(failures), of);
}

#[test]
fn a_command_of_the_bus_that_runs_out_leaves_nothing_for_the_next_calibration() {
    let commands = commands();
    let ordinals = first_and_last(
        commands
            .iter()
            .map(|command| (command.address, command.direction == ReadWrite::Write)),
    );
    // The last hundred commands are of eleven stages and of the take-down.
    let last = commands.len() - 100..commands.len();
    let ordinals: BTreeSet<_> = ordinals.into_iter().chain(last).collect();
    at_each_stage(
        ordinals.into_iter().map(Late::Command),
        &[
            WaitSite::BasebandDcode,
            WaitSite::BasebandTemperatureFirst,
            WaitSite::BasebandTemperatureSecond,
            WaitSite::BluetoothTxCapField,
            WaitSite::BluetoothTxFilter,
            WaitSite::BluetoothTxPowerField,
            WaitSite::ChannelFrequencyInit,
            WaitSite::ChannelTemperature,
            WaitSite::ChannelTxCap,
            WaitSite::ColdChargePump,
            WaitSite::ColdI2cConfiguration,
            WaitSite::ColdOpenI2c,
            WaitSite::ColdRcCalibration,
            WaitSite::CrystalDuty,
            WaitSite::CrystalDutyFrequency,
            WaitSite::RegistrationFinalI2c,
            WaitSite::RegistrationTemperature,
            WaitSite::RxGainField,
            WaitSite::RxIqInit,
            WaitSite::RxIqLoopback,
            WaitSite::TxCapField,
            WaitSite::TxIqField,
            WaitSite::TxIqTemperature,
            WaitSite::TxPowerField,
        ],
    );
}

#[test]
fn a_bus_that_falls_silent_leaves_nothing_for_the_next_calibration() {
    // The last six are the take-down's.
    let commands = commands().len();
    let ordinals = (0..commands).step_by(100).chain(commands - 6..commands);
    at_each_stage(
        ordinals.map(Late::CommandsFrom),
        &[
            WaitSite::BasebandDcode,
            WaitSite::ChannelFrequencyInit,
            WaitSite::ColdChargePump,
            WaitSite::ColdI2cConfiguration,
            WaitSite::CrystalDuty,
            WaitSite::CrystalDutyFrequency,
            WaitSite::RegistrationFinalI2c,
            WaitSite::RegistrationTemperature,
            WaitSite::TxCapField,
        ],
    );
}

#[test]
fn a_force_test_that_runs_out_leaves_nothing_for_the_next_calibration() {
    let forces = forces();
    let ordinals = first_and_last(
        forces
            .iter()
            .map(|force| (force.selector.get(), force.path.get(), force.value)),
    );
    let ordinals: BTreeSet<_> = ordinals
        .into_iter()
        .chain((0..forces.len()).step_by(14))
        .chain((700..735).step_by(3))
        .collect();
    at_each_stage(
        ordinals.into_iter().map(Late::Force),
        &[
            WaitSite::BluetoothTxDcOffset,
            WaitSite::BluetoothTxDcPowerDetector,
            WaitSite::BluetoothTxDcPowerDetectorSearch,
            WaitSite::BluetoothTxPower,
            WaitSite::BluetoothTxPowerEnvironment,
            WaitSite::ColdPbusClear,
            WaitSite::CrystalDuty,
            WaitSite::RxDcOffset,
            WaitSite::RxGain,
            WaitSite::RxIqGain,
            WaitSite::RxIqInit,
            WaitSite::RxSaturation,
            WaitSite::TxCapEnvironment,
            WaitSite::TxDcOffset,
            WaitSite::TxDcPowerDetector,
            WaitSite::TxDcPowerDetectorSearch,
            WaitSite::TxIq,
            WaitSite::TxIqEnvironment,
            WaitSite::TxPowerDetector,
            WaitSite::TxPowerEnvironment,
        ],
    );
}

#[test]
fn a_measurement_that_never_ends_leaves_nothing_for_the_next_calibration() {
    let failures = (0..329)
        .step_by(9)
        // The one of the RX DC offset.
        .chain([194])
        .map(Late::Estimate)
        .chain((0..410).step_by(13).map(Late::Conversion))
        .chain([0, 59, 60, 95].map(Late::Measurement))
        .chain((0..20).map(Late::Switch));
    at_each_stage(
        failures,
        &[
            WaitSite::BasebandDcode,
            WaitSite::BluetoothTxDcOffset,
            WaitSite::BluetoothTxDcPowerDetectorSearch,
            WaitSite::BluetoothTxGainFrequency,
            WaitSite::BluetoothTxPowerConversion,
            WaitSite::BluetoothTxPowerFrequency,
            WaitSite::ChannelFrequency,
            WaitSite::CrystalDuty,
            WaitSite::RxDcOffset,
            WaitSite::RxGain,
            WaitSite::RxGainFrequency,
            WaitSite::RxIqGain,
            WaitSite::RxIqInitFrequency,
            WaitSite::TxCap,
            WaitSite::TxCapFrequency,
            WaitSite::TxDcOffset,
            WaitSite::TxDcPowerDetectorSearch,
            WaitSite::TxIq,
            WaitSite::TxIqInitFrequency,
            WaitSite::TxPower,
            WaitSite::TxPowerDetector,
            WaitSite::TxPowerFrequency,
        ],
    );
}
