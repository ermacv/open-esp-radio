//! The pair of `trc_set_bf_report_rate`, the rate of a sounding's report by a link's metric, against
//! ours: the rate policy's `sounding_report` and the MAC's `Mac::set_beamforming_report_rate`.
//!
//! The vendor's function runs with its two leaves, `hal_he_set_bf_report_rate` and
//! `hal_he_set_ersu_ack_rate`. Its metric is the one that `rcUpSched` and `rcLowerSched` make of the
//! case ([`Case::metric`]).

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::{Reg, Segment};
use oer_ip_espressif_wifi_mac_block::with_open;
use oer_portable_machine_model::{Direction, JournalLog, RawAccess};
use oer_portable_values_address_space::{Address, Image as Space};
use oer_protocols_ieee80211_wire::power::{Dbm, Snr};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::he::report_rate;
use oer_soc_espressif_family_radio_ieee80211_policy::rate_control::{
    DcmReceive, HeLowMetricReportFeatures, Ofdm6M, sounding_report,
};

use super::{Devices, Made, Pair, Start, Step, Structures};

/// A link as a rate of it moves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Case {
    /// The filtered signal-to-noise ratio of the peer's answers.
    snr: Snr,
    /// The noise floor that the MAC measures then.
    floor: Dbm,
    /// What the peer takes: DCM, and HE in the extended range.
    dcm: DcmReceive,
    extended_range: bool,
    /// Whether it has OFDM at 6 Mb/s, for which the vendor does not ask.
    ofdm_6m: Ofdm6M,
}

impl Case {
    const fn of(snr: i8, floor: i8) -> Self {
        Self {
            snr: Snr::new(snr),
            floor: Dbm::new(floor),
            dcm: DcmReceive::Supported,
            extended_range: true,
            ofdm_6m: Ofdm6M::Supported,
        }
    }

    /// The vendor's metric: the ratio less the floor, narrowed to a signed octet.
    ///
    /// SOURCE: Blobray `function-records` of `rcUpSched`, `+0x3c` to `+0x5a`, and of `rcLowerSched`,
    /// `+0x36` to `+0x56`, on `pin:esp32s31/libpp`; `read_hw_noisefloor` gives quarters of a dB, which
    /// both round to whole ones.
    const fn metric(self) -> i8 {
        self.snr.db().wrapping_sub(self.floor.get())
    }

    const fn features(self) -> HeLowMetricReportFeatures {
        HeLowMetricReportFeatures {
            dcm_receive: self.dcm,
            extended_range_single_user_permitted: self.extended_range,
            ofdm_6m: self.ofdm_6m,
        }
    }
}

const CASES: [Case; 14] = [
    // Both sides of the threshold by a floor of zero, where the two metrics are one.
    Case::of(14, 0),
    Case::of(13, 0),
    Case {
        dcm: DcmReceive::Unsupported,
        ..Case::of(13, 0)
    },
    Case {
        extended_range: false,
        ..Case::of(13, 0)
    },
    Case::of(i8::MIN, 0),
    // A floor as it is on the air: the vendor's metric is 115 and says as ours does,
    Case::of(20, -95),
    // then 100, of a link that ours finds bad,
    Case::of(5, -95),
    Case {
        dcm: DcmReceive::Unsupported,
        ..Case::of(13, -95)
    },
    // and past 127 it wraps: a good link is bad to him.
    Case::of(32, -95),
    Case::of(33, -95),
    Case {
        extended_range: false,
        ..Case::of(60, -95)
    },
    // A peer without 6 Mb/s: on a bad link without DCM, with both features, and on a good one.
    Case {
        dcm: DcmReceive::Unsupported,
        ofdm_6m: Ofdm6M::Unsupported,
        ..Case::of(13, 0)
    },
    Case {
        ofdm_6m: Ofdm6M::Unsupported,
        ..Case::of(13, 0)
    },
    Case {
        dcm: DcmReceive::Unsupported,
        ofdm_6m: Ofdm6M::Unsupported,
        ..Case::of(14, 0)
    },
];

/// The vendor's controller of the link.
const CONTROLLER: Address<Space> = Address::new(0xfff8_0000);

/// The pair.
pub const PAIR: Pair<Case> = Pair {
    name: "sounding-report",
    vendor: "trc_set_bf_report_rate",
    ours: "oer_soc_espressif_family_radio_ieee80211_policy::rate_control::sounding_report",
    start: Start::MacInstalled,
    first: None,
    arguments: |case| {
        vec![
            (Reg::A0, CONTROLLER.get()),
            (Reg::A1, i32::from(case.metric()).cast_unsigned()),
        ]
    },
    structures: Some(Structures {
        given,
        left: |_| Vec::new(),
    }),
    pointers: &super::mac_start::OPERATING_SYSTEM,
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &CASES,
    starts: super::Starts::ZerosAndOnes,
    models: super::as_written,
    run_ours,
    answered: &[],
    differences: &[
        "the metric is the ratio of the peer's answers, the noise floor not taken from it",
        "a peer without OFDM at 6 Mb/s gets the lowest index in its place",
    ],
    expected: super::Expected::CaseFrom(expected),
};

fn given(case: Case) -> Vec<Segment> {
    let dcm = u8::from(matches!(case.dcm, DcmReceive::Supported));
    let mut segments = super::mac_start::operating_system();
    segments.push(super::structure(
        CONTROLLER,
        &[(0x8f, &[dcm]), (0x90, &[u8::from(case.extended_range)])],
    ));
    segments
}

fn run_ours<'c>(
    case: Case,
    _: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    let report = sounding_report(case.snr, case.features());
    with_open(
        log,
        oer_soc_espressif_esp32s31_testing_models::regions::wifi_mac::Instance,
        |mac| mac.set_beamforming_report_rate(report_rate(report)),
    );
    Ok(Made::accesses(log))
}

/// Index zero of mode one, and the ordinary answers.
const LOWEST: (u32, u32) = (0x20, 0x80);
/// The MAC's code of OFDM at 6 Mb/s, and the same.
const OFDM_6M: (u32, u32) = (0x0b, 0x80);

/// One modulation's octet of the report's rate and one of an answer's in the extended range, as the
/// vendor has them for `metric`: three choices.
///
/// SOURCE: Blobray `function-records` of `trc_set_bf_report_rate`, `hal_he_set_bf_report_rate` and
/// `hal_he_set_ersu_ack_rate` on `pin:esp32s31/libpp`.
const fn octets(metric: i8, case: Case) -> (u32, u32) {
    match (metric > 13, case.dcm, case.extended_range) {
        // Index zero of mode one.
        (true, ..) => LOWEST,
        // Index zero of mode two, with DCM, in the extended range.
        (false, DcmReceive::Supported, true) => (0x40 | 0x80 | 0x100, 0xa0),
        (false, ..) => OFDM_6M,
    }
}

/// How ours differs from the vendor's `trc_set_bf_report_rate`, computed from the vendor's steps:
///
/// 1. **The metric is the ratio of the peer's answers, the noise floor not taken from it.** The ratio
///    has a noise of -96 dBm in it (`rcUpdateTxDone` adds 96 to the answer's level), and `rcUpSched`
///    and `rcLowerSched` take the measured one from it once more: with a floor of -95 dBm his metric is
///    above 13 at every ratio from -81 to 32, and at 33 and more it wraps below zero. The accesses and
///    their order are the vendor's; where the two metrics lie on one side of 13, each value is too.
///    The ratio by itself is what `rcUpdatePhyMode` gives the same function at the association.
///    SOURCE: Blobray `function-records` of `rcUpdateTxDone`, `rcUpSched`, `rcLowerSched` and
///    `rcUpdatePhyMode` on `pin:esp32s31/libpp`.
/// 2. **A peer without OFDM at 6 Mb/s gets the lowest index in its place**: the vendor chooses the rate
///    without asking for it. SOURCE: IEEE Std 802.11-2024, 10.6.5.8, by which a station does not transmit
///    at a rate that its receiver does not support.
fn expected(case: Case, fill: u32, vendor: &[Step]) -> Vec<Step> {
    let (report, answer) = match (octets(case.snr.db(), case), case.ofdm_6m) {
        (OFDM_6M, Ofdm6M::Unsupported) => LOWEST,
        (his, _) => his,
    };
    if (report, answer) == octets(case.metric(), case) {
        return vendor.to_vec();
    }
    // The vendor's stores: 16-QAM, QPSK and BPSK, nine bits each, and the four answers.
    let mut stores = [18, 9, 0]
        .map(|place| (0x1ff_u32, report, place))
        .into_iter()
        .chain([0, 8, 16, 24].map(|place| (0xff, answer, place)));
    let mut held = (None, fill);
    vendor
        .iter()
        .map(|step| {
            let Step::Access(access) = step else {
                return *step;
            };
            if held.0 != Some(access.offset) {
                held = (Some(access.offset), fill);
            }
            if access.direction == Direction::Write
                && let Some((width, value, place)) = stores.next()
            {
                held.1 = held.1 & !width.wrapping_shl(place) | value.wrapping_shl(place);
            }
            Step::Access(RawAccess {
                value: held.1,
                ..*access
            })
        })
        .collect()
}
