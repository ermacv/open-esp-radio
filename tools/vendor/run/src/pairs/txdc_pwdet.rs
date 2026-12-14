//! The pair of `phy_txdc_cal_pwdet_init`: the library's TX DC through the
//! power detector against ours (`tx_dc_pwdet`, the procedure inside its
//! fields' level), from the same models.

use oer_chips_esp32s31_hal::radio::phy::{
    devices::{Conversion, PbusScript, PhyDevices, Samples, Sar, SarScript, WifiBaseband},
    registers::journal::{HostIdle, RadioMemories, with_sensed_hardware},
};
use oer_chips_esp32s31_radio_phy::{
    PhyTxDcPwdetMode, RomShortDelay, TxDc, Unwatched, record::PhyRecord,
};
use oer_tools_analysis_journal_run::planes::Mark;
use oer_tools_analysis_riscv_execute::Reg;
use oer_tools_test_journal::{AsWritten, JournalLog};

use super::{Devices, Pair, Start, Step};

/// Which call of the vendor's a case makes: ours is the level the call
/// stands for, in the mode it names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Use {
    /// `phy_bb_init`'s call, `(1, 0, 0)`: Wi-Fi's.
    Registration,
    /// `phy_bt_tx_gain_init`'s call, `(1, 0, 1)`: Bluetooth's.
    Bluetooth,
}

const CASES: [Use; 2] = [Use::Registration, Use::Bluetooth];

/// The pair.
pub const PAIR: Pair<Use> = Pair {
    name: "txdc-pwdet",
    vendor: "phy_txdc_cal_pwdet_init",
    ours: "oer_chips_esp32s31_radio_phy::tx_dc_pwdet",
    start: Start::InLibrary,
    arguments,
    cases: &CASES,
    models,
    run_ours,
    differences: &[],
    expected,
};

/// The vendor's arguments, as its callers pass them. SOURCE: Blobray
/// `call-arguments --symbol phy_txdc_cal_pwdet_init` over
/// `pin:esp32s31/rom` and `pin:esp32s31/libphy`: `phy_bb_init` +0x88
/// `(1, 0, 0)`, `phy_bt_tx_gain_init` +0x48 `(1, 0, 1)`.
fn arguments(case: Use) -> Vec<(Reg, u32)> {
    let a2 = match case {
        Use::Registration => 0,
        Use::Bluetooth => 1,
    };
    vec![(Reg::A0, 1), (Reg::A1, 0), (Reg::constant::<12>(), a2)]
}

/// The models: every conversion ready at once, the sample a residual
/// offset of the DCO codes PBUS last forced, the hosts idle.
fn models(_case: Use) -> Devices {
    let mut devices = PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AsWritten,
    );
    devices.fe.sar = Sar::new(SarScript {
        ready: Conversion::After(0),
        samples: Samples::OfDcos(residual),
    });
    devices
}

/// A residual offset's power, a bowl whose least lies at the codes 0x104
/// and 0xfb of the second paths of DCO A and DCO B (made up for the pair:
/// each search has a least to find).
fn residual([a, b]: [u16; 2]) -> u16 {
    let rise = |code: u16, least: u16| code.abs_diff(least).saturating_pow(2);
    100_u16
        .saturating_add(rise(a, 0x104))
        .saturating_add(rise(b, 0xfb))
}

/// Ours: the level over rows of zero (the vendor's `phy_param` of the
/// linked image, zero until written), and how it ended.
fn run_ours<'c>(
    case: Use,
    counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
    memories: RadioMemories,
) -> Result<usize, String> {
    let mut record = PhyRecord::CLEAN;
    let mode = match case {
        Use::Registration => PhyTxDcPwdetMode::Wifi,
        Use::Bluetooth => PhyTxDcPwdetMode::Bluetooth,
    };
    with_sensed_hardware(log, memories, |hardware| {
        let mut dc = TxDc::UNMEASURED;
        oer_chips_esp32s31_radio_phy::tx_dc_pwdet::<RomShortDelay, _, _>(
            counter,
            hardware,
            &mut dc,
            mode,
            &mut Unwatched,
            &mut record,
        )
        .map(|_| ())
        .map_err(|fault| format!("{fault:?}"))
    })
    .map_err(|error| format!("{error:?}"))
    .and_then(|ended| ended)
    .map(|()| log.entries().len())
}

/// How ours differs from the vendor's `phy_txdc_cal_pwdet_init`, computed
/// from the vendor's steps.
fn expected(_case: Use, vendor: &[Step]) -> Vec<Step> {
    vendor.to_vec()
}
