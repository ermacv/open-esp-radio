//! The pair of the TX IQ's calibration: the ROM's `phy_rfcal_txiq` in its two forms against
//! [`tx_iq_calibration`].

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_portable_machine_model::{Access, Direction, JournalLog};
use oer_portable_values_address_space::{Address, Image, Offset};
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    PhyConfig, PhyState, PhyTxCalibrationParameters, PhyTxIqCalibrationRequest,
    PhyTxIqCalibrationVariant, REGISTRATION_CHANNEL, ToneAttenuation, ToneSelector,
    TransmitDcPoints, record::PhyRecord, tx_iq_calibration,
};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware;
use oer_soc_espressif_esp32s31_testing_models::regions::fe;

use super::{Devices, Pair, Start, Step, Structures};

const CASES: [PhyTxIqCalibrationVariant; 2] = [
    PhyTxIqCalibrationVariant::Initial,
    PhyTxIqCalibrationVariant::Loopback,
];

/// The pair.
pub const PAIR: Pair<PhyTxIqCalibrationVariant> = Pair {
    name: "tx-iq",
    vendor: "phy_rfcal_txiq",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_phy::tx_iq_calibration",
    start: Start::RomInLibrary,
    first: None,
    arguments,
    structures: Some(Structures {
        given: |_| {
            let codes: Vec<u8> = POINTS
                .codes()
                .iter()
                .flat_map(|code| code.get().to_le_bytes())
                .collect();
            vec![super::structure(GIVEN, &[(0, &codes)])]
        },
        left: |_| Vec::new(),
    }),
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &CASES,
    fill: 0,
    models: super::as_written,
    run_ours,
    answered: &[],
    differences: &[
        "the tone's word is read before the environment is entered",
        "the tone's word is read before it is written back",
    ],
    expected: super::Expected::Call(expected),
};

/// The DC codes of the calibration's environment: zero, as those in the vendor's state, from which
/// its entry takes them once more.
const POINTS: TransmitDcPoints = TransmitDcPoints::UNMEASURED;
/// Where the vendor's DC codes lie.
const GIVEN: Address<Image> = Address::new(0xfffd_1000);
/// Where the vendor leaves the coefficients that it finds: behind the codes, in one structure.
const FOUND: Address<Image> = Address::new(0xfffd_1020);
/// The attenuation that the search begins from, in quarters of a decibel.
const ATTENUATION: u8 = 0x40;

/// The DC codes, the coefficients' place, the tone, the attenuation and the form.
///
/// SOURCE: Blobray `call-arguments --symbol phy_rfcal_txiq` over `pin:esp32s31/libphy`: the two
/// calls of `phy_txiq_cal_init`.
fn arguments(case: PhyTxIqCalibrationVariant) -> Vec<(Reg, u32)> {
    vec![
        (Reg::A0, 0),
        (Reg::A1, GIVEN.get()),
        (Reg::constant::<12>(), FOUND.get()),
        (Reg::constant::<13>(), 0x80),
        (Reg::constant::<14>(), u32::from(ATTENUATION)),
        (
            Reg::constant::<15>(),
            match case {
                PhyTxIqCalibrationVariant::Initial => 0,
                PhyTxIqCalibrationVariant::Loopback => 2,
            },
        ),
    ]
}

fn run_ours<'c>(
    variant: PhyTxIqCalibrationVariant,
    counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<super::Made, String> {
    // The vendor's are zero in its state too.
    let reference_codes = PhyState::new(PhyConfig::production())
        .calibration_snapshot(REGISTRATION_CHANNEL)
        .wifi
        .tx_reference_codes;
    let mut record = PhyRecord::CLEAN;
    with_sensed_hardware(log, |hardware| {
        tx_iq_calibration::<_, _>(
            counter,
            hardware,
            PhyTxIqCalibrationRequest {
                variant,
                environment: PhyTxCalibrationParameters { dco: POINTS },
                attenuation: ToneAttenuation::from_quarters(ATTENUATION.cast_signed()),
                selector: ToneSelector::Calibration,
                reference_codes,
            },
            &mut record,
        )
    })
    .map_err(|fault| format!("{fault:?}, the record's last wait {:?}", record.last()))
    .map(|_| super::Made::accesses(log))
}

/// The control word of the first tone's path.
const TONE: Offset = Offset::new(0x41c);
/// The word of the correction's mode, whose change begins the calibration.
const MODE: Offset = Offset::new(0xc0c);

/// The access `step` makes of the word at `offset`.
fn of(step: &Step, offset: Offset) -> Option<Access> {
    match step {
        Step::Access(access) if access.region == fe::REGION && access.offset == offset => {
            Some(*access)
        }
        _ => None,
    }
}

/// Whether `step` accesses the tone's word in `direction`.
fn of_tone(step: &Step, direction: Direction) -> bool {
    of(step, TONE).is_some_and(|access| access.direction == direction)
}

/// How ours differs from the vendor's `phy_rfcal_txiq`, computed from the vendor's steps: the
/// vendor's, but
///
/// 1. **the tone's word is read before the environment is entered.** The vendor reads the word it
///    will write back (`fe+0x41c`) behind the environment's entry; ours reads it where the level
///    that holds it is made, right behind the correction's mode (`fe+0xc0c`) that opens the
///    calibration. The step is moved with the value the vendor read: nothing between the two places
///    writes the word, or this pair parts. It is the first read of the word that no write of it
///    follows at once.
/// 2. **the tone's word is read before it is written back.** The vendor's last write of the word
///    stores what it read, without a read of its own; ours stores the same value by an update of
///    every field, which reads the word first. That read is added, of the value the word holds: that
///    of the access before.
///
/// SOURCE: ROM `phy_rfcal_txiq` (+0x72 and +0xca); why ours has the reads there: `ToneWord` in the PHY
/// crate's `tx/iq/procedure.rs`, which names what will remove the first, and
/// `Baseband::write_back_tone_control` of the front end's unit.
fn expected(vendor: &[Step]) -> Vec<Step> {
    let entered = vendor
        .iter()
        .take_while(|step| of(step, MODE).is_some())
        .count();
    let read = vendor.windows(2).position(|pair| match pair {
        [step, next] => of_tone(step, Direction::Read) && !of_tone(next, Direction::Write),
        _ => false,
    });
    let mut expected = vendor.to_vec();
    let restored = vendor
        .iter()
        .rposition(|step| of_tone(step, Direction::Write));
    let held = restored.and_then(|at| {
        let before = vendor.get(..at)?.iter().rev();
        before.filter_map(|step| of(step, TONE)).next()
    });
    // The later place first: the earlier move does not shift it.
    if let (Some(restored), Some(held)) = (restored, held) {
        let read = Access {
            direction: Direction::Read,
            ..held
        };
        expected.insert(restored, Step::Access(read));
    }
    if let Some(read) = read.filter(|read| *read >= entered) {
        let step = expected.remove(read);
        expected.insert(entered, step);
    }
    expected
}
