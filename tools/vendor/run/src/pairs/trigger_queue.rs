//! The pair of `mac_tx_set_tb`, by which a queue's chain may go as the answer to a Trigger, against ours
//! (`Mac::prepare_he_trigger_based_queue`).

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::{Reg, Segment};
use oer_ip_espressif_wifi_mac_block::registers::software_bsr;
use oer_ip_espressif_wifi_mac_block::{
    MacHeMpduLength, MacHeTbProgram, MacHeTbQueue, MacHeTbTidLimit, MacHeTid, with_open,
};
use oer_portable_machine_model::{Direction, JournalLog, RawAccess, offset};
use oer_portable_values_address_space::{Address, Image as Space, Offset};
use oer_portable_values_bounded::{Index, bits::U32};

use super::mac_start::{OPERATING_SYSTEM, operating_system};
use super::{Devices, Made, Pair, Start, Step, Structures, structure};

/// The octets of the MSDUs of a chain's frames, in their order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Frames {
    /// So many of 1 500.
    Alike(usize),
    /// 1 500, 60 and 700.
    Unlike,
}

impl Frames {
    fn octets(self) -> Vec<u16> {
        match self {
            Self::Alike(count) => vec![1_500; count],
            Self::Unlike => vec![1_500, 60, 700],
        }
    }
}

/// A chain that is let go for a Trigger.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Case {
    queue: MacHeTbQueue,
    tid: MacHeTid,
    limit: MacHeTbTidLimit,
    frames: Frames,
}

/// One frame of traffic identifier 0 on queue two, by the limit of the vendor's configuration.
const ONE: Case = Case {
    queue: MacHeTbQueue::Two,
    tid: Index::constant::<0>(),
    limit: MacHeTbTidLimit::Three,
    frames: Frames::Alike(1),
};

const CASES: [Case; 11] = [
    ONE,
    Case {
        queue: MacHeTbQueue::Zero,
        tid: Index::constant::<7>(),
        ..ONE
    },
    Case {
        queue: MacHeTbQueue::One,
        tid: Index::constant::<5>(),
        frames: Frames::Alike(3),
        ..ONE
    },
    Case {
        queue: MacHeTbQueue::Three,
        frames: Frames::Alike(24),
        ..ONE
    },
    Case {
        frames: Frames::Alike(32),
        ..ONE
    },
    // The other limits.
    Case {
        limit: MacHeTbTidLimit::Two,
        tid: Index::constant::<7>(),
        frames: Frames::Alike(2),
        ..ONE
    },
    Case {
        limit: MacHeTbTidLimit::Four,
        tid: Index::constant::<1>(),
        ..ONE
    },
    Case {
        limit: MacHeTbTidLimit::One,
        queue: MacHeTbQueue::Three,
        frames: Frames::Alike(18),
        ..ONE
    },
    // More than thirty-two, for which the vendor has a second word of free entries.
    Case {
        limit: MacHeTbTidLimit::One,
        frames: Frames::Alike(64),
        ..ONE
    },
    // Of which the vendor counts the first three times.
    Case {
        frames: Frames::Unlike,
        ..ONE
    },
    Case {
        queue: MacHeTbQueue::Zero,
        frames: Frames::Unlike,
        ..ONE
    },
];

/// The pair.
pub const PAIR: Pair<Case> = Pair {
    name: "trigger-queue",
    vendor: "mac_tx_set_tb",
    ours: "oer_ip_espressif_wifi_mac_block::Mac::prepare_he_trigger_based_queue",
    start: Start::MacInstalled,
    first: None,
    arguments: |_| vec![(Reg::A0, QUEUE.get())],
    structures: Some(Structures {
        given,
        left: |_| Vec::new(),
    }),
    pointers: &OPERATING_SYSTEM,
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &CASES,
    starts: super::Starts::ZerosAndOnes,
    models: super::as_written,
    run_ours,
    answered: &[],
    differences: &[
        "the octets that wait are the sum of the frames', not the first's once for each",
    ],
    expected: super::Expected::CaseFrom(expected),
};

/// Where the vendor's structures lie: the queue's, his configuration, which he reads through a pointer
/// that the installation leaves at zero, and the frames', each with its four.
const QUEUE: Address<Space> = Address::new(0xfffd_0000);
const CONFIGURATION: Address<Space> = Address::new(0);
const FRAMES: u32 = 0xfff0_0000;
const STRUCTURE: u32 = 0x400;
const EACH: u32 = 5 * STRUCTURE;

/// What an MPDU has beside its MSDU, a header and a FCS: another number than the MSDU's.
const AROUND: u16 = 30;

/// Structure `which` of the frame at `place`.
fn of_frame(place: usize, which: u32) -> Address<Space> {
    let place = u32::try_from(place).unwrap_or(0);
    Address::new(
        FRAMES
            .wrapping_add(place.wrapping_mul(EACH))
            .wrapping_add(which.wrapping_mul(STRUCTURE)),
    )
}

/// What the vendor reads of a chain.
///
/// SOURCE: Blobray `function-records` of `mac_tx_set_tb` and `mac_tx_set_mplen` on
/// `pin:esp32s31/libpp`.
fn given(case: Case) -> Vec<Segment> {
    let limit: u8 = match case.limit {
        MacHeTbTidLimit::One => 1,
        MacHeTbTidLimit::Two => 2,
        MacHeTbTidLimit::Three => 3,
        MacHeTbTidLimit::Four => 4,
    };
    let mut segments = operating_system();
    segments.push(structure(CONFIGURATION, &[(0x5c, &[limit])]));
    segments.push(structure(
        QUEUE,
        &[
            (0, &of_frame(0, 0).get().to_le_bytes()),
            (4, &[case.queue as u8]),
        ],
    ));
    let frames = case.frames.octets();
    let count = u8::try_from(frames.len()).unwrap_or(0);
    for (place, octets) in frames.iter().enumerate() {
        let is_last = place.saturating_add(1) == frames.len();
        let next = if is_last {
            0
        } else {
            of_frame(place.saturating_add(1), 0).get()
        };
        let [frame, buffer, length, descriptor, flags] =
            [0, 1, 2, 3, 4].map(|which| of_frame(place, which));
        segments.extend([
            structure(
                frame,
                &[
                    (4, &buffer.get().to_le_bytes()),
                    (8, &descriptor.get().to_le_bytes()),
                    (0x1b, &[count]),
                    (0x22, &octets.to_le_bytes()),
                    (0x24, &[0, 0, count, 0]),
                    (0x30, &next.to_le_bytes()),
                    (0x34, &flags.get().to_le_bytes()),
                ],
            ),
            structure(buffer, &[(4, &length.get().to_le_bytes())]),
            // The MPDU's octets, and no software's HE Control.
            structure(
                length,
                &[
                    (0, &u32::from(octets.wrapping_add(AROUND)).to_le_bytes()),
                    (4, &[0; 4]),
                ],
            ),
            // The chain's end.
            structure(
                descriptor,
                &[(0, &(u32::from(is_last) << 30).to_le_bytes())],
            ),
            structure(flags, &[(4, &case.tid.to_u32().to_le_bytes())]),
        ]);
    }
    segments
}

fn run_ours<'c>(
    case: Case,
    _: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    let lengths: Vec<MacHeMpduLength> = case
        .frames
        .octets()
        .into_iter()
        .filter_map(|octets| {
            MacHeMpduLength::new(U32::field::<0>(octets.wrapping_add(AROUND).into()))
        })
        .collect();
    let [first, further @ ..] = lengths.as_slice() else {
        return Err("a chain has a frame".to_owned());
    };
    let program = MacHeTbProgram::new(
        case.limit,
        case.queue,
        case.tid,
        (*first, further),
        U32::field::<0>(queued(case)),
    )
    .map_err(|refused| format!("{refused:?}"))?;
    with_open(
        log,
        oer_soc_espressif_esp32s31_testing_models::regions::wifi_mac::Instance,
        |mac| mac.prepare_he_trigger_based_queue(program),
    );
    Ok(Made::accesses(log))
}

/// The octets of the MSDUs that wait.
fn queued(case: Case) -> u32 {
    case.frames.octets().into_iter().map(u32::from).sum()
}

/// The software's buffer status of each queue.
const STATUS: [Offset; 4] = [
    offset!(software_bsr::OFFSET),
    offset!(software_bsr::OFFSET + software_bsr::STRIDE),
    offset!(software_bsr::OFFSET + 2 * software_bsr::STRIDE),
    offset!(software_bsr::OFFSET + 3 * software_bsr::STRIDE),
];

/// How ours differs from the vendor's, computed from the vendor's steps:
///
/// **The octets that wait are the sum of the frames'**, not the first's once for each: the vendor adds the
/// first frame's `+0x22` at each frame (`mac_tx_set_tb` +0x12e), which is the sum where the frames are alike.
/// The accesses and their order are the vendor's, and so is each value but the one of `SOFTWARE_BSR`.
/// SOURCE: Blobray `function-records` of `mac_tx_set_tb` on `pin:esp32s31/libpp`; IEEE Std 802.11-2024,
/// 9.2.4.5.6, by which a queue's size is the amount of its buffered traffic.
fn expected(case: Case, _: u32, vendor: &[Step]) -> Vec<Step> {
    vendor
        .iter()
        .map(|step| match step {
            Step::Access(access)
                if access.direction == Direction::Write && STATUS.contains(&access.offset) =>
            {
                Step::Access(RawAccess {
                    value: access.value & !software_bsr::VALUE_MASK | queued(case),
                    ..*access
                })
            }
            other => *other,
        })
        .collect()
}
