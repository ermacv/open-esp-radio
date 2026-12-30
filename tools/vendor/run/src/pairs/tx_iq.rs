//! The pair of the TX IQ's calibration: the ROM's `phy_rfcal_txiq` in its two forms against
//! [`tx_iq_calibration`].

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_fe_block::registers::tone_path_0_control;
use oer_portable_machine_model::offset;
use oer_portable_machine_model::{Direction, JournalLog, RawAccess};
use oer_portable_values_address_space::{Address, Image, Offset};
use oer_soc_espressif_esp32s31_drivers_radio_phy::hooked::with_sensed_hardware;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    PhyConfig, PhyState, PhyTxCalibrationParameters, PhyTxIqCalibrationRequest,
    PhyTxIqCalibrationVariant, REGISTRATION_CHANNEL, ToneAttenuation, ToneSelector,
    TransmitDcPoints, record::PhyRecord, tx_iq_calibration,
};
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
    starts: super::Starts::ZerosAndOnes,
    models: super::as_written,
    run_ours,
    answered: &[],
    differences: &[
        "the tone's word is not read before the measurement",
        "the end takes back the arm, the mode and the polarity, where the word read is stored back",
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
const TONE: Offset = offset!(tone_path_0_control::OFFSET);
/// The access `step` makes of the word at `offset`.
fn of(step: &Step, offset: Offset) -> Option<RawAccess> {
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
/// 1. **the tone's word is not read before the measurement.** The vendor reads the word that it will
///    write back (`fe+0x41c`) behind the environment's entry; ours keeps nothing found. It is the first
///    read of the word that no write of it follows at once.
/// 2. **the end takes back what the measurement set.** The vendor's last write of the word stores what it
///    read, without a read of its own: the path disarmed at the selector and the attenuation of whoever used it last. Ours
///    clears the arm, the mode and the polarity by an update, which reads the word first: that read is
///    added, of the value the word holds, that of the access before; the selector and the attenuation stay the
///    measurement's.
///
/// SOURCE: ROM `phy_rfcal_txiq` (+0x72 and +0xca). Every start of a tone writes the word's fields before it arms the
/// path (`Baseband::end_txiq_mismatch_power` of the front end's unit names them), so nobody reads what stands
/// there; the owner's word on what is found and written back, 2026-11-28.
fn expected(vendor: &[Step]) -> Vec<Step> {
    use oer_ip_espressif_fe_block::registers::tone_path_0_control as tone;
    /// The word's fields that the measurement sets and nobody else.
    const TAKEN_BACK: u32 = tone::TONE_ENABLE_OR_ARM_MASK
        | tone::BITS_19_21_OPAQUE_MASK
        | tone::TXIQ_POLARITY_IMAGE_MASK;
    let read = vendor.windows(2).position(|pair| match pair {
        [step, next] => of_tone(step, Direction::Read) && !of_tone(next, Direction::Write),
        _ => false,
    });
    let restored = vendor
        .iter()
        .rposition(|step| of_tone(step, Direction::Write));
    let mut expected = Vec::with_capacity(vendor.len());
    let mut held = None;
    for (at, step) in vendor.iter().enumerate() {
        let accessed = of(step, TONE);
        match (accessed, held) {
            _ if Some(at) == read => {}
            (Some(stored), Some(held)) if Some(at) == restored => {
                expected.push(Step::Access(RawAccess {
                    direction: Direction::Read,
                    value: held,
                    ..stored
                }));
                expected.push(Step::Access(RawAccess {
                    value: held & !TAKEN_BACK,
                    ..stored
                }));
            }
            _ => expected.push(*step),
        }
        held = accessed.map(|access| access.value).or(held);
    }
    expected
}
