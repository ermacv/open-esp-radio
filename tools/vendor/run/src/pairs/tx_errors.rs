//! The two pairs of what an error's detail says of a chain: the vendor's `lmacProcessTxError` and
//! `lmacProcessTxRtsError`, which `lmacProcessTxComplete` calls for a completion's status four and one,
//! against ours ([`read`]), over every detail there is.
//!
//! **What is compared is the answer**: which end the detail is. The vendor's functions answer nothing
//! and call the end's own handler as their last step, so each handler is answered here by that end's
//! number ([`answer`]).
//!
//! They are the ROM's copies, which the firmware's link takes. For an RTS error without a name that
//! copy asks whether the frame's interface is enabled and drops the answer, where the library's own
//! logs behind the same question. The queue's frame is given for it.
//!
//! **The two statuses that neither function has, three and those above five.** The library's
//! `lmacProcessTxComplete` asserts there, which resets the chip; ours raises one indication, whose
//! answer is the port's stop. That one is read and not run. SOURCE:
//! `BLOB_LMAC_TX_COMPLETE_STATUS_DISPATCH_20261221`.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_journal_run::run::Answered;
use oer_analysis_riscv_execute::{Reg, Registers};
use oer_ip_espressif_wifi_mac_block::MacTxCompletionStatus;
use oer_portable_machine_model::JournalLog;
use oer_portable_values_address_space::{Address, Image as Space, Offset};
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::transmit::{EndIs, Read, read};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;

use super::mac_start::{OPERATING_SYSTEM, operating_system};
use super::{Answers, Datum, Devices, Made, Pair, Start, Step, Structures, structure};

/// The queue's frame and its flags, whose interface is the station's.
const FRAME: Address<Space> = Address::new(0xfff8_1000);
const FLAGS: Address<Space> = Address::new(0xfff8_2000);

/// An end's number in the answers: the vendor's four handlers, none, and the two
/// that ours has besides.
mod answer {
    /// `lmacProcessCollision`: it lost its slot.
    pub const COLLISION: u32 = 1;
    /// `lmacProcessAckTimeout`.
    pub const ACK_TIMEOUT: u32 = 2;
    /// `lmacProcessCtsTimeout`.
    pub const CTS_TIMEOUT: u32 = 3;
    /// `lmacProcessTxseckiderr`, and an RTS error's `lmacEndFrameExchangeSequence`.
    pub const KEY: u32 = 4;
    /// `ic_interface_enabled` as the last call, its answer dropped: no end at all.
    pub const NONE: u32 = 5;
    /// Ours: the stop cut it.
    pub const CUT: u32 = 6;
    /// Ours: what the hardware must not give.
    pub const ANOMALY: u32 = 7;
}

/// The error whose dictionary a detail is of.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// A transmission's, status four.
    Tx,
    /// Its RTS's, status one.
    Rts,
}

/// A detail of an error.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Detail {
    of: Error,
    octet: u8,
}

/// Every detail there is, `of` this error.
const fn every(of: Error) -> [Detail; 256] {
    let mut every = [Detail { of, octet: 0 }; 256];
    let mut rest: &mut [Detail] = &mut every;
    let mut octet = 0_u8;
    while let [detail, after @ ..] = rest {
        detail.octet = octet;
        octet = octet.wrapping_add(1);
        rest = after;
    }
    every
}

/// Status four's.
pub const TX_ERROR: Pair<Detail> = Pair {
    name: "tx-error",
    vendor: "lmacProcessTxError",
    cases: &every(Error::Tx),
    // The queue, the detail, and that it is no Trigger's.
    arguments: |case| vec![(Reg::A0, 0), (Reg::A1, case.octet.into()), (Reg::A2, 0)],
    differences: &[
        "a frame that the stop cut is told as cut, not as a collision",
        "a frame refused before the air is an anomaly, not an ACK timeout",
    ],
    ..BASE
};

/// Status one's.
pub const RTS_ERROR: Pair<Detail> = Pair {
    name: "rts-error",
    vendor: "lmacProcessTxRtsError",
    cases: &every(Error::Rts),
    // The queue, the word's bits 11:8, the detail, and that it is no Trigger's.
    arguments: |case| {
        vec![
            (Reg::A0, 0),
            (Reg::A1, 0),
            (Reg::A2, case.octet.into()),
            (Reg::A3, 0),
        ]
    },
    differences: &[
        "an error without a name ends the chain unsent, where the vendor gives it no end",
    ],
    ..BASE
};

const BASE: Pair<Detail> = Pair {
    name: "",
    vendor: "",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_ieee80211::transmit::read",
    start: Start::MacInstalled,
    first: None,
    arguments: |_| Vec::new(),
    structures: Some(Structures {
        given: |_| {
            let mut segments = operating_system();
            segments.extend([
                structure(FRAME, &[(52, &FLAGS.get().to_le_bytes())]),
                structure(FLAGS, &[]),
            ]);
            segments
        },
        left: |_| Vec::new(),
    }),
    pointers: &OPERATING_SYSTEM,
    // The queue's frame.
    data: &[Datum {
        object: "our_instances",
        offset: Offset::new(0),
        value: FRAME.get(),
    }],
    stack: |_| super::Unwritten::Refused,
    answers: Answers::Compared,
    cases: &[],
    fill: 0,
    models: super::mac_quiet::models,
    run_ours,
    answered: &[
        ("wifi_assert", Answered::Computed(asserted)),
        ("is_off_channel", Answered::By(0)),
        ("lmacProcessCollision", Answered::By(answer::COLLISION)),
        ("lmacProcessAckTimeout", Answered::By(answer::ACK_TIMEOUT)),
        ("lmacProcessCtsTimeout", Answered::By(answer::CTS_TIMEOUT)),
        ("lmacProcessTxseckiderr", Answered::By(answer::KEY)),
        ("lmacEndFrameExchangeSequence", Answered::By(answer::KEY)),
        ("ic_interface_enabled", Answered::By(answer::NONE)),
        ("lmacProcessTxopQComplete", Answered::By(0)),
    ],
    differences: &[],
    expected: super::Expected::Case(expected),
};

/// The system's assertion: it returns where it holds. One that fails stops the run.
fn asserted(registers: &Registers) -> Option<Registers> {
    (registers.get(Reg::A0)? != 0).then_some(*registers)
}

fn run_ours<'c>(
    case: Detail,
    _: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
    _: RadioMemories,
) -> Result<Made, String> {
    let status = match case.of {
        Error::Tx => U32::constant::<4>(),
        Error::Rts => U32::constant::<1>(),
    };
    let detail = U32::new(u32::from(case.octet)).map_err(|_| "an octet")?;
    let end = match read(MacTxCompletionStatus::observed(status, detail)) {
        Read::End(EndIs::NotSent) => answer::COLLISION,
        Read::End(EndIs::AckTimeout) => answer::ACK_TIMEOUT,
        Read::End(EndIs::CtsTimeout) => answer::CTS_TIMEOUT,
        Read::End(EndIs::KeyRefused) => answer::KEY,
        Read::End(EndIs::Aborted) => answer::CUT,
        Read::Anomaly => answer::ANOMALY,
        Read::End(EndIs::Sent) => return Err("an error is no success".to_owned()),
    };
    Ok(Made {
        begins: 0,
        entries: log.entries().len(),
        left: vec![Step::Answer(end)],
    })
}

/// How ours differs, computed from the vendor's answer: the vendor's end, but
///
/// 1. **status four, detail 4 is the frame that the stop cut**, whose fate nobody knows. The vendor
///    ends it as a collision, and so would send it again. SOURCE:
///    `HW_WIFIMAC_STOP_CUTS_TX_20261118`.
/// 2. **status four, details 16 and 24 are a chain that the MAC refused before the air**: what must
///    not be, so an indication. The vendor's branches end them as an ACK timeout, and so would send
///    the same frame again. SOURCE: `HW_WIFIMAC_TX_ENTRY_REQUIRED_20261117`.
/// 3. **an RTS error without a name ends the chain as unsent.** The vendor's handler returns,
///    and the frame waits for an end that the MAC gave already. No run showed one. This item
///    comes from our decision.
fn expected(case: Detail, vendor: &[Step]) -> Vec<Step> {
    vendor
        .iter()
        .map(|step| match (case.of, case.octet, step) {
            (Error::Tx, 4, Step::Answer(answer::COLLISION)) => Step::Answer(answer::CUT),
            (Error::Tx, 16 | 24, Step::Answer(answer::ACK_TIMEOUT)) => {
                Step::Answer(answer::ANOMALY)
            }
            (Error::Rts, _, Step::Answer(answer::NONE)) => Step::Answer(answer::COLLISION),
            _ => *step,
        })
        .collect()
}
