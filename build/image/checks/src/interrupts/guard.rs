//! Report whether the optional guard covers a whole-frame stack adjustment
//! and the exception that records the overflow. Guard coverage never gates an image.

use super::{HartStack, InterruptStacks};
use oer_portable_values_address_space::{Address, Offset};
use std::collections::BTreeSet;

#[derive(Default)]
struct Frames {
    largest: Option<(u32, Offset)>,
    unknown: Vec<u32>,
}

impl InterruptStacks {
    fn hart_frames(&self, hart: &HartStack) -> Frames {
        let reached: BTreeSet<_> = hart
            .levels
            .iter()
            .chain([&hart.exception])
            .flat_map(|level| level.bound.reached.iter().copied())
            .collect();
        let mut frames = Frames::default();
        for address in reached {
            match self.frames.get(&address).copied().flatten() {
                Some(bytes) => {
                    if frames.largest.is_none_or(|(_, largest)| bytes > largest) {
                        frames.largest = Some((address.get(), bytes));
                    }
                }
                None => frames.unknown.push(address.get()),
            }
        }
        frames
    }

    /// Whether the image declines `hart`'s guard: the stack policy wrote
    /// zero bytes for it into the image's profile.
    pub(crate) fn guard_declined(&self, hart: u32) -> bool {
        self.contract.interrupts.isr_stack_guard_bytes.get(&hart) == Some(&0)
    }

    /// What an image that declines `hart`'s guard loses: where an overflow of
    /// its stack runs, unwatched. The harts' stacks lie in order from the
    /// SRAM's start, each one's top the next one's bottom.
    pub(crate) fn declined_loss(&self, hart: u32) -> String {
        let below = self
            .contract
            .interrupts
            .harts
            .iter()
            .copied()
            .take_while(|&other| other != hart)
            .last();
        match below {
            None => format!(
                "hart {hart} declines its guard: no trigger watches its interrupt stack, and an \
                 overflow runs below the SRAM's start unreported"
            ),
            Some(other) => format!(
                "hart {hart} declines its guard: no trigger watches its interrupt stack, and an \
                 overflow runs into the top of hart {other}'s interrupt stack unreported"
            ),
        }
    }

    pub(crate) fn guard_problem(&self, hart: &HartStack) -> Option<String> {
        if self.guard_declined(hart.core) {
            return None;
        }
        let frames = self.hart_frames(hart);
        let guard = match self.guard_bytes(hart.core) {
            Ok(guard) => guard,
            Err(error) => return Some(error.to_string()),
        };
        let exception = hart.exception.bytes.unwrap_or(hart.exception.partial);
        let largest = frames.largest.map_or(Offset::new(0), |(_, bytes)| bytes);
        // A sum past 32 bits is more than any guard.
        if exception
            .checked_add(largest)
            .is_none_or(|needed| needed > guard)
        {
            return Some(format!(
                "hart {}'s interrupt guard needs exception {} + largest frame {} bytes, more \
                 than its {} bytes",
                hart.core,
                exception.get(),
                largest.get(),
                guard.get()
            ));
        }
        if !frames.unknown.is_empty() {
            return Some(format!(
                "hart {}'s interrupt guard has {} reachable functions without a known frame: {}",
                hart.core,
                frames.unknown.len(),
                frames
                    .unknown
                    .iter()
                    .map(|&address| self.name(Address::new(address)))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        // An unknown exception also makes the hart's bound unknown. The
        // existing stack check rejects it for Product and reports its holes
        // for Diagnostic; the table keeps the partial value visibly marked.
        None
    }

    /// Each hart's guard against its exception entry and largest frame, as
    /// the record holds it.
    pub(super) fn guards(&self) -> Vec<oer_build_image_report::interrupts::Guard> {
        use oer_build_image_report::interrupts::{Depth, Guard};
        self.harts
            .iter()
            .map(|hart| {
                if self.guard_declined(hart.core) {
                    return Guard::Declined {
                        core: hart.core,
                        loss: self.declined_loss(hart.core),
                    };
                }
                let frames = self.hart_frames(hart);
                let guard = match self.guard_bytes(hart.core) {
                    Ok(guard) => guard,
                    Err(error) => {
                        return Guard::Unknown {
                            core: hart.core,
                            error: error.to_string(),
                        };
                    }
                };
                Guard::Measured {
                    core: hart.core,
                    guard: guard.get(),
                    exception: match hart.exception.bytes {
                        Some(bytes) => Depth::Bound(u64::from(bytes.get())),
                        None => Depth::Partial(u64::from(hart.exception.partial.get())),
                    },
                    largest: frames.largest.map(|(address, bytes)| {
                        (u64::from(bytes.get()), self.name(Address::new(address)))
                    }),
                    unknown: frames
                        .unknown
                        .into_iter()
                        .map(|address| self.name(Address::new(address)))
                        .collect(),
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Required, tests::partial};
    use oer_portable_values_address_space::{Address, Offset};
    use std::collections::BTreeSet;

    fn report(frame: Option<u32>) -> super::InterruptStacks {
        let mut report = partial(1000);
        report.harts[0].bytes = Some(Offset::new(1000));
        report.harts[0].exception.bytes = Some(Offset::new(432));
        report.harts[0].exception.partial = Offset::new(432);
        report.harts[0].exception.bound.reached = BTreeSet::from([0x1000].map(Address::new));
        report
            .frames
            .insert(Address::new(0x1000), frame.map(Offset::new));
        report
            .names
            .insert(Address::new(0x1000), "exception_helper".to_owned());
        report
    }

    #[test]
    fn a_frame_on_the_guard_boundary_passes_both_policies() {
        let report = report(Some(3664));
        for policy in [Required::Product, Required::Diagnostic] {
            assert!(report.check(policy).unwrap().is_empty());
        }
        assert!(
            report
                .render()
                .contains("0\t4096\t432\t3664\t4096\t0\texception_helper")
        );
    }

    #[test]
    fn a_declined_guard_warns_of_nothing_and_its_line_names_what_is_lost() {
        let mut report = report(Some(3665));
        report
            .contract
            .interrupts
            .isr_stack_guard_bytes
            .insert(0, 0);
        let linked = report.allocations.get_mut(&0).unwrap();
        linked.guard_bytes = Offset::new(0);
        linked.bytes = Offset::new(0x8000);
        for policy in [Required::Product, Required::Diagnostic] {
            assert!(report.check(policy).unwrap().is_empty());
        }
        let rendered = report.render();
        assert!(
            rendered.contains("0\thart 0 declines its guard: no trigger watches its interrupt stack, and an overflow runs below the SRAM's start unreported"),
            "{rendered}"
        );
        assert!(!rendered.contains("exception_helper"), "{rendered}");
    }

    #[test]
    fn one_byte_over_is_reported_under_both_policies_with_the_same_table() -> crate::Result<()> {
        let report = report(Some(3665));
        for policy in [Required::Product, Required::Diagnostic] {
            let warnings = report.check(policy)?;
            assert_eq!(warnings.len(), 1);
            let warning = warnings.first().ok_or("missing guard report")?;
            assert!(warning.contains("reported only"));
            assert!(warning.contains("0\t4096\t432\t3665\t4097\t-1\texception_helper"));
        }
        Ok(())
    }

    #[test]
    fn an_unknown_reachable_frame_is_not_silently_treated_as_zero() -> crate::Result<()> {
        let report = report(None);
        for policy in [Required::Product, Required::Diagnostic] {
            let warnings = report.check(policy)?;
            assert!(
                warnings
                    .iter()
                    .any(|warning| warning.contains("without a known frame"))
            );
        }
        assert!(report.render().contains("unknown frame: exception_helper"));
        Ok(())
    }

    #[test]
    fn all_reached_frames_count_including_tasks_off_the_critical_path_but_not_other_harts()
    -> crate::Result<()> {
        let mut report = report(Some(304));
        let mut level = report.harts[0].exception.clone();
        level.level = 2;
        level.bound.reached = BTreeSet::from([0x2000, 0x3000].map(Address::new));
        level.bound.path = vec![(Address::new(0x2000), Offset::new(16))];
        report.harts[0].levels.push(level);
        report.frames.extend([
            (Address::new(0x2000), Some(Offset::new(16))),
            (Address::new(0x3000), Some(Offset::new(3665))),
            (Address::new(0x4000), Some(Offset::new(10000))),
        ]);
        report
            .names
            .insert(Address::new(0x3000), "off_path_task".to_owned());
        assert!(
            report
                .check(Required::Product)?
                .iter()
                .any(|warning| warning.contains("off_path_task"))
        );
        report
            .frames
            .insert(Address::new(0x3000), Some(Offset::new(3664)));
        assert!(report.check(Required::Product)?.is_empty());
        let mut hart1 = report.harts[0].clone();
        hart1.core = 1;
        hart1.levels.clear();
        report.contract.interrupts.harts.push(1);
        let mut linked = report.allocations[&0].clone();
        linked.guard_bytes = Offset::new(1024);
        report.allocations.insert(1, linked);
        report
            .contract
            .interrupts
            .isr_stack_guard_bytes
            .insert(1, 1024);
        report.harts.push(hart1);
        assert!(report.check(Required::Product)?.is_empty());
        report.harts[1]
            .exception
            .bound
            .reached
            .insert(Address::new(0x3000));
        assert!(
            report
                .check(Required::Product)?
                .iter()
                .any(|warning| warning.contains("hart 1"))
        );
        Ok(())
    }
}
