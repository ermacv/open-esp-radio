//! The pair of `rx11AXRate2AMPDULimit`: the longest A-MPDU the vendor sends
//! in an HE SU PPDU at each rate and guard interval, in a TXOP of no limit,
//! against the longest ours makes.
//!
//! The vendor's function reads a table by an access category, a guard
//! interval and a rate, through `g_he_max_apep_length_tab_ptr`. The library's
//! `rx11AXRate2AMPDULimit_update` fills a category's thirty entries, for a
//! TXOP of zero with the ROM's `he_max_apep_length` as it stands: the pair
//! points the function there and asks for the first category. SOURCE:
//! `BLOB_LIBPP_HE_AMPDU_LIMIT`, `ROM_REV0_HE_MAX_APEP`; Blobray
//! `function-records` of both on `pin:esp32s31/rom` and
//! `pin:esp32s31/libpp`.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_ip_espressif_wifi_mac_block::MacHeApepLength;
use oer_portable_machine_model::JournalLog;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_protocols_ieee80211_wire::ampdu::PsduOctets;
use oer_protocols_ieee80211_wire::phy::{
    Dcm, FecCoding, HeGiLtf, HeMcs, HeRate, Nanoseconds, PhyRate, PpduBandwidth, SpatialStreams,
};
use oer_soc_espressif_esp32s31_ip_modem_syscon_model::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;

use super::{Answers, Devices, Made, Pair, Start, Step};

/// One case: an MCS and a guard interval with its HE-LTF.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Case {
    pub mcs: HeMcs,
    pub guard: Guard,
}

/// A guard interval, with the HE-LTF ours sends it with.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Guard {
    /// 0.8 us, a 2x HE-LTF.
    Ns800,
    /// 1.6 us, a 2x HE-LTF.
    Ns1600,
    /// 3.2 us, a 4x HE-LTF.
    Ns3200,
}

impl Guard {
    /// The table's row.
    const fn row(self) -> u32 {
        match self {
            Self::Ns800 => 0,
            Self::Ns1600 => 1,
            Self::Ns3200 => 2,
        }
    }

    const fn time(self) -> Nanoseconds {
        Nanoseconds::from_nanos(match self {
            Self::Ns800 => 800,
            Self::Ns1600 => 1_600,
            Self::Ns3200 => 3_200,
        })
    }

    /// The HE-LTF's symbol without its guard interval.
    const fn ltf(self) -> Nanoseconds {
        Nanoseconds::from_nanos(match self {
            Self::Ns800 | Self::Ns1600 => 6_400,
            Self::Ns3200 => 12_800,
        })
    }

    const fn wire(self) -> HeGiLtf {
        match self {
            Self::Ns800 => HeGiLtf::Ltf2xGi800Ns,
            Self::Ns1600 => HeGiLtf::Ltf2xGi1600Ns,
            Self::Ns3200 => HeGiLtf::Ltf4xGi3200Ns,
        }
    }
}

/// Every entry of the vendor's table.
const CASES: [Case; 30] = {
    const LOWEST: HeMcs = match HeMcs::new(0) {
        Some(mcs) => mcs,
        None => panic!("a rate begins at MCS 0"),
    };
    let mut cases = [Case {
        mcs: LOWEST,
        guard: Guard::Ns800,
    }; 30];
    let mut at = 0_u8;
    let mut rest: &mut [Case] = &mut cases;
    while let Some((next, left)) = rest.split_first_mut() {
        *next = Case {
            mcs: match HeMcs::new(at % 10) {
                Some(mcs) => mcs,
                None => panic!("ten of the twelve"),
            },
            guard: match at / 10 {
                0 => Guard::Ns800,
                1 => Guard::Ns1600,
                _ => Guard::Ns3200,
            },
        };
        at = at.saturating_add(1);
        rest = left;
    }
    cases
};

/// The pair.
pub const PAIR: Pair<Case> = Pair {
    name: "he-ampdu-length",
    vendor: "rx11AXRate2AMPDULimit",
    ours: "oer_protocols_ieee80211_wire::phy::PhyRate::max_psdu_within of max_txtime",
    start: Start::RomInLibrary,
    first: None,
    // The rate by the vendor's code, 26 and the MCS; the guard interval's
    // row; the access category.
    arguments: |case| {
        vec![
            (Reg::A1, u32::from(case.mcs.index()).saturating_add(26)),
            (Reg::A2, case.guard.row()),
            (Reg::A3, 0),
        ]
    },
    structures: None,
    pointers: &[(
        "g_he_max_apep_length_tab_ptr",
        super::Pointee::Object("he_max_apep_length"),
    )],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: Answers::Compared,
    cases: &CASES,
    starts: super::Starts::ZerosAndOnes,
    models,
    run_ours,
    answered: &[],
    differences: &["the PPDU lasts up to the PHY's 5.484 ms, not 3.5 ms"],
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

/// Ours: the longest PSDU whose PPDU ends in the longest time of its rate,
/// as the queue's program holds it. The data plane counts an aggregate's
/// frames against the same two values where the port's length table and the
/// recipient ask for no less.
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
    let octets = rate
        .max_txtime()
        .and_then(|longest| rate.max_psdu_within(longest))
        .ok_or("the rate has no longest PPDU")?;
    Ok(Made {
        begins: 0,
        entries: log.entries().len(),
        left: vec![Step::Answer(u32::from(
            MacHeApepLength::of_ampdu(octets.get()).get(),
        ))],
    })
}

/// The data bits of a symbol of the 242-tone RU at each MCS.
///
/// SOURCE: `BLOB_LIBPP_HE_AMPDU_LIMIT`, `he_data_bits_per_sym`.
const DATA_BITS: [u32; 10] = [117, 234, 351, 468, 702, 936, 1_053, 1_170, 1_404, 1_560];

/// A data symbol of `case`, its guard interval with it.
const fn symbol(case: Case) -> Nanoseconds {
    Nanoseconds::from_nanos(case.guard.time().get().saturating_add(12_800))
}

/// The time of `symbols` data symbols with everything around them,
/// by the bound ours counts with: 36 us and one HE-LTF ahead
/// of them, the longest packet extension, 16 us, and the signal extension,
/// 6 us, after.
fn lasts(case: Case, symbols: u32) -> Nanoseconds {
    Nanoseconds::from_nanos(
        u64::from(symbols)
            .saturating_mul(symbol(case).get())
            .saturating_add(case.guard.time().get())
            .saturating_add(case.guard.ltf().get())
            .saturating_add(58_000),
    )
}

/// The symbols that carry `octets` with SERVICE's 16 bits and the tail's 6.
fn symbols(case: Case, octets: PsduOctets) -> Option<u32> {
    let bits = DATA_BITS.get(usize::from(case.mcs.index()))?;
    let carried = octets.get().saturating_mul(8).saturating_add(22);
    Some(carried.div_ceil(*bits))
}

/// How ours differs from the vendor's table, computed from the vendor's
/// answer: **the PPDU lasts up to the PHY's limit**, 5.484 ms, where each of
/// the vendor's thirty lasts 3.4 to 3.6 ms. The time left after the vendor's
/// last symbol is filled with whole symbols, and they and what the vendor's
/// last symbol had free with octets, up to the 65 535 the queue's length
/// holds. Why the vendor stops there is not known: a choice of its own, or a
/// limit of the MAC. SOURCE: aPPDUMaxTime of IEEE Std 802.11-2024, Table
/// 27-61; the owner's word, 2026-12-22.
///
/// An answer whose PPDU does not last that long is not the table read as
/// this pair reads it: ours is expected to be the vendor's and the pair
/// parts on it.
fn expected(case: Case, vendor: &[Step]) -> Vec<Step> {
    let ours = |octets: PsduOctets| {
        let vendor = symbols(case, octets)?;
        let lasts = lasts(case, vendor).get();
        if !(3_400_000..=3_600_000).contains(&lasts) {
            return None;
        }
        let more = 5_484_000_u64.checked_sub(lasts)?;
        let more = u32::try_from(more.checked_div(symbol(case).get())?).ok()?;
        let bits = DATA_BITS.get(usize::from(case.mcs.index()))?;
        let free = vendor
            .checked_mul(*bits)?
            .checked_sub(octets.get().checked_mul(8)?.checked_add(22)?)?;
        let fits = more.checked_mul(*bits)?.checked_add(free)? / 8;
        Some(octets.get().checked_add(fits)?.min(65_535))
    };
    vendor
        .iter()
        .map(|step| match *step {
            Step::Answer(octets) => Step::Answer(ours(PsduOctets::new(octets)).unwrap_or(octets)),
            step => step,
        })
        .collect()
}

#[cfg(test)]
mod tests;
