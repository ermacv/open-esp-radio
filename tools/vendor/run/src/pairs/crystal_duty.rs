//! The pair of `phy_xtal_duty_cal_init`: the library's calibration of the crystal's duty against ours
//! (`crystal_duty`), from the same models, over a chip that a power cycle left and over one that an earlier
//! calibration did.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_ip_espressif_i2c_ana_mst_model::{
    AnalogAsWritten, AnalogSpace, Command, HostScript, ReadWrite,
};
use oer_portable_machine_model::{JournalLog, RunInstant, host_idle::HostIdle};
use oer_soc_espressif_esp32s31_drivers_radio_phy::hooked::with_sensed_hardware;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    FIRST_PASS, crystal_duty,
    record::{PhyRecord, WaitSite},
};
use oer_soc_espressif_esp32s31_ip_modem_syscon_model::WifiBaseband;
use oer_soc_espressif_esp32s31_root::analog_i2c::ulp_bod::{
    xtal_duty_candidate, xtal_duty_initial,
};
use oer_soc_espressif_esp32s31_testing_models::analog::AnalogMaster;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;

use super::left_out::{Gone, left_out, read_of};
use super::{Devices, Pair, Start, Step};

/// The duty that stands there as the calibration begins.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stands {
    /// A power cycle's.
    PowerCycle,
    /// One that a calibration before it chose.
    Chosen,
}

impl Stands {
    /// SOURCE: HW_S31_CRYSTAL_DUTY_POWERS_20261229: 63 behind each power cycle; 28 to 30 behind
    /// one warm registration after another.
    const fn duty(self) -> u8 {
        match self {
            Self::PowerCycle => BEGINNING,
            Self::Chosen => 28,
        }
    }
}

const CASES: [Stands; 2] = [Stands::PowerCycle, Stands::Chosen];

/// Where ours begins every search.
const BEGINNING: u8 = 63;
/// The candidates of a pass.
const CANDIDATES: u8 = 24;

/// The pair.
pub const PAIR: Pair<Stands> = Pair {
    name: "crystal-duty",
    vendor: "phy_xtal_duty_cal_init",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_phy::crystal_duty",
    start: Start::RomInLibrary,
    first: None,
    // Nothing printed.
    arguments: |_| vec![(Reg::A0, 0)],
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
        "the duty that stands there is not read",
        "every search begins at the duty of a power cycle",
    ],
    expected: super::Expected::Call(expected),
};

fn models(case: Stands) -> Devices {
    let space = AnalogAsWritten::new(0);
    space.written(
        xtal_duty_initial::ADDRESS,
        case.duty(),
        RunInstant::from_micros(0),
    );
    PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(HostScript::Idle(HostIdle::AtFirstRead), space),
        super::written(),
    )
}

fn run_ours<'c>(
    _case: Stands,
    counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<super::Made, String> {
    let mut record = PhyRecord::CLEAN;
    with_sensed_hardware(log, |hardware| {
        crystal_duty::<_>(
            counter,
            hardware,
            FIRST_PASS,
            &mut record,
            WaitSite::CrystalDuty,
        )
    })
    .map_err(|fault| format!("{fault:?}, the record's last wait {:?}", record.last()))
    .map(|_| super::Made::accesses(log))
}

/// The vendor's first candidate round the duty that stands there.
///
/// SOURCE: BLOB_LIBPHY_PHY_XTAL_DUTY_CAL.
const fn first_candidate(stands: u8) -> u8 {
    // Each range begins at or above what is taken off: no wrap.
    match stands {
        0..=11 => stands,
        12..=47 => stands.wrapping_sub(12),
        _ => stands.wrapping_sub(CANDIDATES),
    }
}

/// The vendor's steps of the first transaction that ours leaves out.
pub(super) const INITIAL: [Gone; 4] = read_of(xtal_duty_initial::ADDRESS, 1 << 8);

/// How ours differs from the vendor's `phy_xtal_duty_cal_init`, computed from the vendor's steps: the
/// vendor's, but
///
/// 1. **the duty that stands there is not read.** The vendor's first transaction reads it (ULP_BOD 9):
///    its selection, its slave, its command and the read of the selection with which the next one begins are
///    dropped ([`INITIAL`]), so that the next one finds the selection of the hosts as this one found it.
/// 2. **every search begins at the duty of a power cycle.** The vendor writes the duty that he read
///    ahead of each pass, searches 24 candidates from a first that it gives, and writes back the
///    duty found before. Ours writes 63 there, and the candidates from 39: each write of a pass is the
///    vendor's in its place, its duty moved as the first candidate is; what the first pass writes back is the
///    initial data's on both sides. Behind a power cycle the two are one.
///
/// The hold of the RX DCO's control inside each pass has the differences of its own pair, `dco-xtal-duty`.
///
/// SOURCE: HW_S31_CRYSTAL_DUTY_POWERS_20261229; the owner's word, 2026-12-29.
fn expected(vendor: &[Step]) -> Vec<Step> {
    let vendor = super::dco_control::behind_the_first(super::dco_control::expected(vendor));
    let stands = vendor.iter().find_map(|step| match step {
        Step::Command(command)
            if command.direction == ReadWrite::Read
                && command.address == xtal_duty_initial::ADDRESS =>
        {
            Some(command.byte)
        }
        _ => None,
    });
    // Where the vendor reads none, the first item says so and the pair parts.
    let stands = stands.unwrap_or(BEGINNING);
    let vendor = left_out(&vendor, &INITIAL);
    let moved = |duty: u8| {
        duty.wrapping_sub(first_candidate(stands))
            .wrapping_add(first_candidate(BEGINNING))
    };
    // A pass writes the duty 26 times: the beginning, the 24 candidates, the one written back.
    const BEGINS: [usize; 2] = [0, 26];
    const FIRST_WRITTEN_BACK: usize = 25;
    let mut writes = 0_usize;
    vendor
        .iter()
        .map(|step| match step {
            Step::Command(command)
                if command.direction == ReadWrite::Write
                    && command.address == xtal_duty_candidate::ADDRESS =>
            {
                let byte = match writes {
                    FIRST_WRITTEN_BACK => command.byte,
                    write if BEGINS.contains(&write) => BEGINNING,
                    _ => moved(command.byte),
                };
                writes = writes.saturating_add(1);
                Step::Command(Command { byte, ..*command })
            }
            other => *other,
        })
        .collect()
}
