//! The pair of `phy_open_i2c_xpd_new`: the library's opening of the analog
//! bus's power against ours (`open_i2c_xpd_with_hal`), from the same models.

use oer_analysis_journal_run::planes::{Mark, Time, Word};
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_fe_block::registers as fe;
use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::{Direction, JournalLog, RawAccess, RunDuration, Width};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    known_values, open_i2c_power, open_i2c_xpd,
    record::{PhyRecord, WaitSite},
};
use oer_soc_espressif_esp32s31_hal::analog_i2c::{self, Address, Field};
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::AnalogAsWritten;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::AnalogMaster;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::HostScript;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::{Command, ReadWrite, control_word};
use oer_soc_espressif_esp32s31_ip_modem_syscon_model::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::regions;
use oer_soc_espressif_esp32s31_testing_models::words;
use oer_soc_espressif_esp32s31_testing_radio::with_sensed_hardware;

use super::left_out::{Gone, left_out};
use super::{Devices, Pair, Start, Step};

/// Which call of the vendor's `phy_open_i2c_xpd_new` a case makes: ours is
/// the procedure that call stands for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenI2c {
    /// `phy_open_i2c_xpd_new(true)`, the registration's: ours
    /// `open_i2c_xpd`, the pre-delay registers, the 100 µs, then the power; and behind it
    /// `known_values`.
    WithDelay,
    /// `phy_open_i2c_xpd_new(false)`, the wake's: ours `open_i2c_power`.
    PowerOnly,
}

/// The pair's cases: the vendor's argument.
const CASES: [OpenI2c; 2] = [OpenI2c::WithDelay, OpenI2c::PowerOnly];

/// The pair.
pub const PAIR: Pair<OpenI2c> = Pair {
    name: "open-i2c-xpd",
    vendor: "phy_open_i2c_xpd_new",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_phy::{open_i2c_xpd, known_values, open_i2c_power}",
    start: Start::InLibrary,
    first: None,
    arguments,
    structures: None,
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &CASES,
    starts: super::Starts::ZerosAndOnes,
    models,
    run_ours,
    answered: &[],
    differences: &[
        "the baseband I2C tie's release writes nothing",
        "the tie's set writes its trigger without a read",
        "the peripheral (SAR) analog I2C's power and reset are the sensor's",
        "the SDM poll counts its samples and holds between them, not the MAC's time",
        "a registration's fields that a failed one can leave on or out are written behind it",
    ],
    expected: super::Expected::Start {
        pair: |fill, vendor| expected(PAIR_FOUND, fill, vendor),
        in_run: |fill, vendor| expected(RUN_FOUND, fill, vendor),
    },
};

/// The power alone, from a SAR whose reset is released and whose power is off: the vendor holds the reset before he releases
/// it, and from [`PAIR`]'s zeros that would not show.
pub const RESET_RELEASED: Pair<OpenI2c> = Pair {
    name: "open-i2c-xpd-reset-released",
    cases: &[OpenI2c::PowerOnly],
    starts: super::Starts::Its {
        fills: &[words::SAR_RESET_RELEASED],
        why: "the SAR's reset is released and its power off, which neither zeros nor ones have",
    },
    // By the case, so that a whole run holds a call by the one pair.
    expected: super::Expected::Case(|_, vendor| {
        expected(PAIR_FOUND, words::SAR_RESET_RELEASED, vendor)
    }),
    ..PAIR
};

/// The vendor's argument: `true` for the registration's call.
fn arguments(case: OpenI2c) -> Vec<(Reg, u32)> {
    vec![(
        Reg::A0,
        match case {
            OpenI2c::WithDelay => 1,
            OpenI2c::PowerOnly => 0,
        },
    )]
}

/// The models: every analog register reads the SDM's stable value until
/// written, so that both sides' polls of it end at their first sample; the
/// hosts idle.
fn models(_case: OpenI2c) -> Devices {
    PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(
            HostScript::Idle(HostIdle::AtFirstRead),
            AnalogAsWritten::new(
                oer_soc_espressif_esp32s31_drivers_radio_phy::PHY_I2C_SDM_STABLE_VALUE,
            ),
        ),
        super::written(),
    )
}

/// Ours: the opening over a fresh state, and how it ended.
fn run_ours<'c>(
    case: OpenI2c,
    counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<super::Made, String> {
    let mut record = PhyRecord::CLEAN;
    with_sensed_hardware(log, |hardware| {
        let ended = match case {
            OpenI2c::WithDelay => crate::ours::to_end(
                async {
                    open_i2c_xpd::<_>(counter, hardware, &mut record, WaitSite::ColdOpenI2c)
                        .await?;
                    known_values(counter, hardware, &mut record)
                },
                crate::registration::POLLS,
            ),
            OpenI2c::PowerOnly => Some(
                open_i2c_power::<_>(counter, hardware, &mut record, WaitSite::WakeOpenI2c)
                    .map(|_| ()),
            ),
        };
        match ended {
            Some(Ok(())) => Ok(()),
            Some(Err(fault)) => Err(format!("{fault:?}")),
            None => Err("did not end".to_owned()),
        }
    })
    .map(|()| super::Made::accesses(log))
}

/// The vendor's steps that ours leaves out, by the items of [`expected`]: which of them a call makes its delay says, what
/// it finds in the SAR's word and how many samples of the SDM it takes.
pub(super) fn gone(vendor: &[Step]) -> Vec<Gone> {
    let tie = (words::BB_I2C_TIE.region, words::BB_I2C_TIE.offset);
    let sar = SAR;
    let change = |place, clears, sets| Gone::Change {
        place,
        clears,
        sets,
    };
    let delayed = vendor
        .iter()
        .any(|step| matches!(step, Step::Time(Time::Hold(held)) if *held == REGISTRATIONS_DELAY));
    let mut gone = Vec::new();
    if delayed {
        gone.push(change(tie, TIED, 0));
    }
    gone.push(Gone::ReadOfAWrite(tie));
    gone.push(Gone::Read(sar));
    let on = words::SAR_POWERED | words::SAR_RESET_RELEASED;
    let found = vendor.iter().find_map(|step| match step {
        Step::Access(access) if (access.region, access.offset) == sar => Some(access.value),
        _ => None,
    });
    if found.is_some_and(|word| word & on != on) {
        gone.extend([
            change(sar, 0, words::SAR_POWERED),
            change(sar, words::SAR_RESET_RELEASED, 0),
            change(sar, 0, words::SAR_RESET_RELEASED),
        ]);
    }
    // Read once more behind that, on or off.
    gone.push(Gone::Read(sar));
    let samples = vendor
        .iter()
        .filter(|step| {
            matches!(step, Step::Command(command)
                if command.direction == ReadWrite::Read && command.address == SDM)
        })
        .count();
    let counter = Gone::Read((
        regions::modem_pwr::REGION,
        super::dis_hw_set_freq::MAC_LOCAL_TIME,
    ));
    // One as the wait begins, and one ahead of each sample.
    gone.extend(core::iter::repeat_n(counter, samples.saturating_add(1)));
    gone
}

/// The word of the SAR's power.
pub(super) const SAR: super::left_out::Place =
    (words::SAR_POWER_WORD.region, words::SAR_POWER_WORD.offset);
/// The baseband I2C's tie in its word.
const TIED: u32 = words::BB_I2C_TIED;
/// The analog register that the SDM's wait samples.
pub(super) const SDM: Address = analog_i2c::sdm::update_enable::ADDRESS;

/// How ours differs from the vendor's `phy_open_i2c_xpd_new`, computed from
/// the vendor's steps: the vendor's, but
///
/// 1. **the tie's release writes nothing.** Before its delay the vendor
///    reads `IMM_HP_CK_POWER_0` and writes it with the baseband I2C tie
///    (bit 28) zero; ours writes nothing there, the tie being a write
///    trigger. SOURCE: HW_S31_PMU_TIE_BB_I2C_READS_ZERO_20261212; the
///    owner's word, 2026-12-13. Every access to the word before the
///    vendor's first hold is dropped.
/// 2. **The tie's set writes its trigger without a read.** After its delay
///    the vendor reads the word before it writes the tie set; ours writes
///    the trigger alone. SOURCE: as 1. The reads of the word after the hold
///    are dropped, its write kept.
/// 3. **The peripheral (SAR) analog I2C's power and reset are the
///    temperature sensor's.** The vendor reads `ANA_PERI_PWR_CTRL` and,
///    where it finds them off, powers the SAR's I2C and pulses its reset;
///    ours neither reads nor writes the word: the sensor's owner powers it
///    before a registration (the owner's word, 2026-12-14). Every access to
///    the word is dropped.
/// 4. **The SDM poll counts its samples.** The vendor reads the MAC's
///    microsecond counter for the poll's deadline (`phy_wait_i2c_sdm_stable`,
///    9 999 µs); ours bounds the poll by its count of samples (`SDM_POLL`,
///    at least that time in holds): the MAC's clock is not the PHY's to read.
///    The owner's word, 2026-12-14. Every read of the counter is dropped,
///    and the holds stand behind the samples ([`held_between_samples`]).
/// 5. **A registration writes the values that it begins from**
///    ([`known_values`]): eight fields that a failed one can leave on, or not written at all.
///    The vendor's waits have no end, so none of its registrations fails in the middle and
///    leaves one. SOURCE: HW_S31_TX_IQ_LOOPBACK_LEFT_ON_20261229 of the loopback; the others
///    are a reading of our code, of which each wait was made to run out on the journal. The owner's word, 2026-12-29. The
///    call with the delay is the registration's; behind it come [`written_behind`]'s steps.
fn expected(found: Found, fill: u32, vendor: &[Step]) -> Vec<Step> {
    let first_hold = vendor
        .iter()
        .position(|step| matches!(step, Step::Time(_)))
        .unwrap_or(0);
    held_between_samples(left_out(vendor, &gone(vendor)))
        .into_iter()
        .chain(match vendor.get(first_hold) {
            Some(Step::Time(Time::Hold(held))) if *held == REGISTRATIONS_DELAY => {
                written_behind(found, fill, vendor)
            }
            _ => Vec::new(),
        })
        .collect()
}

/// `steps` with the hold of the SDM's poll behind each sample that is not stable: behind its command, and the
/// wait for the command's host.
fn held_between_samples(steps: Vec<Step>) -> Vec<Step> {
    const HOLD: Step = Step::Time(Time::Hold(RunDuration::from_micros(20)));
    let mut held = Vec::with_capacity(steps.len());
    let mut is_due = false;
    for step in steps {
        if is_due && !matches!(step, Step::Time(Time::Wait { .. })) {
            held.push(HOLD);
            is_due = false;
        }
        is_due |= matches!(&step, Step::Command(command)
            if command.direction == ReadWrite::Read
                && command.address == SDM
                && command.byte
                    != oer_soc_espressif_esp32s31_drivers_radio_phy::PHY_I2C_SDM_STABLE_VALUE);
        held.push(step);
    }
    held
}

/// The vendor's delay of its call with `true`, the registration's.
const REGISTRATIONS_DELAY: RunDuration = RunDuration::from_micros(100);

/// What stands in the places that are read before they are written, as no step of the call shows it.
#[derive(Clone, Copy)]
struct Found {
    /// How the fields stood that ours writes.
    known: Known,
    /// The two forces of the front end's status, clock and force word; none where nobody has forced.
    force: Option<u32>,
    /// Every byte of the analog registers that is read.
    analog: u8,
}

/// How the fields stand that a registration of ours writes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Known {
    /// As every other bit began.
    AsBegun,
    /// At zero, as a whole run begins ([`crate::registration::journal`]).
    Zero,
}

/// The pair's own: the words as they began, the analog registers at the models' fill.
const PAIR_FOUND: Found = Found {
    known: Known::AsBegun,
    force: None,
    analog: oer_soc_espressif_esp32s31_drivers_radio_phy::PHY_I2C_SDM_STABLE_VALUE,
};

/// A whole run's: the force that the registration holds since its first writes (`phy_force_txrx_off_new(1)`),
/// the analog registers not written yet.
const RUN_FOUND: Found = Found {
    known: Known::Zero,
    force: Some(0xa00),
    analog: 0,
};

/// The steps of ours that write the registration's known values, from what is `found` and the bus as
/// the call's last transaction leaves it.
fn written_behind(found: Found, fill: u32, vendor: &[Step]) -> Vec<Step> {
    use analog_i2c::{bbtop, saradc, txrf, ulp_bod};
    use fe::tx_dc_measurement_control_status as tx_dc;
    use fe::{estimator_control as estimator, status_clock_force as force};

    // What the devices answer: no measurement, and the front end at rest.
    let answered = tx_dc::MEASUREMENT_READY_MASK
        | tx_dc::Q_COMPARATOR_HIGH_MASK
        | tx_dc::I_COMPARATOR_HIGH_MASK;
    let mut steps = Vec::new();
    let mut modify = |offset: usize, word: u32, clear: u32| {
        let left = word & !clear;
        for (direction, value) in [(Direction::Read, word), (Direction::Write, left)] {
            steps.extend(Offset::of_usize(offset).map(|offset| {
                Step::Access(RawAccess {
                    region: regions::fe::REGION,
                    offset,
                    width: Width::Word,
                    direction,
                    value,
                })
            }));
        }
        left
    };
    let stands = |written: u32| match found.known {
        Known::AsBegun => fill,
        Known::Zero => fill & !written,
    };
    let word = modify(
        tx_dc::OFFSET,
        stands(tx_dc::MEASUREMENT_ENABLE_MASK | tx_dc::MEASUREMENT_START_MASK) & !answered,
        tx_dc::MEASUREMENT_ENABLE_MASK,
    );
    modify(tx_dc::OFFSET, word, tx_dc::MEASUREMENT_START_MASK);
    let word = modify(
        estimator::OFFSET,
        stands(estimator::MEASUREMENT_START_MASK | estimator::ESTIMATOR_ENABLE_MASK),
        estimator::MEASUREMENT_START_MASK,
    );
    modify(estimator::OFFSET, word, estimator::ESTIMATOR_ENABLE_MASK);
    let forces = force::TX_FORCE_MASK | force::RX_FORCE_MASK;
    let force = stands(force::TX_CLOCK_ENABLE_PAIR_MASK) & !force::BUSY_MASK;
    modify(
        force::OFFSET,
        found.force.map_or(force, |held| force & !forces | held),
        force::TX_CLOCK_ENABLE_PAIR_MASK,
    );
    // The vendor's `phy_iq_est_disable` holds 1 us between its two writes.
    steps.insert(6, Step::Time(Time::Hold(RunDuration::from_micros(1))));

    let field = |field: Field, value: u8| {
        let written = field.place(value)?.apply(found.analog);
        Some([
            (field.address(), ReadWrite::Read, found.analog),
            (field.address(), ReadWrite::Write, written),
        ])
    };
    let byte = |address: Address, value: u8| Some([(address, ReadWrite::Write, value)]);
    let commands = byte(bbtop::rf_close_control::ADDRESS, 0x07)
        .into_iter()
        .flatten()
        .chain(
            [
                bbtop::tx_iq_loopback_enable::TX_IQ_LOOPBACK_ENABLE,
                ulp_bod::rc_calibration_dout_path_enable::RC_CALIBRATION_DOUT_PATH_ENABLE,
                txrf::rc_calibration_enable::RC_CALIBRATION_ENABLE,
            ]
            .into_iter()
            .filter_map(|enable| field(enable, 0))
            .flatten(),
        )
        .chain(
            byte(saradc::adc_sar2_initial_code_low_addr::ADDRESS, 0x78)
                .into_iter()
                .flatten(),
        );
    for (address, direction, byte) in commands {
        steps.extend(transaction(vendor, address, direction, byte));
    }
    steps
}

/// One transaction of the bus as the call's last one is made: the selection of the hosts, read and
/// written as it stands, a read's slave of its own, the command, and the wait for its host where the call's
/// own commands found it busy.
fn transaction(vendor: &[Step], address: Address, direction: ReadWrite, byte: u8) -> Vec<Step> {
    let Some(route) = analog_i2c::route(analog_i2c::Profile::LibphyNormal, address.block()) else {
        return Vec::new();
    };
    // Its four steps, and the wait: the selection's read and write, the slave's, the command.
    let made = match vendor {
        [made @ .., Step::Time(Time::Wait { .. })] => made,
        _ => vendor,
    };
    let Some(
        [
            _,
            Step::Access(selected),
            Step::Access(slave),
            Step::Command(_),
        ],
    ) = made.last_chunk::<4>()
    else {
        return Vec::new();
    };
    let mut steps = vec![
        Step::Access(RawAccess {
            direction: Direction::Read,
            ..*selected
        }),
        Step::Access(*selected),
    ];
    if direction == ReadWrite::Read {
        let [low, middle, high] = route.read_mask_octets();
        steps.push(Step::Access(RawAccess {
            value: u32::from_le_bytes([low, middle, high, 0xff]),
            ..*slave
        }));
    }
    steps.push(Step::Command(Command {
        host: route.host,
        direction,
        address,
        byte,
    }));
    steps.extend(vendor.windows(2).find_map(|pair| match pair {
        [
            Step::Command(_),
            Step::Time(Time::Wait {
                word,
                bound,
                pace,
                ended,
            }),
        ] => Some(Step::Time(Time::Wait {
            word: Word {
                offset: control_word(route.host),
                ..*word
            },
            bound: *bound,
            pace: *pace,
            ended: *ended,
        })),
        _ => None,
    }));
    steps
}
