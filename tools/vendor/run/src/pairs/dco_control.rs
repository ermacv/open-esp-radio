//! The pairs of the RX DCO's control field, held cleared over a calibration: the three procedures
//! of the library that hold it (`phy_xtal_duty_cal`, `phy_set_rx_gain_table`,
//! `phy_pbus_rx_dco_cal_1step_new`) and the ROM's (`phy_pbus_rx_dco_cal`), each as a frame: the vendor's function runs with every call it
//! makes answered, ours is the level `ControlCleared` set up and taken down, with the one more
//! operation that `phy_set_rx_gain_table` makes itself behind it.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_journal_run::run::Answered;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_fe_block::registers::control;
use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::offset;
use oer_portable_machine_model::{Direction, JournalLog, RawAccess};
use oer_portable_values_address_space::{Address, Offset};
use oer_portable_values_bounded::Index;
use oer_soc_espressif_esp32s31_drivers_radio_phy::hooked::with_sensed_hardware;
use oer_soc_espressif_esp32s31_drivers_radio_phy::registers::baseband_agc;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{ControlCleared, fault::PhyFault, within};
use oer_soc_espressif_esp32s31_ip_modem_syscon_model::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;

use super::left_out::{Gone, left_out};
use super::{Devices, Pair, RunOurs, Start, Step, Structures, Unwritten};

/// What the vendor's stack holds where an answered call would have written it. Two octets show
/// that no step of the frame follows from one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stack(u8);

const CASES: [Stack; 2] = [Stack(0), Stack(0x55)];

/// The last index of the Wi-Fi bank's generated table, which the vendor's generator answers and
/// ours holds as a constant. SOURCE: `baseband`'s register init over the generated tables' 71 and
/// 75 (HW_S31_PHY_MARKS_20261223).
const LAST_GAIN: Index<128> = Index::constant::<71>();

/// The pair of `phy_xtal_duty_cal`.
pub const XTAL_DUTY: Pair<Stack> = frame(
    "dco-xtal-duty",
    "phy_xtal_duty_cal",
    // SOURCE: Blobray `call-arguments --symbol phy_xtal_duty_cal` over `pin:esp32s31/libphy`: the
    // first of its caller's two passes, nothing printed.
    |_| vec![(Reg::A0, 0x988), (Reg::A1, 0)],
    &[
        ("phy_i2c_writeReg_Mask", Answered::By(0)),
        ("phy_i2c_writeReg", Answered::By(0)),
        ("phy_set_rf_freq_offset_new", Answered::By(0)),
        ("phy_start_tx_tone_step_new", Answered::By(0)),
        ("phy_set_rxclk_en", Answered::By(0)),
        ("phy_set_txclk_en", Answered::By(0)),
        ("phy_pbus_debugmode", Answered::By(0)),
        ("phy_pbus_xpd_rx_on", Answered::By(0)),
        ("phy_pbus_force_test", Answered::By(0)),
        ("phy_pbus_rx_dco_cal", Answered::By(0)),
        ("ets_delay_us", Answered::By(0)),
        ("phy_get_rx_sig_pwr", Answered::By(0)),
        ("phy_pbus_xpd_rx_off", Answered::By(0)),
        ("phy_pbus_workmode", Answered::By(0)),
    ],
    None,
    held_alone,
);

/// The pair of `phy_set_rx_gain_table`.
pub const RX_GAIN_TABLE: Pair<Stack> = frame(
    "dco-rx-gain-table",
    "phy_set_rx_gain_table",
    // SOURCE: the same of `phy_set_rx_gain_table`: each of its three callers.
    |_| vec![(Reg::A0, 0x985), (Reg::A1, 0)],
    &[
        ("phy_set_rx_gain_cal_dc_new", Answered::By(0)),
        ("phy_gen_rx_gain_table", Answered::By(LAST_GAIN.to_u32())),
        ("phy_wr_rx_gain_mem_new", Answered::By(0)),
        ("phy_iq_corr_enable", Answered::By(0)),
    ],
    None,
    held_and_limited,
);

/// The pair of `phy_pbus_rx_dco_cal`, the ROM's whole calibration.
pub const WHOLE: Pair<Stack> = Pair {
    start: Start::RomInLibrary,
    ..frame(
        "dco-whole",
        "phy_pbus_rx_dco_cal",
        // SOURCE: the same of `phy_pbus_rx_dco_cal`: `phy_set_rx_gain_cal_iq_new`'s, the codes' place
        // its caller's own, nothing printed.
        |_| {
            vec![
                (Reg::A0, 0xfa0),
                (Reg::A1, GIVEN.get()),
                (Reg::constant::<12>(), 10),
                (Reg::constant::<13>(), 0),
                (Reg::constant::<14>(), 0),
            ]
        },
        &[
            ("phy_pbus_rd", Answered::By(0)),
            ("phy_pbus_force_test", Answered::By(0)),
            ("ets_delay_us", Answered::By(0)),
            ("phy_dc_iq_est", Answered::By(0)),
            ("phy_abs_temp", Answered::By(0)),
            ("phy_get_dco_comp", Answered::By(0)),
        ],
        Some(Structures {
            given: |_| vec![super::structure(GIVEN, &[(0, super::unused(4))])],
            left: |_| Vec::new(),
        }),
        held_alone,
    )
};

/// Where the vendor's one step is given what its caller's arguments name.
const GIVEN: Address<oer_portable_values_address_space::Image> = Address::new(0xfffd_1000);

/// The pair of `phy_pbus_rx_dco_cal_1step_new`.
pub const ONE_STEP: Pair<Stack> = frame(
    "dco-one-step",
    "phy_pbus_rx_dco_cal_1step_new",
    // SOURCE: the same of `phy_pbus_rx_dco_cal_1step_new`, `phy_rxdc_fine_cal` +0x66: the codes'
    // place, the convergence's and the measurement's its caller's own.
    |_| {
        vec![
            (Reg::A0, 0),
            (Reg::A1, 0),
            (Reg::constant::<12>(), 0x800),
            (Reg::constant::<13>(), GIVEN.get()),
            (Reg::constant::<14>(), GIVEN.get() + 0x20),
            (Reg::constant::<15>(), 0),
            (Reg::constant::<16>(), GIVEN.get() + 0x40),
        ]
    },
    &[
        ("phy_pbus_rd", Answered::By(0)),
        ("phy_pbus_force_test", Answered::By(0)),
        ("ets_delay_us", Answered::By(0)),
        ("phy_rxdc_est_min", Answered::By(0)),
        ("phy_abs_temp", Answered::By(0)),
        ("phy_get_data_sat", Answered::By(0)),
    ],
    Some(Structures {
        given: |_| vec![super::structure(GIVEN, &[(0, super::unused(4))])],
        left: |_| Vec::new(),
    }),
    held_alone,
);

/// A pair of these. Each names every function that the vendor's own code calls there, answered:
/// the pair is the frame, and what the calls do is on both sides the procedure held inside it.
/// SOURCE: Blobray `function-records` over `pin:esp32s31/libphy`, each function's call
/// relocations.
const fn frame(
    name: &'static str,
    vendor: &'static str,
    arguments: fn(Stack) -> Vec<(Reg, u32)>,
    answered: &'static [(&'static str, Answered)],
    structures: Option<Structures<Stack>>,
    run_ours: RunOurs<Stack>,
) -> Pair<Stack> {
    Pair {
        name,
        vendor,
        ours: "oer_soc_espressif_esp32s31_drivers_radio_phy::{ControlCleared, within}",
        start: Start::InLibrary,
        first: None,
        arguments,
        structures,
        pointers: &[],
        data: &[],
        stack: |Stack(octet)| Unwritten::Holds(octet),
        answers: super::Answers::Left,
        cases: &CASES,
        // Every word is ones, the field among them: what the vendor writes back is seen.
        starts: super::Starts::ZerosAndOnes,
        models,
        run_ours,
        answered,
        differences: &[
            "the field is not read before it is cleared",
            "the field is left at zero in place of the read value",
        ],
        expected: super::Expected::Start {
            pair: |_, vendor| expected_alone(vendor),
            // A run begins with the field at zero, and ours leaves it so.
            in_run: |_, vendor| expected(vendor),
        },
    }
}

fn models(_case: Stack) -> Devices {
    PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        super::written(),
    )
}

/// Ours of a frame that is the hold alone.
fn held_alone<'c>(
    _case: Stack,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<super::Made, String> {
    held(log, Limits::Kept)
}

/// Ours of `phy_set_rx_gain_table`, which writes the AGC's two limits behind the hold.
fn held_and_limited<'c>(
    _case: Stack,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<super::Made, String> {
    held(log, Limits::Written)
}

/// Whether the AGC's gain limits are written behind the hold.
#[derive(Clone, Copy)]
enum Limits {
    Kept,
    Written,
}

fn held(log: &JournalLog<Devices, Mark>, limits: Limits) -> Result<super::Made, String> {
    with_sensed_hardware(log, |hardware| {
        let held = within(ControlCleared::new(&mut *hardware), |_| {
            Ok::<(), PhyFault>(())
        });
        match limits {
            Limits::Kept => {}
            Limits::Written => baseband_agc(hardware).configure_rx_gain_limits(LAST_GAIN),
        }
        held.map_err(|fault| format!("{fault:?}"))
    })
    .map(|()| super::Made::accesses(log))
}

/// The RX DCO's control word, and its field, which the calibrations clear.
pub(crate) const CONTROL: Offset = offset!(control::OFFSET);
pub(crate) const FIELD: u32 = control::BITS_22_23_OPAQUE_MASK;

/// The access `step` makes of the control word.
fn of_control(step: &Step) -> Option<RawAccess> {
    match step {
        Step::Access(access)
            if access.region == oer_soc_espressif_esp32s31_testing_models::regions::fe::REGION
                && access.offset == CONTROL =>
        {
            Some(*access)
        }
        _ => None,
    }
}

/// [`expected`] of a call alone: the vendor's first read of the word is there, and the last write puts back the field
/// that it read. A run holds each of the calls by [`expected`], which cannot ask for the first, since a call that lies in
/// another one may have been held already.
fn expected_alone(vendor: &[Step]) -> Vec<Step> {
    let place = (
        oer_soc_espressif_esp32s31_testing_models::regions::fe::REGION,
        CONTROL,
    );
    let mut accesses = vendor.iter().filter_map(of_control);
    let read = accesses.next().map(|read| read.value & FIELD);
    let written = accesses.next_back().map(|written| written.value & FIELD);
    if read != written {
        return vendor.to_vec();
    }
    with_the_field_at_zero(left_out(vendor, &[Gone::Read(place)]))
}

/// How ours differs from each of the four, computed from the vendor's steps: the vendor's, but
///
/// 1. **the field is not read before it is cleared.** The vendor reads the word (`fe+0x434`) to
///    keep its bits 23:22, then reads it again to clear them; the first read is dropped: the one
///    whose next access of the word is a read too.
/// 2. **the field is left at zero in place of the read value.** The vendor's last write puts back
///    the bits it read; ours leaves the value that the field held at every point a stand run read
///    it, zero. Each write of the word has the field zero: the clearing one has it so already.
///
/// SOURCE: HW_S31_RX_DCO_CONTROL_ZERO_20261203 (the field is 0 at every point a stand run read it,
/// a calibration's own included); the owner's word: `CLAUDE.md`, "Set up, take down" (a stop keeps
/// nothing that a set-up read in order to write it back).
///
/// A call inside a call has its own two differences, and they are the same: the function changes
/// nothing where it has been applied already.
pub(super) fn expected(vendor: &[Step]) -> Vec<Step> {
    let of_word: Vec<(usize, Direction)> = vendor
        .iter()
        .enumerate()
        .filter_map(|(at, step)| of_control(step).map(|access| (at, access.direction)))
        .collect();
    let dropped: std::collections::BTreeSet<usize> = of_word
        .windows(2)
        .filter_map(|pair| match pair {
            [(at, Direction::Read), (_, Direction::Read)] => Some(*at),
            _ => None,
        })
        .collect();
    let kept = vendor
        .iter()
        .enumerate()
        .filter(|(at, _)| !dropped.contains(at))
        .map(|(_, step)| *step)
        .collect();
    with_the_field_at_zero(kept)
}

/// `steps`, the field zero in each read of the control word behind the first write of it, which left it so.
pub(super) fn behind_the_first(mut steps: Vec<Step>) -> Vec<Step> {
    let mut is_written = false;
    for step in &mut steps {
        let Some(direction) = of_control(step).map(|access| access.direction) else {
            continue;
        };
        if let Step::Access(access) = step
            && is_written
        {
            access.value &= !FIELD;
        }
        is_written |= direction == Direction::Write;
    }
    steps
}

/// `steps`, the field zero in each write of the control word (item 2 of [`expected`]).
fn with_the_field_at_zero(mut steps: Vec<Step>) -> Vec<Step> {
    for step in &mut steps {
        if of_control(step).is_some_and(|access| access.direction == Direction::Write)
            && let Step::Access(access) = step
        {
            access.value &= !FIELD;
        }
    }
    steps
}
