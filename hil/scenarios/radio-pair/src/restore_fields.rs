//! `restore-fields`, on the receiver built with `restore-fields`: the
//! fields the PHY's calibrations change and write back (the RX DCO control, TX-DC PWDET's two fields and
//! the first tone path's control) as the receiver read them at each point
//! of a boot. In this boot and in the next after a harness reset: two
//! starts, each a bring-up (its points before the registration, after it,
//! after the channel and after a tracking pass at threshold zero) and a
//! take-down from RF open (its point after); then the boot's table, kept
//! with the boot's reset cause. The values are a record; the verdict is
//! that every point was read.

use oer_hil_host_harness::{Cx, Failure, check};
use oer_hil_services_radio_pair::{
    self as service, BringUp, BroughtUp, FieldsRead, RESTORE_POINTS, RestoreAt, RestoreFields,
    RestoreTable, TakeDown, TakeDownKind, TakenDown,
};

use crate::{BRING_UP, RECEIVER, STEP, Snapshot, keep, snapshot};

/// The starts of a boot.
const STARTS: u8 = 2;

/// The points a boot's table holds, in their order.
fn expected() -> Vec<(u8, RestoreAt)> {
    let mut points = vec![(0, RestoreAt::Boot)];
    for start in 1..=STARTS {
        points.extend([
            (start, RestoreAt::BeforeRegistration),
            (start, RestoreAt::Registered),
            (start, RestoreAt::Tuned),
            (start, RestoreAt::Tracked { common: true }),
            (start, RestoreAt::TakenDown),
        ]);
    }
    points
}

/// Whether `table` holds every point of a boot in its order, each read or
/// at rest with the domain off: the reason otherwise.
fn complete(table: &RestoreTable) -> Result<(), String> {
    let RestoreTable::Table { points, not_kept } = table else {
        return Err(format!("{table:?}"));
    };
    if *not_kept != 0 || points.len() != RESTORE_POINTS {
        return Err(format!("{} points, {not_kept} not kept", points.len()));
    }
    for (point, (start, at)) in points.iter().zip(expected()) {
        // A tracking pass's common branch is a record, not the verdict.
        let place = match point.at {
            RestoreAt::Tracked { .. } => RestoreAt::Tracked { common: true },
            other => other,
        };
        if (point.start, place) != (start, at) {
            return Err(format!("{point:?} where ({start}, {at:?}) was due"));
        }
        if let FieldsRead::BusClosed = point.read {
            return Err(format!("{point:?}: the bus closed with RF open"));
        }
    }
    Ok(())
}

/// One boot's two starts and its table, kept as `name`.
fn boot(cx: &mut Cx<'_>, name: &str) -> Result<Result<(), String>, Failure> {
    let cold = snapshot(cx, RECEIVER, Snapshot::Cold)?;
    let cause = cold
        .iter()
        .find(|reading| reading.item == service::Item::ResetCause)
        .map(|reading| reading.value);
    keep(
        cx,
        RECEIVER,
        &format!("restore-fields/{name}/reset-cause"),
        &cause,
    );
    for start in 1..=STARTS {
        let device = cx.device(RECEIVER)?;
        if !matches!(device.call(BringUp, BRING_UP)?, BroughtUp::Up { .. }) {
            return Ok(Err(format!("{name}: start {start} not brought up")));
        }
        if !tracked(cx)? {
            return Ok(Err(format!("{name}: start {start}: no pass was made")));
        }
        let taken = cx.device(RECEIVER)?.call(
            TakeDown {
                kind: TakeDownKind::FromOpen,
            },
            BRING_UP,
        )?;
        if !matches!(taken, TakenDown::Down { .. }) {
            return Ok(Err(format!(
                "{name}: start {start} not taken down: {taken:?}"
            )));
        }
    }
    let table = cx.device(RECEIVER)?.call(RestoreFields, STEP)?;
    keep(
        cx,
        RECEIVER,
        &format!("restore-fields/{name}/table"),
        &table,
    );
    Ok(complete(&table).map_err(|reason| format!("{name}: {reason}")))
}

/// A tracking pass at threshold zero after the bring-up's channel, the vendor's
/// policy set again after it.
fn tracked(cx: &mut Cx<'_>) -> Result<bool, Failure> {
    use service::{BusyChannel, PassThreshold, Passes, PassesSet, SetPasses};
    let passes = Passes::Every {
        millis: 1,
        threshold: PassThreshold::Zero,
        busy: BusyChannel::GoOn,
    };
    let device = cx.device(RECEIVER)?;
    device.call(SetPasses { passes }, STEP)?;
    // The passes since the last answer: some once the first has ended.
    for _ in 0..PASS_ANSWERS {
        if let PassesSet::Set(tally) = device.call(SetPasses { passes }, STEP)?
            && tally.passes > 0
        {
            device.call(
                SetPasses {
                    passes: Passes::Vendor,
                },
                STEP,
            )?;
            return Ok(true);
        }
    }
    Ok(false)
}

/// The answers a pass may take: each is a request's way, a millisecond at least,
/// and a pass that recalibrates takes some tens.
const PASS_ANSWERS: u32 = 200;

/// This boot, then the next after a harness reset.
pub(crate) fn restore_fields(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let first = boot(cx, "first")?;
    cx.device(RECEIVER)?.reset()?;
    let reset = boot(cx, "reset")?;
    check(
        first.is_ok() && reset.is_ok(),
        format!("{first:?}; {reset:?}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_hil_services_radio_pair::{BusForRead, RestorePoint, ToneArm, ToneControl};

    fn read() -> FieldsRead {
        FieldsRead::Read {
            bus: BusForRead::Open,
            fields: service::RestoreFieldValues {
                rx_dco_control: 0,
                pwdet_table_low: 0,
                pwdet_calibration: 0,
                tone: ToneControl {
                    selector_high: 0,
                    bits_8_9: 0,
                    negated_step_or_attenuation: 0,
                    tone: ToneArm::Disarmed,
                    bits_19_21: 0,
                    bits_22_23: 0,
                    txiq_polarity_image: 0,
                    bits_28_31: 0,
                },
            },
        }
    }

    fn table(points: impl IntoIterator<Item = (u8, RestoreAt, FieldsRead)>) -> RestoreTable {
        RestoreTable::Table {
            points: points
                .into_iter()
                .map(|(start, at, read)| RestorePoint { at, start, read })
                .collect(),
            not_kept: 0,
        }
    }

    #[test]
    fn a_boot_s_table_is_complete_with_every_point_in_its_order() {
        let whole = expected()
            .into_iter()
            .map(|(start, at)| (start, at, read()));
        assert_eq!(complete(&table(whole)), Ok(()));
        // The common branch's outcome and a domain off at rest are records.
        let records = expected().into_iter().map(|(start, at)| match at {
            RestoreAt::Tracked { .. } => (start, RestoreAt::Tracked { common: false }, read()),
            RestoreAt::Boot => (start, at, FieldsRead::DomainOff),
            _ => (start, at, read()),
        });
        assert_eq!(complete(&table(records)), Ok(()));
    }

    #[test]
    fn a_missing_point_a_wrong_order_or_a_closed_bus_is_not_complete() {
        let short = expected()
            .into_iter()
            .skip(1)
            .map(|(start, at)| (start, at, read()));
        assert!(complete(&table(short)).is_err());
        let mut swapped: Vec<_> = expected()
            .into_iter()
            .map(|(start, at)| (start, at, read()))
            .collect();
        swapped.swap(2, 3);
        assert!(complete(&table(swapped)).is_err());
        let closed = expected().into_iter().map(|(start, at)| match at {
            RestoreAt::Registered => (start, at, FieldsRead::BusClosed),
            _ => (start, at, read()),
        });
        assert!(complete(&table(closed)).is_err());
        assert!(complete(&RestoreTable::Refused(service::Refusal::NotBuilt)).is_err());
    }

    #[test]
    fn a_table_with_points_not_kept_is_not_complete() {
        let whole = expected()
            .into_iter()
            .map(|(start, at)| (start, at, read()));
        let RestoreTable::Table { points, .. } = table(whole) else {
            unreachable!("table() builds a table")
        };
        assert!(
            complete(&RestoreTable::Table {
                points,
                not_kept: 1
            })
            .is_err()
        );
    }

    #[test]
    fn a_table_cut_at_its_end_is_not_complete() {
        let cut = expected()
            .into_iter()
            .take(RESTORE_POINTS - 1)
            .map(|(start, at)| (start, at, read()));
        assert!(complete(&table(cut)).is_err());
    }

    #[test]
    fn a_point_under_another_start_is_not_complete() {
        let moved = expected()
            .into_iter()
            .enumerate()
            .map(|(index, (start, at))| {
                // The second start's take-down named as the first's.
                let start = if index == RESTORE_POINTS - 1 {
                    1
                } else {
                    start
                };
                (start, at, read())
            });
        assert!(complete(&table(moved)).is_err());
    }
}
