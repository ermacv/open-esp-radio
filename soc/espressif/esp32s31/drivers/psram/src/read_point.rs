//! The choice of the read point: which run of good points is the window, and
//! which of its points is taken. No hardware.
//!
//! The vendor takes `last - width / 2`, the lower one of an even run's two
//! middle points, since he reads through the command port as the search does.
//! A program reads through the cache, whose window lies a step further
//! (HW_S31_PSRAM_READ_WINDOW_20261225): so here it is the upper one.

use core::num::NonZeroU32;

use oer_ip_ap_memory_octal_psram_block::{density_bytes, registers::mr2::Density};
use oer_portable_values_bounded::Index;
use oer_soc_espressif_esp32s31_ip_iomux_mspi_pin_block::{READ_POINTS, ReadPoint};

/// The octets of one block that the search reads at a point.
pub const BLOCK_BYTES: u32 = 128;

/// How the read point is searched for: values of the program's policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReadSearch {
    least: NonZeroU32,
    blocks: NonZeroU32,
}

impl ReadSearch {
    /// A search of `blocks` blocks a point, each block its own data, that
    /// refuses a window of fewer than `least` points; none for a zero, a
    /// width past the walk, or more blocks than the smallest die has that MR2 names.
    pub const fn new(least: u32, blocks: u32) -> Option<Self> {
        const MOST: u32 = density_bytes(Density::Mib4).get() / BLOCK_BYTES;
        match (NonZeroU32::new(least), NonZeroU32::new(blocks)) {
            (Some(least), Some(blocks))
                if least.get() as usize <= READ_POINTS && blocks.get() <= MOST =>
            {
                Some(Self { least, blocks })
            }
            _ => None,
        }
    }

    /// The least width of a window that a start goes on with.
    pub const fn least(self) -> u32 {
        self.least.get()
    }

    /// The blocks read at a point.
    pub const fn blocks(self) -> u32 {
        self.blocks.get()
    }
}

/// A run of points that read right, both ends in it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReadWindow {
    first: ReadPoint,
    last: ReadPoint,
}

impl ReadWindow {
    pub const fn first(self) -> ReadPoint {
        self.first
    }

    pub const fn last(self) -> ReadPoint {
        self.last
    }

    /// Its points.
    pub const fn width(self) -> u32 {
        self.last
            .number()
            .to_u32()
            .saturating_sub(self.first.number().to_u32())
            .saturating_add(1)
    }

    /// Its middle point, the upper one of two.
    pub fn middle(self) -> ReadPoint {
        let half = self
            .first
            .number()
            .distance_to(self.last.number())
            .saturating_add(1)
            / 2;
        ReadPoint::new(Index::clamped(
            self.first.number().get().saturating_add(half),
        ))
    }
}

/// The longest run of points for which `right` answers true, the first of
/// several; none where no point is right. Each point is asked once, in the
/// walk's order.
#[cfg(any(test, target_arch = "riscv32"))]
pub(crate) fn longest<E>(
    mut right: impl FnMut(ReadPoint) -> Result<bool, E>,
) -> Result<Option<ReadWindow>, E> {
    let mut longest: Option<ReadWindow> = None;
    let mut run: Option<ReadWindow> = None;
    for point in ReadPoint::walk() {
        run = if right(point)? {
            Some(ReadWindow {
                first: run.map_or(point, ReadWindow::first),
                last: point,
            })
        } else {
            None
        };
        if let Some(run) = run
            && longest.is_none_or(|longest| longest.width() < run.width())
        {
            longest = Some(run);
        }
    }
    Ok(longest)
}

/// The window of a start, and the point that it reads at from then on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReadPointTaken {
    pub window: ReadWindow,
    pub point: ReadPoint,
}

/// The word at `index` of the search's data: each its own, with about as many
/// ones as zeroes on every line.
#[cfg(any(test, target_arch = "riscv32"))]
pub(crate) const fn data(index: u32) -> u32 {
    let mixed = index.wrapping_add(1).wrapping_mul(0x9e37_79b1);
    let mixed = (mixed ^ (mixed >> 15)).wrapping_mul(0x85eb_ca77);
    mixed ^ (mixed >> 13)
}

#[cfg(test)]
mod tests {
    use core::convert::Infallible;
    use std::vec::Vec;

    use super::{ReadSearch, ReadWindow, data, longest};

    /// The window of the points in `right`: its ends, its width and its middle.
    fn chosen(right: impl Fn(u32) -> bool) -> Option<(u32, u32, u32, u32)> {
        let Ok(window) = longest::<Infallible>(|point| Ok(right(point.number().to_u32())));
        window.map(|window: ReadWindow| {
            (
                window.first().number().to_u32(),
                window.last().number().to_u32(),
                window.width(),
                window.middle().number().to_u32(),
            )
        })
    }

    /// Every run of the walk is found with its ends and its middle, which is
    /// no nearer to one end than to the other by more than the one point of
    /// an even run, then nearer to the last.
    #[test]
    fn every_run_is_found_and_its_middle_taken() {
        for first in 0..31 {
            for last in first..31 {
                let Some(found) = chosen(|point| (first..=last).contains(&point)) else {
                    panic!("a run has a window: {first} {last}");
                };
                let (from, to, width, middle) = found;
                assert_eq!((from, to, width), (first, last, last - first + 1));
                let (below, above) = (middle - first, last - middle);
                assert_eq!(below - above, (width + 1) % 2, "{first} {last}: {middle}");
            }
        }
        assert_eq!(chosen(|_| false), None);
    }

    /// The boards' windows, through the port: today's point, or the one below
    /// it where the soft point at the lower end read right.
    #[test]
    fn the_boards_windows_give_the_point_without_a_delay() {
        assert_eq!(
            chosen(|point| (7..=22).contains(&point)),
            Some((7, 22, 16, 15))
        );
        assert_eq!(
            chosen(|point| (7..=23).contains(&point)),
            Some((7, 23, 17, 15))
        );
        assert_eq!(
            chosen(|point| (6..=22).contains(&point)),
            Some((6, 22, 17, 14))
        );
    }

    /// A hole ends a run: the longer side is the window, the first of two
    /// alike.
    #[test]
    fn a_hole_splits_the_window() {
        assert_eq!(
            chosen(|point| (7..=22).contains(&point) && point != 10),
            Some((11, 22, 12, 17))
        );
        assert_eq!(
            chosen(|point| (4..=10).contains(&point) && point != 7),
            Some((4, 6, 3, 5))
        );
    }

    #[test]
    fn a_search_that_cannot_be_made_is_no_value() {
        assert!(ReadSearch::new(9, 100).is_some());
        assert!(ReadSearch::new(31, 1).is_some());
        for (least, blocks) in [(0, 100), (32, 100), (9, 0), (9, 32_769)] {
            assert_eq!(ReadSearch::new(least, blocks), None);
        }
    }

    /// No two words of a search are alike, and every line sees both values.
    #[test]
    fn the_data_differ_word_by_word() {
        let words: Vec<u32> = (0..3200).map(data).collect();
        let mut sorted = words.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), words.len());
        for bit in 0..32 {
            let ones = words.iter().filter(|word| *word >> bit & 1 != 0).count();
            assert!((1400..1800).contains(&ones), "bit {bit}: {ones}");
        }
    }
}
