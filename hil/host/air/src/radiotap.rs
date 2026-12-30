//! What the radiotap header of a received frame says of its PPDU.
//!
//! SOURCE: radiotap.org, "Radiotap" (the header, the present words and the alignment of a field
//! by its own size) and the page of each field named here.

use oer_portable_values_power::Dbm;
use std::time::Duration;

use oer_portable_values_wire::Reader;
use oer_protocols_ieee80211_wire::phy::{
    Dcm, DsssPreamble, FecCoding, HeGiLtf, HeMcs, HeRate, HtGuardInterval, HtMcs, HtRate, PhyRate,
    PpduBandwidth, SpatialStreams,
};
use oer_protocols_ieee80211_wire::rates::SupportedRate;

oer_portable_values_wire::bitfield! {
    /// SOURCE: radiotap.org, "Flags".
    struct Flags[1] (little) {
        short_preamble, with_short_preamble: bool = 1..2;
        fcs, with_fcs: bool = 4..5;
        bad_fcs, with_bad_fcs: bool = 6..7;
    }
}

oer_portable_values_wire::bitfield! {
    /// Known, flags and index.
    /// SOURCE: radiotap.org, "MCS".
    struct Mcs[3] (little) {
        bandwidth_known, with_bandwidth_known: bool = 0..1;
        index_known, with_index_known: bool = 1..2;
        guard_known, with_guard_known: bool = 2..3;
        bandwidth, with_bandwidth: u8 = 8..10;
        short_guard, with_short_guard: bool = 10..11;
        index, with_index: u8 = 16..24;
    }
}

oer_portable_values_wire::bitfield! {
    /// The six words, data1 first.
    /// SOURCE: radiotap.org, "HE".
    struct He[12] (little) {
        format, with_format: u8 = 0..2;
        color_known, with_color_known: bool = 2..3;
        mcs_known, with_mcs_known: bool = 5..6;
        bandwidth_known, with_bandwidth_known: bool = 14..15;
        guard_known, with_guard_known: bool = 17..18;
        color, with_color: u8 = 32..38;
        mcs, with_mcs: u8 = 40..44;
        dcm, with_dcm: bool = 44..45;
        ldpc, with_ldpc: bool = 45..46;
        bandwidth, with_bandwidth: u8 = 64..68;
        guard, with_guard: u8 = 68..70;
        ltf, with_ltf: u8 = 70..72;
        streams, with_streams: u8 = 80..84;
    }
}

/// What is told of a received frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Received<'a> {
    /// Its rate; none where the header says none that the wire crate has a type for.
    pub rate: Option<PhyRate>,
    /// How an HE PPDU was made; none where it is of another format.
    pub he: Option<HePpdu>,
    /// The BSS color that an HE PPDU carries, where the header tells it.
    pub color: Option<u8>,
    /// Its level at the listener.
    pub signal: Option<Dbm>,
    /// When it came by the radio's own clock.
    pub at: Option<Duration>,
    /// The number of the A-MPDU it came in. Two that share it came in one; two that do not may
    /// have as well: the stand's router gives a new one wherever the radio's clock moved on.
    pub aggregate: Option<u32>,
    /// Whether it came with the FCS at its end.
    pub fcs: Fcs,
    /// The octets kept of the frame behind the header.
    pub frame: &'a [u8],
    /// The octets of the header.
    pub header: u16,
}

/// The four formats of an HE PPDU (IEEE Std 802.11-2024, 27.3.4).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HePpdu {
    /// HE SU.
    Su,
    /// HE ER SU.
    ErSu,
    /// HE MU: to one user or several.
    Mu,
    /// HE TB, which a Trigger asked for.
    Tb,
}

/// The FCS of a received frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fcs {
    /// Not in the capture.
    Absent,
    /// The frame's last four octets.
    Present,
    /// It did not match: the octets are not the frame's.
    Failed,
}

/// The fields up to the last one read here, by their number: the alignment and the size of
/// each.
const FIELDS: [(usize, usize); 24] = [
    (8, 8),  // TSFT
    (1, 1),  // Flags
    (1, 1),  // Rate
    (2, 4),  // Channel
    (2, 2),  // FHSS
    (1, 1),  // Antenna signal
    (1, 1),  // Antenna noise
    (2, 2),  // Lock quality
    (2, 2),  // TX attenuation
    (2, 2),  // dB TX attenuation
    (1, 1),  // dBm TX power
    (1, 1),  // Antenna
    (1, 1),  // dB antenna signal
    (1, 1),  // dB antenna noise
    (2, 2),  // RX flags
    (2, 2),  // TX flags
    (1, 1),  // RTS retries
    (1, 1),  // Data retries
    (4, 8),  // Extended channel
    (1, 3),  // MCS
    (4, 8),  // A-MPDU status
    (2, 12), // VHT
    (8, 12), // Timestamp
    (2, 12), // HE
];

/// Read a frame with its radiotap header; none where the header is cut or of another version.
pub fn read(octets: &[u8]) -> Option<Received<'_>> {
    let mut reader = Reader::new(octets);
    let [version, _pad] = reader.read().ok()?;
    let header = reader.u16_le().ok()?;
    if version != 0 {
        return None;
    }
    let (fields, frame) = octets.split_at_checked(header.into())?;
    let present = u32::from_le_bytes(reader.read().ok()?);
    // Each word whose highest bit is set has another behind it; those after the first are of
    // the antennas, whose fields come after the first word's.
    let mut word = present;
    let mut at = 8_usize;
    while word >> 31 == 1 {
        word = u32::from_le_bytes(reader.read().ok()?);
        at = at.checked_add(4)?;
    }
    let mut flags = Flags::from_bytes([0]);
    let (mut clock, mut legacy, mut mcs, mut he, mut aggregate) = (None, None, None, None, None);
    let mut signal = None;
    for (number, (alignment, size)) in FIELDS.into_iter().enumerate() {
        if present >> number & 1 == 0 {
            continue;
        }
        let start = at.checked_next_multiple_of(alignment)?;
        at = start.checked_add(size)?;
        let field = fields.get(start..at)?;
        match number {
            0 => clock = Some(u64::from_le_bytes(*field.first_chunk()?)),
            1 => flags = Flags::from_bytes(*field.first_chunk()?),
            2 => legacy = Some(*field.first()?),
            5 => signal = Some(Dbm::new(i8::from_le_bytes(*field.first_chunk()?))),
            19 => mcs = Some(Mcs::from_bytes(*field.first_chunk()?)),
            20 => aggregate = Some(u32::from_le_bytes(*field.first_chunk()?)),
            23 => he = Some(He::from_bytes(*field.first_chunk()?)),
            _ => {}
        }
    }
    let rate = if let Some(he) = he {
        he_rate(he).map(PhyRate::He)
    } else if let Some(mcs) = mcs {
        ht_rate(mcs).map(PhyRate::Ht)
    } else {
        let preamble = if flags.short_preamble() {
            DsssPreamble::Short
        } else {
            DsssPreamble::Long
        };
        legacy
            .and_then(SupportedRate::of_units)
            .map(|rate| PhyRate::Legacy(rate.with_preamble(preamble)))
    };
    Some(Received {
        rate,
        color: he.filter(|he| he.color_known()).map(|he| he.color()),
        he: he.map(|he| match he.format() {
            0 => HePpdu::Su,
            1 => HePpdu::ErSu,
            2 => HePpdu::Mu,
            _ => HePpdu::Tb,
        }),
        signal,
        at: clock.map(Duration::from_micros),
        aggregate,
        fcs: match (flags.fcs(), flags.bad_fcs()) {
            (_, true) => Fcs::Failed,
            (true, false) => Fcs::Present,
            (false, false) => Fcs::Absent,
        },
        frame,
        header,
    })
}

fn ht_rate(mcs: Mcs) -> Option<HtRate> {
    if !(mcs.bandwidth_known() && mcs.index_known() && mcs.guard_known()) {
        return None;
    }
    HtRate::new(
        HtMcs::new(mcs.index())?,
        // 2 and 3 are a PPDU of 20 MHz in the lower and the upper half of a wider channel.
        match mcs.bandwidth() {
            1 => PpduBandwidth::Mhz40,
            _ => PpduBandwidth::Mhz20,
        },
        if mcs.short_guard() {
            HtGuardInterval::Short
        } else {
            HtGuardInterval::Normal
        },
    )
}

fn he_rate(he: He) -> Option<HeRate> {
    if !(he.mcs_known() && he.bandwidth_known() && he.guard_known()) {
        return None;
    }
    HeRate::new(
        HeMcs::new(he.mcs())?,
        SpatialStreams::new(he.streams())?,
        match he.bandwidth() {
            0 => PpduBandwidth::Mhz20,
            1 => PpduBandwidth::Mhz40,
            2 => PpduBandwidth::Mhz80,
            3 => PpduBandwidth::Mhz160,
            // A resource unit of a PPDU of several users.
            _ => return None,
        },
        match (he.ltf(), he.guard()) {
            (1, 0) => HeGiLtf::Ltf1xGi800Ns,
            (2, 0) => HeGiLtf::Ltf2xGi800Ns,
            (2, 1) => HeGiLtf::Ltf2xGi1600Ns,
            (3, 2) => HeGiLtf::Ltf4xGi3200Ns,
            _ => return None,
        },
        if he.ldpc() {
            FecCoding::Ldpc
        } else {
            FecCoding::Bcc
        },
        if he.dcm() { Dcm::Used } else { Dcm::NotUsed },
    )
}
