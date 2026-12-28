//! The interrupts that a device raised though its image serves none of them.
//!
//! A chip closes such a line at its first entry and marks it. A mark stays until the chip's reset, so a
//! device tells it at the end of each later case of the boot too: it fails the case in which it was
//! told first, and no other. A case that raises one itself says so before it ends.

use std::collections::BTreeSet;
use std::time::Duration;

use oer_board_host_link::{Boot, Link};
use oer_protocols_hil_protocol::{GetUnservedLines, UnservedLines};

const ANSWER: Duration = Duration::from_secs(2);

/// The lines of a boot that are accounted for: told already, or awaited by a case. Each is a hart's
/// number and the line's.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Accounted {
    boot: u64,
    lines: BTreeSet<(usize, u32)>,
}

impl Accounted {
    fn on(&mut self, boot: u64) -> &mut BTreeSet<(usize, u32)> {
        if self.boot != boot {
            *self = Self {
                boot,
                lines: BTreeSet::new(),
            };
        }
        &mut self.lines
    }

    /// `line` of `hart` is raised by the case, on `boot`.
    pub(crate) fn expect(&mut self, boot: u64, hart: usize, line: u8) {
        self.on(boot).insert((hart, line.into()));
    }

    /// The reasons of what `told` has on `boot` that is not accounted for, which it is from now on.
    fn unexpected(&mut self, boot: u64, told: &UnservedLines) -> Vec<String> {
        let known = self.on(boot);
        let mut reasons = Vec::new();
        for (hart, marked) in told.harts.iter().enumerate() {
            for line in 0..u64::BITS {
                let raised = marked.checked_shr(line).unwrap_or(0) & 1 == 1;
                if raised && known.insert((hart, line)) {
                    reasons.push(format!(
                        "line {line} of hart {hart} raised an interrupt that nobody serves"
                    ));
                }
            }
        }
        reasons
    }

    /// Ask the device of `link`, on `boot`: the reasons of its lines that are not accounted for, each of
    /// which fails the case, or why it did not say.
    pub(crate) fn ask(&mut self, link: &Link, boot: &Boot) -> Result<Vec<String>, String> {
        link.call(boot, GetUnservedLines, ANSWER)
            .map(|told| self.unexpected(boot.boot_id, &told))
            .map_err(|error| {
                format!("the device did not say which interrupts nobody serves: {error}")
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(hart0: u64, hart1: u64) -> UnservedLines {
        UnservedLines {
            harts: [hart0, hart1],
        }
    }

    /// A mark outlives its case, and a reset ends it.
    #[test]
    fn a_line_fails_the_case_that_it_was_told_in_and_no_later_one_of_its_boot() {
        let mut lines = Accounted::default();
        assert!(lines.unexpected(1, &told(0, 0)).is_empty());
        let first = lines.unexpected(1, &told(1 << 47, 1 << 30));
        assert_eq!(
            first,
            [
                "line 47 of hart 0 raised an interrupt that nobody serves",
                "line 30 of hart 1 raised an interrupt that nobody serves",
            ]
        );
        assert!(lines.unexpected(1, &told(1 << 47, 1 << 30)).is_empty());
        assert_eq!(lines.unexpected(1, &told(1 << 47 | 1, 1 << 30)).len(), 1);
        assert_eq!(lines.unexpected(2, &told(1 << 47, 0)).len(), 1);
    }

    #[test]
    fn a_line_that_a_case_raises_is_its_own_on_that_hart_alone() {
        let mut lines = Accounted::default();
        lines.expect(1, 0, 30);
        assert!(lines.unexpected(1, &told(1 << 30, 0)).is_empty());
        assert_eq!(lines.unexpected(1, &told(1 << 30, 1 << 30)).len(), 1);
    }
}
