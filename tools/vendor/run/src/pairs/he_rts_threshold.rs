//! The pair of the vendor's budget of octets by a network's TXOP Duration RTS Threshold: the longest
//! PSDU that goes without an RTS, at each HE rate, against ours
//! (`oer_protocols_ieee80211_core_datapath::cost::longest_below`).
//!
//! The library's `ic_set_he_rts_threshold_bytes_tab` fills a table from the threshold in units of 32 us
//! and the peer's nominal packet padding, and the ROM's `ic_get_he_rts_threshold_bytes` reads it by a
//! guard interval and an MCS. The pair runs the first and then the second. An RTS goes ahead of a longer PSDU.
//!
//! **What he computes**, in single precision and in this order: the threshold less 20 us, less the
//! preamble (`he_preamble_su`: 20, 23.2, 24 and 32 us by the guard interval's code), less 16 us of
//! SIFS with the signal extension, less the padding; less the BlockAck (`get_estimated_batime`: 68 us at
//! MCS 0, 44 at 1 and 2, 32 above); over the symbol (`he_time_per_sym`: 13.6, 14.4, 16 us), rounded
//! down; by the bits of a symbol (`he_data_bits_per_sym`), less 22, over eight. A budget no longer than
//! the BlockAck gives zero.
//! - One row stands for both HE-LTFs of 0.8 us of guard.
//! - A half-word keeps the result: one past 65 535 loses its high bits, and a budget of less than one
//!   symbol, whose result is below zero, gives 65 533. So he protects nothing there.
//!
//! **What the same function fills and no case reads**, since no link of ours sends such a PPDU: two
//! more kinds of table, by the same steps.
//! - **DCM**: MCS 0, 1, 3 and 4 with half the bits of a symbol, the half dropped where they are odd (58,
//!   117, 234 and 351 for 117, 234, 468 and 702). Five places a guard interval, the third unused; the
//!   reader's `a3` chooses it.
//! - **An extended-range PPDU** (HE ER SU, `a0` zero): MCS 0 to 2 at the same bits, and MCS 0 and 1 with
//!   DCM, with a preamble of its own, `he_preamble_ersu`: 28, 31.2, 32 and 40 us by the guard interval's
//!   code, 8 us longer than an SU PPDU's.
//!
//! His division is widened, rounded down and narrowed by three functions of the compiler's and the C
//! library's. Each is exact, so the run computes them itself.
//!
//! SOURCE(esp32s31): complete `libpp[if_hwctrl.o]::ic_set_he_rts_threshold_bytes_tab` and
//! `libpp[pp_he.o]::get_estimated_batime`, with the tables `libpp[hal_mac_ctl.o]::he_preamble_su`,
//! `libpp[hal_mac_ctl.o]::he_preamble_ersu`,
//! `libpp[hal_mac_ctl.o]::he_time_per_sym` and `libpp[hal_mac_ctl.o]::he_data_bits_per_sym`; and the
//! ROM's `ic_get_he_rts_threshold_bytes`.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_journal_run::run::Answered;
use oer_analysis_riscv_execute::{FReg, Reg, Registers};
use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_portable_machine_model::JournalLog;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_time_values::Duration;
use oer_protocols_ieee80211_contracts_lower_mac::TxResponse;
use oer_protocols_ieee80211_core_datapath::cost::longest_below;
use oer_protocols_ieee80211_wire::phy::{
    Dcm, FecCoding, HeGiLtf, HeMcs, HeRate, LegacyRate, Nanoseconds, PhyRate, PpduBandwidth,
    SpatialStreams,
};
use oer_soc_espressif_esp32s31_ip_modem_syscon_model::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;

use super::{Answers, Devices, First, Made, Pair, Start, Step};

/// What fills the table.
pub const FILLS: &str = "ic_set_he_rts_threshold_bytes_tab";

/// One entry of the table under one threshold.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Case {
    /// The threshold in units of 32 us.
    pub units: u16,
    pub mcs: HeMcs,
    pub guard: Guard,
    pub padding: Padding,
}

/// A guard interval, with the HE-LTF ours sends it with.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Guard {
    Ns800,
    Ns1600,
    Ns3200,
}

impl Guard {
    /// The vendor's code of it, with a 2x HE-LTF at 0.8 us.
    const fn code(self) -> u32 {
        match self {
            Self::Ns800 => 1,
            Self::Ns1600 => 2,
            Self::Ns3200 => 3,
        }
    }

    const fn wire(self) -> HeGiLtf {
        match self {
            Self::Ns800 => HeGiLtf::Ltf2xGi800Ns,
            Self::Ns1600 => HeGiLtf::Ltf2xGi1600Ns,
            Self::Ns3200 => HeGiLtf::Ltf4xGi3200Ns,
        }
    }

    /// The preamble past its first 20 us, and a symbol.
    const fn times(self) -> (Nanoseconds, Nanoseconds) {
        let (preamble, symbol) = match self {
            Self::Ns800 => (23_200, 13_600),
            Self::Ns1600 => (24_000, 14_400),
            Self::Ns3200 => (32_000, 16_000),
        };
        (
            Nanoseconds::from_nanos(preamble),
            Nanoseconds::from_nanos(symbol),
        )
    }
}

/// The peer's nominal packet padding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Padding {
    None,
    Us8,
    Us16,
}

impl Padding {
    const fn code(self) -> u32 {
        match self {
            Self::None => 0,
            Self::Us8 => 1,
            Self::Us16 => 2,
        }
    }

    const fn time(self) -> Nanoseconds {
        Nanoseconds::from_nanos(match self {
            Self::None => 0,
            Self::Us8 => 8_000,
            Self::Us16 => 16_000,
        })
    }
}

/// Nine thresholds with each MCS, the guard interval and the padding taken in turn, so that each
/// MCS meets each of them. The thresholds: about one BlockAck, about one symbol, those of the
/// lengths of a frame and of an aggregate, and the longest, where the half-word no longer holds
/// the result.
const CASES: [Case; 90] = {
    const LOWEST: HeMcs = match HeMcs::new(0) {
        Some(mcs) => mcs,
        None => panic!("an HE-MCS"),
    };
    let mut cases = [case(0, LOWEST); 90];
    let mut at = 0_u8;
    let mut rest: &mut [Case] = &mut cases;
    while let Some((next, left)) = rest.split_first_mut() {
        *next = case(
            at,
            match HeMcs::new(at % 10) {
                Some(mcs) => mcs,
                None => panic!("ten of the twelve"),
            },
        );
        at = at.saturating_add(1);
        rest = left;
    }
    cases
};

const fn case(at: u8, mcs: HeMcs) -> Case {
    let threshold = at / 10;
    Case {
        units: match threshold {
            0 => 1,
            1 => 3,
            2 => 4,
            3 => 5,
            4 => 16,
            5 => 32,
            6 => 64,
            7 => 128,
            _ => 1022,
        },
        mcs,
        guard: match threshold % 3 {
            0 => Guard::Ns800,
            1 => Guard::Ns1600,
            _ => Guard::Ns3200,
        },
        padding: match at.saturating_add(at / 30) % 3 {
            0 => Padding::None,
            1 => Padding::Us8,
            _ => Padding::Us16,
        },
    }
}

/// The pair.
pub const PAIR: Pair<Case> = Pair {
    name: "he-rts-threshold",
    vendor: "ic_get_he_rts_threshold_bytes",
    ours: "oer_protocols_ieee80211_core_datapath::cost::longest_below",
    start: Start::Mac,
    first: Some(First {
        vendor: FILLS,
        steps: super::FirstSteps::LeftOut,
        arguments: |case| {
            vec![
                (Reg::A0, u32::from(case.units)),
                (Reg::A1, case.padding.code()),
            ]
        },
    }),
    // A PPDU of the full width, its guard interval, its MCS, without DCM.
    arguments: |case| {
        vec![
            (Reg::A0, 1),
            (Reg::A1, case.guard.code()),
            (Reg::A2, u32::from(case.mcs.index())),
            (Reg::A3, 0),
        ]
    },
    structures: None,
    // The library's start points the ROM's reader at the library's table.
    pointers: &[(
        "g_rts_threshold_bytes_ptr",
        super::Pointee::Object("g_rts_threshold_bytes"),
    )],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: Answers::Compared,
    cases: &CASES,
    starts: super::Starts::ZerosAndOnes,
    models,
    run_ours,
    answered: &[
        ("__extendsfdf2", Answered::Computed(widened)),
        ("floor", Answered::Computed(rounded_down)),
        ("__fixdfsi", Answered::Computed(narrowed)),
    ],
    differences: &[
        "the answer has its signal extension, 6 us",
        "an exchange exactly as long as the threshold is protected",
        "the packet extension is the longest, 16 us, whatever the peer asks",
        "a budget below one symbol protects every PSDU, and a long one keeps its high bits",
    ],
    expected: super::Expected::Case(expected),
};

/// The models: neither side asks a device anything.
fn models(_case: Case) -> Devices {
    PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        super::written(),
    )
}

/// The double in `a0` and `a1`, where the ABI of a hart without doubles has it.
fn double(registers: &Registers) -> Option<f64> {
    let (low, high) = (registers.get(Reg::A0)?, registers.get(Reg::A1)?);
    Some(f64::from_bits(u64::from(high) << 32 | u64::from(low)))
}

fn with_double(registers: &Registers, value: f64) -> Registers {
    let [a, b, c, d, e, f, g, h] = value.to_bits().to_le_bytes();
    let mut registers = *registers;
    registers.set(Reg::A0, u32::from_le_bytes([a, b, c, d]));
    registers.set(Reg::A1, u32::from_le_bytes([e, f, g, h]));
    registers
}

/// `__extendsfdf2`: the single in `fa0` as a double, which holds every single.
fn widened(registers: &Registers) -> Option<Registers> {
    let single = registers.get_float(FReg::constant::<10>())?;
    Some(with_double(registers, f64::from(f32::from_bits(single))))
}

/// `floor` of a double, which is one.
fn rounded_down(registers: &Registers) -> Option<Registers> {
    Some(with_double(registers, double(registers)?.floor()))
}

/// `__fixdfsi`: a double as a signed word, its fraction dropped; none past the word's range, which
/// no budget reaches.
fn narrowed(registers: &Registers) -> Option<Registers> {
    let value = double(registers)?;
    if !(f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&value) {
        return None;
    }
    let mut registers = *registers;
    #[expect(clippy::cast_possible_truncation, reason = "within the word's range")]
    registers.set(Reg::A0, (value as i32).cast_unsigned());
    Some(registers)
}

/// The answer's rate in a network whose basic rates are 6, 12 and 24 Mb/s, as the engine has it by
/// `ProtectionPolicy::select`; the vendor's times of the BlockAck are of the same rates.
const fn answered(mcs: HeMcs) -> (LegacyRate, Nanoseconds) {
    match mcs.index() {
        0 => (LegacyRate::Ofdm6M, Nanoseconds::from_nanos(68_000)),
        1 | 2 => (LegacyRate::Ofdm12M, Nanoseconds::from_nanos(44_000)),
        _ => (LegacyRate::Ofdm24M, Nanoseconds::from_nanos(32_000)),
    }
}

/// Ours: the longest PSDU whose exchange ends before the threshold; zero where every one is
/// protected.
fn run_ours<'c>(
    case: Case,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    let rate = HeRate::new(
        case.mcs,
        SpatialStreams::ONE,
        PpduBandwidth::Mhz20,
        case.guard.wire(),
        FecCoding::Bcc,
        Dcm::NotUsed,
    )
    .map(PhyRate::He)
    .ok_or("no such rate")?;
    let answer = (TxResponse::BlockAck, answered(case.mcs).0);
    let threshold = Duration::from_micros(u64::from(case.units).saturating_mul(32));
    let longest = longest_below(rate, answer, threshold);
    Ok(Made {
        begins: 0,
        entries: log.entries().len(),
        left: vec![Step::Answer(longest.map_or(0, |psdu| psdu.get()))],
    })
}

/// The data bits of a symbol of the 242-tone RU at each MCS.
///
/// SOURCE(esp32s31): `libpp[hal_mac_ctl.o]::he_data_bits_per_sym`.
const DATA_BITS: [u32; 10] = [117, 234, 351, 468, 702, 936, 1_053, 1_170, 1_404, 1_560];

/// What `symbols` carry, less SERVICE's 16 bits and the tail's 6, in octets.
fn octets(bits: u32, symbols: u32) -> Option<u32> {
    Some(bits.checked_mul(symbols)?.checked_sub(22)? / 8)
}

/// How ours differs from the vendor's entry, computed from it. His symbols are found again from his
/// octets, and ours are fewer by what fits no more once this is taken from the same time:
/// - **the answer's signal extension**, 6 us, which every OFDM PPDU of 2.4 GHz has (IEEE Std 802.11-2024,
///   18.3.2.4) and his times of the BlockAck lack;
/// - **1 us**, so that an exchange as long as the threshold does not fit: the clause protects one
///   "greater than or equal" (26.2.1), and his rounding down lets it go;
/// - **the packet extension** up to 16 us: ours is the bound of any peer's (802.11-2024, 27.3.13).
///
/// And ours keeps no result in a half-word. The owner's word for the rule by time, 2026-12-26.
///
/// An entry that his own arithmetic does not give is expected as it is, and the pair parts on it.
fn expected(case: Case, vendor: &[Step]) -> Vec<Step> {
    let ours = |entry: u32| -> Option<u32> {
        let bits = *DATA_BITS.get(usize::from(case.mcs.index()))?;
        let (preamble, symbol) = case.guard.times();
        let (_, answer) = answered(case.mcs);
        let threshold = u64::from(case.units).checked_mul(32_000)?;
        let around = [
            20_000,
            preamble.get(),
            16_000,
            case.padding.time().get(),
            answer.get(),
        ];
        let left = around
            .iter()
            .try_fold(threshold, |left, part| left.checked_sub(*part));
        // As the half-word has it: no octets for a budget that the BlockAck fills.
        let kept = match left {
            None => 0,
            Some(left) => {
                let symbols = u32::try_from(left.checked_div(symbol.get())?).ok()?;
                let carried = bits.checked_mul(symbols)?;
                let result = carried.cast_signed().checked_sub(22)?;
                (result >> 3).cast_unsigned() & 0xffff
            }
        };
        if kept != entry {
            return None;
        }
        let more = 16_000_u64
            .checked_sub(case.padding.time().get())?
            .checked_add(6_000 + 1_000)?;
        let symbols = left
            .and_then(|left| left.checked_sub(more)?.checked_div(symbol.get()))
            .and_then(|symbols| u32::try_from(symbols).ok())
            .unwrap_or(0);
        Some(octets(bits, symbols).unwrap_or(0))
    };
    vendor
        .iter()
        .map(|step| match *step {
            Step::Answer(entry) => Step::Answer(ours(entry).unwrap_or(entry)),
            step => step,
        })
        .collect()
}

#[cfg(test)]
mod tests;
