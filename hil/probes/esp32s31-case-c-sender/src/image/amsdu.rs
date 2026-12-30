//! Case C's sender (with the provenance series): from this
//! board to the receiving probe, in rounds, one frame of each of
//! [`case_c`](crate::case_c)'s cases a round, each awaited, in the round's
//! drawn order; counted per case and per the frame before it.
use oer_portable_memory_placement::pinned;

#[cfg(not(feature = "ccmp"))]
use super::service;
use super::transmit::Sender;
use super::{Failure, OpenMac, Timer};
#[cfg(not(feature = "ccmp"))]
use crate::case_c::{CASES, before_index, byte, order};

/// What a round borrows.
pub(super) struct AmsduParts<'a, 'p, 'id> {
    pub(super) sender: &'a mut Sender<'p, 'id>,
    pub(super) station: [u8; 6],
    pub(super) peer: [u8; 6],
    pub(super) rounds: u32,
}

#[cfg(feature = "ccmp")]
pub(super) use super::ccmp::Counted;

/// What the rounds count, and what they came to.
#[cfg(not(feature = "ccmp"))]
pub(super) struct Counted {
    pub(super) cases: heapless::Vec<service::CaseEnds, { service::CASES }>,
    /// Per case, by the frame before it (or none): acknowledged, ACK
    /// timeouts, other ends.
    ends: [[[u32; 3]; CASES.len() + 1]; CASES.len()],
}

#[cfg(not(feature = "ccmp"))]
impl Counted {
    pub(super) const NONE: Self = Self {
        cases: heapless::Vec::new(),
        ends: [[[0; 3]; CASES.len() + 1]; CASES.len()],
    };
}

/// A failed step of the rounds and the frame it was at.
#[derive(Clone, Copy)]
pub(super) struct RoundStop {
    pub(super) failure: Failure,
    /// The round, from zero.
    pub(super) round: u32,
    /// The frame's case.
    pub(super) tag: u32,
}

/// The failure of a step at `round`'s frame of `case`.
pub(super) fn at(round: u32, case: crate::case_c::Case) -> impl Fn(Failure) -> RoundStop {
    move |failure| RoundStop {
        failure,
        round,
        tag: case.tag(),
    }
}

/// The rounds, each frame awaited; per case, by the frame before it:
/// acknowledged, ACK timeouts, other ends.
/// The cases' ends are written into `counted`, the caller's place for them,
/// emptied first.
pub(super) async fn series(
    parts: AmsduParts<'_, '_, '_>,
    access: &mut OpenMac,
    timer: &(impl Timer + oer_portable_time_contracts_settle::SettleCounter),
    counted: &mut Counted,
) -> Result<(), RoundStop> {
    #[cfg(feature = "ccmp")]
    {
        pinned!(series = super::ccmp::series(parts, access, timer, counted));
        series.await
    }
    #[cfg(not(feature = "ccmp"))]
    {
        pinned!(rounds = rounds(parts, access, timer, counted));
        rounds.await
    }
}

/// Case C's rounds.
#[cfg(not(feature = "ccmp"))]
async fn rounds(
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
    let Counted { cases, ends } = counted;
    *ends = Counted::NONE.ends;
    for round in 0..rounds {
        for case in order(round) {
            let counter = case.counter(round);
            let length = case.length();
            let stop = at(round, case);
            let ended = sender
                .frame(access, timer, (length, service::Rate::Ofdm6M), |offset| {
                    byte(case, station, peer, counter, offset)
                })
                .await
                .map_err(&stop)?;
            let at = CASES.iter().position(|each| *each == case);
            if let Some(cell) = at
                .and_then(|at| ends.get_mut(at))
                .and_then(|row| row.get_mut(before_index(round, case)))
                .and_then(|cell| {
                    cell.get_mut(match ended {
                        service::FrameEnd::Acknowledged => 0,
                        service::FrameEnd::AckTimeout => 1,
                        _ => 2,
                    })
                })
            {
                *cell = cell.saturating_add(1);
            }
        }
    }
    cases.clear();
    // At most one end per case: `cases` holds every case, so no push is
    // refused.
    for each in CASES
        .iter()
        .zip(&*ends)
        .map(|(case, row)| service::CaseEnds {
            tag: case.tag(),
            acknowledged: row.map(|ends| ends[0]),
            timeouts: row.map(|ends| ends[1]),
            other: row.iter().map(|ends| ends[2]).fold(0, u32::saturating_add),
        })
    {
        let _full = cases.push(each);
    }
    Ok(())
}
