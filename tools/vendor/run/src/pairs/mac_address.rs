//! The pair of the ROM's `phy_get_mac_addr`, which ours has no counterpart of: the vendor's
//! registration reads the station's address to mark its calibration's data with it.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_portable_machine_model::JournalLog;
use oer_portable_values_address_space::{Address, Image, Offset};
use oer_soc_espressif_esp32s31_testing_models::regions::efuse;

use super::left_out::{Gone, left_out};
use super::{Devices, Pair, Start, Step, Structures};

/// The one case: the function takes the address's place alone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Read;

/// Where the vendor leaves the address.
const PLACE: Address<Image> = Address::new(0xfffd_1000);

/// The pair.
pub const PAIR: Pair<Read> = Pair {
    name: "mac-address",
    vendor: "phy_get_mac_addr",
    ours: "nothing",
    start: Start::RomInLibrary,
    first: None,
    arguments: |_| vec![(Reg::A0, PLACE.get())],
    structures: Some(Structures {
        given: |_| vec![super::structure(PLACE, &[])],
        left: |_| Vec::new(),
    }),
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &[Read],
    starts: super::Starts::ZerosAndOnes,
    models: super::as_written,
    run_ours: |_, _, log: &JournalLog<Devices, Mark>| Ok(super::Made::accesses(log)),
    answered: &[],
    differences: &["the station's address is not read: no calibration's data is marked with it"],
    expected: super::Expected::Call(expected),
};

/// The two words of the address.
const ADDRESS: [Offset; 2] = oer_soc_espressif_esp32s31_testing_models::words::BURNT_ADDRESS;

/// How ours differs from the vendor's `phy_get_mac_addr`, computed from the vendor's steps: the
/// vendor's, but
///
/// 1. **the station's address is not read.** The vendor's registration reads the two words of the
///    eFuse and puts the address into the calibration's data, by which its next start knows that the
///    data is this chip's (`phy_rfcal_data_check_new`). Ours keeps no calibration's data across a
///    start and so has nothing to mark. The reads are dropped, and nothing else is there.
///
/// SOURCE: ROM `phy_get_mac_addr`; Blobray `function-records --function phy_rfcal_data_check_new` over
/// `pin:esp32s31/libphy`.
fn expected(vendor: &[Step]) -> Vec<Step> {
    left_out(vendor, &GONE)
}

/// The vendor's steps that ours leaves out: each word read once.
pub(super) const GONE: [Gone; 2] = {
    let [low, high] = ADDRESS;
    [
        Gone::Read((efuse::REGION, low)),
        Gone::Read((efuse::REGION, high)),
    ]
};
