//! Cell E: case C's QoS cases (the control first in kind,
//! then A-MSDU of one, two short and two long subframes) protected under
//! CCMP, to the receiving rx-chain probe, which installs the same pairwise
//! key through the HAL and lets its MAC decrypt.
//!
//! Each frame is sealed here in software by the protocol layer's own CCMP
//! (`CcmpAssociation`, SPP not negotiated: the A-MSDU Present bit masked
//! out of the AAD, IEEE 802.11-2024 12.5.2.3.3), as an access point that
//! follows the standard does; the MAC sends it as it is, no hardware key
//! selected. First [`HELLO`] unprotected frames give the receiver this
//! board's address for its key. The rounds draw their order as case C's do;
//! the probe draws no backoff.
use super::amsdu::AmsduParts;
use super::amsdu::{RoundStop, at};
use super::transmit::tx_phase;
use super::{OpenMac, Timer, service};
use crate::case_c::{CASES, Case, TEMPORAL_KEY, byte, order, protected_byte};
use oer_portable_crypto_software_aes::SoftwareAes128;
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_security_cipher::ccmp_mpdu::CcmpAssociation;
use oer_protocols_ieee80211_wire::security::Spp;

/// Unprotected frames before the cell, each its own round of one frame: a
/// failure's round counts them first, the cell's rounds after them.
const HELLO: u32 = 40;
/// The longest protected MPDU: case 4's.
const LONGEST: usize = Case::AmsduLong.protected_length();

/// One case's ends: acknowledged, ACK timeouts, other, seal refusals.
type Ends = [u32; 4];

/// What the cell counts, what it came to, and its frame in work.
pub(super) struct Counted {
    pub(super) cases: heapless::Vec<service::CaseEnds, { service::CASES }>,
    ends: [Ends; CASES.len()],
    /// The sealed frame, kept for its one publication (a payload the book's
    /// lay copies into its buffer).
    sealed: [u8; LONGEST],
}

impl Counted {
    pub(super) const NONE: Self = Self {
        cases: heapless::Vec::new(),
        ends: [[0; 4]; CASES.len()],
        sealed: [0; LONGEST],
    };
}

pub(super) async fn series(
    parts: AmsduParts<'_, '_, '_>,
    access: &mut OpenMac,
    timer: &(impl Timer + oer_portable_time_contracts_settle::SettleCounter),
    counted: &mut Counted,
) -> Result<(), RoundStop> {
    let AmsduParts {
        sender,
        station,
        peer,
        rounds,
    } = parts;
    for hello in 0..HELLO {
        let case = Case::Provenance700;
        let counter = case.counter(hello);
        let stop = at(hello, case);
        sender
            .frame(
                access,
                timer,
                (case.length(), service::Rate::Ofdm6M),
                |offset| byte(case, station, peer, counter, offset),
            )
            .await
            .map_err(&stop)?;
    }
    let association = CcmpAssociation::new(Spp::NotNegotiated);
    let key = Ccmp128Key::new(&TEMPORAL_KEY);
    let mut engine = SoftwareAes128;
    let Counted {
        cases,
        ends,
        sealed,
    } = counted;
    *ends = [[0; 4]; CASES.len()];
    let mut pn = 0_u64;
    for round in 0..rounds {
        for case in order(round).into_iter().filter(|case| case.qos()) {
            pn = pn.saturating_add(1);
            let counter = case.counter(round);
            let length = case.protected_length();
            let stop = at(HELLO.saturating_add(round), case);
            let at = CASES.iter().position(|each| *each == case).unwrap_or(0);
            let Some(frame) = sealed.get_mut(..length) else {
                return Err(stop((tx_phase::FRAME, 0x10)));
            };
            for (offset, cell) in frame.iter_mut().enumerate() {
                *cell = protected_byte(case, station, peer, counter, pn, offset);
            }
            if association.seal(&mut engine, &key, frame).is_err() {
                if let Some(row) = ends.get_mut(at) {
                    row[3] = row[3].saturating_add(1);
                }
                continue;
            }
            let frame: &[u8] = frame;
            let ended = sender
                .frame(access, timer, (length, service::Rate::Ofdm6M), |offset| {
                    frame.get(offset).copied().unwrap_or(0)
                })
                .await
                .map_err(&stop)?;
            if let Some(cell) = ends.get_mut(at).and_then(|row| {
                row.get_mut(match ended {
                    service::FrameEnd::Acknowledged => 0,
                    service::FrameEnd::AckTimeout => 1,
                    _ => 2,
                })
            }) {
                *cell = cell.saturating_add(1);
            }
        }
    }
    // A seal the protocol layer refused is a failure of this probe, not
    // an end of the air's.
    if ends.iter().any(|row| row[3] != 0) {
        return Err(RoundStop {
            failure: (tx_phase::FRAME, 0x11),
            round: HELLO.saturating_add(rounds),
            tag: 0,
        });
    }
    let mut first = [0_u32; service::BEFORE];
    cases.clear();
    // At most one end per case: `cases` holds every case, so no push is
    // refused.
    for each in CASES
        .iter()
        .zip(&*ends)
        .filter(|(case, _)| case.qos())
        .map(|(case, row)| service::CaseEnds {
            tag: case.tag(),
            acknowledged: {
                first[0] = row[0];
                first
            },
            timeouts: {
                let mut timeouts = [0_u32; service::BEFORE];
                timeouts[0] = row[1];
                timeouts
            },
            other: row[2],
        })
    {
        let _full = cases.push(each);
    }
    Ok(())
}
