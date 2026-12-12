//! A record of a board's scans: passes of points, each scan's points in
//! the order it measured them, read from JSON.
//!
//! A pass holds its points in order; a row starts a scan of both
//! components, and each point is a component's code and the power read
//! there. The other points of the record (another search's) are passed
//! over. A scan starts at its first point's code less the first step, the
//! step scan's first precheck ([`crate::step`]).

use serde::Deserialize;

use crate::{Component, Word};

/// One pass of the record.
#[derive(Clone, Debug, Deserialize)]
pub struct Pass {
    pub pass: u32,
    /// Points the recording lost: a pass that lost any is refused.
    pub dropped: u32,
    pub points: Vec<Point>,
}

/// One point of a pass.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Point {
    /// A scan of both components starts.
    TxRow { row: u32 },
    /// A component's code and the power read there.
    TxPoint { component: u8, code: u16, sar: u16 },
    /// A point of another search.
    #[serde(other)]
    Other,
}

/// One scan of both components: its pass and row, and each component's
/// points in the order measured.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Scan {
    pub pass: u32,
    pub row: u32,
    pub points: [Vec<(u16, u16)>; 2],
}

/// The step the scan's first precheck takes up from its start.
const FIRST_STEP: u16 = 10;

impl Scan {
    /// `component`'s points.
    pub fn of(&self, component: Component) -> &[(u16, u16)] {
        let [first, second] = &self.points;
        match component {
            Component::First => first,
            Component::Second => second,
        }
    }

    /// Where the scan started: each component's first code less the first
    /// step; `None` for a component without points.
    pub fn start(&self) -> Option<Word> {
        let start = |component| {
            self.of(component)
                .first()
                .map(|&(code, _)| code.wrapping_sub(FIRST_STEP))
        };
        Some([start(Component::First)?, start(Component::Second)?])
    }
}

/// Why a record is not read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Refusal {
    /// Not the record's JSON.
    Json(String),
    /// A pass lost points.
    Dropped { pass: u32, dropped: u32 },
    /// A point before any row.
    Rowless { pass: u32 },
    /// A component other than 0 or 1.
    Component { pass: u32, component: u8 },
    /// A row without points of both components.
    Empty { pass: u32, row: u32 },
}

/// The scans of the record `json`, in its order.
///
/// # Errors
///
/// [`Refusal`]: the JSON is not a record, or a pass lost points, holds a
/// point outside a row or a component other than two, or a row lacks a
/// component.
pub fn scans(json: &[u8]) -> Result<Vec<Scan>, Refusal> {
    let passes: Vec<Pass> =
        serde_json::from_slice(json).map_err(|error| Refusal::Json(error.to_string()))?;
    let mut scans = Vec::new();
    for pass in passes {
        if pass.dropped != 0 {
            return Err(Refusal::Dropped {
                pass: pass.pass,
                dropped: pass.dropped,
            });
        }
        let mut current: Option<Scan> = None;
        for point in pass.points {
            match point {
                Point::TxRow { row } => {
                    if let Some(done) = current.take() {
                        scans.push(complete(done)?);
                    }
                    current = Some(Scan {
                        pass: pass.pass,
                        row,
                        points: [Vec::new(), Vec::new()],
                    });
                }
                Point::TxPoint {
                    component,
                    code,
                    sar,
                } => {
                    let scan = current
                        .as_mut()
                        .ok_or(Refusal::Rowless { pass: pass.pass })?;
                    let [first, second] = &mut scan.points;
                    match component {
                        0 => first.push((code, sar)),
                        1 => second.push((code, sar)),
                        _ => {
                            return Err(Refusal::Component {
                                pass: pass.pass,
                                component,
                            });
                        }
                    }
                }
                Point::Other => {}
            }
        }
        if let Some(done) = current {
            scans.push(complete(done)?);
        }
    }
    Ok(scans)
}

/// `scan`, refused where a component has no point.
fn complete(scan: Scan) -> Result<Scan, Refusal> {
    if scan.points.iter().any(Vec::is_empty) {
        return Err(Refusal::Empty {
            pass: scan.pass,
            row: scan.row,
        });
    }
    Ok(scan)
}

#[cfg(test)]
mod tests;
