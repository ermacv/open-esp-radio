//! Every parting of two records, not the first alone: the two sides aligned
//! procedure by procedure, each procedure's parting one block.
//!
//! The vendor's record is cut where its run marks a call of a parent the
//! comparison names ([`Mark::Called`]): each mark begins a procedure, which
//! ends at the next mark. Our record carries no marks of its own; its
//! border of each procedure is taken from the vendor's:
//!
//! - **carried:** where our accesses from our border are the vendor's
//!   procedure, access for access, our next border follows it;
//! - **found by its opening:** where they part, our next border is the
//!   first place after the parting where our accesses are the opening of
//!   the vendor's next procedure that has one; the procedures between, if
//!   any, have no border of ours, and the block holds them all. A
//!   procedure's opening is its first accesses, [`OPENING`] of them or as
//!   many more as it takes for the same search in the vendor's own record,
//!   from its parting, to find the procedure itself and nothing before it:
//!   a run of a helper the record repeats (a bus transaction) is no
//!   opening. A procedure whose every access is repeated before it has
//!   none;
//!   Of the later procedures whose openings our record holds, the one held
//!   first in it gives the border; or
//! - **not found:** where no later procedure's opening is found, the block
//!   runs to the records' ends. Our accesses past the border of the
//!   vendor's last procedure are a block of ours alone.
//!
//! No general alignment of two long sequences is made: what lies between
//! two borders is one block, less the accesses both sides share at its
//! start and at its end. A comparison whose vendor's run marks no call has
//! one procedure, the whole entry, and its block runs from the first
//! parting to the last.

use oer_analysis_journal_run::planes::{Mark, Planed, Viewed};
use oer_portable_machine_model::{Direction, Entry, EntryIndex, RawAccess};
use oer_portable_values_address_space::{Address, Image};

/// The accesses of the vendor's next procedure our record is searched for,
/// where it has as many.
pub const OPENING: usize = 16;

/// What a plane compares: every access, or the writes alone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Plane {
    Accesses,
    Writes,
}

impl Plane {
    fn holds(self, access: &RawAccess) -> bool {
        match self {
            Self::Accesses => true,
            Self::Writes => access.direction == Direction::Write,
        }
    }

    /// The plane's name in a report.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Accesses => "accesses",
            Self::Writes => "writes",
        }
    }
}

/// One access of a plane: its record entry and the access.
pub type Item = (EntryIndex, RawAccess);

/// The accesses of `view` that `plane` compares, each by its record entry.
pub fn items(view: &[Viewed], plane: Plane) -> Vec<Item> {
    view.iter()
        .filter_map(|viewed| match viewed.entry {
            Planed::Access(access) if plane.holds(&access) => Some((viewed.at, access)),
            _ => None,
        })
        .collect()
}

/// Each call the vendor's run marked in `entries`: its record entry and the
/// function called.
pub fn calls(entries: &[Entry<Mark>]) -> Vec<(EntryIndex, Address<Image>)> {
    entries
        .iter()
        .enumerate()
        .filter_map(|(at, entry)| match entry {
            Entry::Mark(Mark::Called(target)) => Some((EntryIndex::new(at), *target)),
            _ => None,
        })
        .collect()
}

/// How a block's two sides differ, as far as the accesses tell.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    /// Our accesses the vendor's side does not make.
    OursOnly,
    /// The vendor's accesses ours does not make.
    VendorOnly,
    /// The same accesses, one for one, at the same words in the same
    /// direction: some with another value (how many).
    Values(usize),
    /// The same accesses in another order.
    Order,
    /// Neither of these: the two sides' accesses differ otherwise.
    Other,
}

/// How a block's border after it was found on our side.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Border {
    /// By the opening of the vendor's procedure that follows the block.
    Opening,
    /// None: the block runs to the records' ends.
    NotFound,
}

/// One block: the vendor's procedures it lies in (the function each
/// called, none before the first call), each side's accesses in it, by
/// their index among the plane's accesses, its kind, and how the border
/// after it was found.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Block {
    pub procedures: Vec<Option<Address<Image>>>,
    pub ours: std::ops::Range<usize>,
    pub vendor: std::ops::Range<usize>,
    pub kind: Kind,
    pub border: Border,
}

/// A procedure of the vendor's: the function called (none before the
/// first call) and its accesses, by their index among the plane's.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Procedure {
    called: Option<Address<Image>>,
    accesses: std::ops::Range<usize>,
}

/// The vendor's `items` cut at its `calls`.
fn procedures(items: &[Item], calls: &[(EntryIndex, Address<Image>)]) -> Vec<Procedure> {
    let mut procedures = Vec::with_capacity(calls.len().saturating_add(1));
    let mut start = 0;
    let mut called = None;
    for &(at, target) in calls {
        let end = items.partition_point(|&(entry, _)| entry < at);
        procedures.push(Procedure {
            called,
            accesses: start..end,
        });
        start = end;
        called = Some(target);
    }
    procedures.push(Procedure {
        called,
        accesses: start..items.len(),
    });
    procedures
}

fn same(one: &[Item], other: &[Item]) -> bool {
    one.len() == other.len()
        && one
            .iter()
            .zip(other)
            .all(|((_, one), (_, other))| one == other)
}

/// The first place at or after `from` where `ours` holds `opening`.
fn find(ours: &[Item], from: usize, opening: &[Item]) -> Option<usize> {
    if opening.is_empty() {
        return None;
    }
    (from..=ours.len().saturating_sub(opening.len())).find(|&at| {
        ours.get(at..at.saturating_add(opening.len()))
            .is_some_and(|window| same(window, opening))
    })
}

/// The opening of the vendor's procedure at `procedure`: its first
/// accesses, [`OPENING`] of them or more, until the first place at or after
/// `from` where the vendor's record holds them is the procedure's start.
/// None where even all its accesses are held earlier.
fn opening(vendor: &[Item], from: usize, procedure: std::ops::Range<usize>) -> Option<&[Item]> {
    let accesses = vendor.get(procedure.clone())?;
    let least = accesses.len().min(OPENING);
    let shortest = accesses.get(..least)?;
    // The earlier places that hold the opening so far.
    let mut earlier: Vec<usize> = (from..procedure.start)
        .filter(|&at| {
            vendor
                .get(at..at.saturating_add(least))
                .is_some_and(|window| same(window, shortest))
        })
        .collect();
    let mut length = least;
    while !earlier.is_empty() {
        let (_, next) = accesses.get(length)?;
        earlier.retain(|&at| {
            vendor
                .get(at.saturating_add(length))
                .is_some_and(|(_, access)| access == next)
        });
        length = length.saturating_add(1);
    }
    (length > 0).then(|| accesses.get(..length)).flatten()
}

/// The kind of a block whose two sides are `ours` and `vendor`.
fn kind(ours: &[Item], vendor: &[Item]) -> Kind {
    if vendor.is_empty() {
        return Kind::OursOnly;
    }
    if ours.is_empty() {
        return Kind::VendorOnly;
    }
    let place = |access: &RawAccess| (access.region, access.offset, access.width, access.direction);
    if ours.len() == vendor.len()
        && ours
            .iter()
            .zip(vendor)
            .all(|((_, one), (_, other))| place(one) == place(other))
    {
        return Kind::Values(
            ours.iter()
                .zip(vendor)
                .filter(|((_, one), (_, other))| one.value != other.value)
                .count(),
        );
    }
    let sorted = |side: &[Item]| {
        let mut accesses: Vec<_> = side
            .iter()
            .map(|(_, access)| {
                (
                    access.region.name(),
                    access.offset,
                    access.direction == Direction::Write,
                    access.value,
                )
            })
            .collect();
        accesses.sort_unstable();
        accesses
    };
    if sorted(ours) == sorted(vendor) {
        Kind::Order
    } else {
        Kind::Other
    }
}

/// The block between our accesses `ours` and the vendor's `vendor`, less
/// the accesses both share at its start and at its end; none where they
/// are the same.
fn trimmed(
    ours: std::ops::Range<usize>,
    vendor: std::ops::Range<usize>,
    (our_items, vendor_items): (&[Item], &[Item]),
) -> Option<(std::ops::Range<usize>, std::ops::Range<usize>)> {
    let one = our_items.get(ours.clone()).unwrap_or(&[]);
    let other = vendor_items.get(vendor.clone()).unwrap_or(&[]);
    let start = one
        .iter()
        .zip(other)
        .take_while(|((_, one), (_, other))| one == other)
        .count();
    let end = one
        .get(start..)
        .unwrap_or(&[])
        .iter()
        .rev()
        .zip(other.get(start..).unwrap_or(&[]).iter().rev())
        .take_while(|((_, one), (_, other))| one == other)
        .count();
    let ours = ours.start.saturating_add(start)..ours.end.saturating_sub(end);
    let vendor = vendor.start.saturating_add(start)..vendor.end.saturating_sub(end);
    (!(ours.is_empty() && vendor.is_empty())).then_some((ours, vendor))
}

/// Every block where `ours` and `vendor` part, the vendor's procedures cut
/// at its `calls`.
pub fn blocks(
    ours: &[Item],
    vendor: &[Item],
    calls: &[(EntryIndex, Address<Image>)],
) -> Vec<Block> {
    let procedures = procedures(vendor, calls);
    let mut blocks = Vec::new();
    // Our border of the procedure at `index`.
    let mut border = 0_usize;
    let mut index = 0_usize;
    while let Some(procedure) = procedures.get(index) {
        let length = procedure.accesses.len();
        let theirs = vendor.get(procedure.accesses.clone()).unwrap_or(&[]);
        let carried = border.saturating_add(length);
        if ours
            .get(border..carried)
            .is_some_and(|ours| same(ours, theirs))
        {
            border = carried;
            index = index.saturating_add(1);
            continue;
        }
        // The first later procedure whose opening our record holds after
        // the accesses this one shares.
        let shared = ours
            .get(border..)
            .unwrap_or(&[])
            .iter()
            .zip(theirs)
            .take_while(|((_, one), (_, other))| one == other)
            .count();
        let parting = procedure.accesses.start.saturating_add(shared);
        let found = procedures
            .iter()
            .enumerate()
            .skip(index.saturating_add(1))
            .filter_map(|(next, later)| {
                let opening = opening(vendor, parting, later.accesses.clone())?;
                find(ours, border.saturating_add(shared), opening).map(|at| (next, at))
            })
            .min_by_key(|&(next, at)| (at, next));
        let (next, end, ending) = match found {
            Some((next, at)) => (next, at, Border::Opening),
            None => (procedures.len(), ours.len(), Border::NotFound),
        };
        let vendor_end = procedures
            .get(next)
            .map_or(vendor.len(), |later| later.accesses.start);
        if let Some((our_block, vendor_block)) = trimmed(
            border..end,
            procedure.accesses.start..vendor_end,
            (ours, vendor),
        ) {
            blocks.push(Block {
                procedures: procedures
                    .get(index..next)
                    .unwrap_or(&[])
                    .iter()
                    .map(|procedure| procedure.called)
                    .collect(),
                kind: kind(
                    ours.get(our_block.clone()).unwrap_or(&[]),
                    vendor.get(vendor_block.clone()).unwrap_or(&[]),
                ),
                ours: our_block,
                vendor: vendor_block,
                border: ending,
            });
        }
        border = end;
        index = next;
    }
    // Our accesses past the border of the vendor's last procedure.
    if border < ours.len() {
        blocks.push(Block {
            procedures: procedures
                .last()
                .map(|procedure| procedure.called)
                .into_iter()
                .collect(),
            ours: border..ours.len(),
            vendor: vendor.len()..vendor.len(),
            kind: Kind::OursOnly,
            border: Border::NotFound,
        });
    }
    blocks
}

#[cfg(test)]
mod tests;
