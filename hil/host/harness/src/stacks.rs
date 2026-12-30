//! How deep a device's stacks went, against the bounds that its image's build proved.
//!
//! A run can refute a proof and never make one: a depth is the least that a stack was used, since
//! a function may leave the deepest words of its frame unwritten. A stack deeper than its bound is
//! a defect of the stack analysis and fails the case. A stack that has no whole proof and whose size
//! the image declares is compared with that size, which it may not pass either: what is told says that
//! it is declared and not proven. The paint ends with the stack, so a stack written to its last word
//! is one that may have gone deeper. A bound with holes beside no declaration is not compared, and
//! the image's case does not pass for it.

use std::time::Duration;

use oer_board_host_link::{Boot, Link};
use oer_build_chip_profile::image_harts::{ImageHart, StackSize};
use oer_build_image_report::memory::Measurements;
use oer_protocols_hil_protocol::{GetStackDepths, HartStacks, StackDepths};

/// How long a device may take to say how deep its stacks went: it reads some kilobytes.
const ANSWER: Duration = Duration::from_secs(2);

/// What a build says of one stack.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Bound {
    /// No call goes deeper, in octets.
    Proven(u64),
    /// Its call has no whole proof, and the image says its size, in octets.
    Declared(u32),
    /// The image runs on it, its bound has holes, and nothing says its size.
    Unproven,
    /// The image has none.
    Absent,
}

/// What the image says of a stack's size.
type Said = Option<StackSize>;

/// The bounds of an image's stacks, by hart: the task stack's, then the interrupt stack's.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Bounds([[Bound; 2]; 2]);

/// The two stacks of a hart, as a reason names them.
const STACKS: [&str; 2] = ["task", "interrupt"];

impl Bounds {
    /// Of the program whose build `measured` its stacks and whose image says `harts` of them.
    pub(crate) fn of(measured: &Measurements, harts: &[ImageHart]) -> Self {
        let unproven = |said: Said| match said {
            Some(StackSize::Declared { bytes }) => Bound::Declared(bytes),
            Some(StackSize::Proven { .. }) | None => Bound::Unproven,
        };
        let bound = |name: String, said: Said| match measured.bounds.get(&name) {
            Some(bound) if bound.complete => Bound::Proven(bound.bytes),
            Some(_) => unproven(said),
            None if measured.allocated_stacks.contains_key(&name) => unproven(said),
            None => Bound::Absent,
        };
        Self([0, 1].map(|hart| {
            let said = harts.iter().find(|image| image.hart == hart);
            [
                bound(
                    format!("CPU{hart} task stack"),
                    said.map(|image| image.stack.size),
                ),
                bound(
                    format!("irq hart {hart}"),
                    said.map(|image| image.isr_stack.size),
                ),
            ]
        }))
    }

    /// `depths` beside them.
    fn judge(&self, depths: &StackDepths) -> Judged {
        let mut judged = Judged::default();
        let mut harts = Vec::new();
        for (hart, (bounds, HartStacks { task, interrupt })) in
            self.0.iter().zip(&depths.harts).enumerate()
        {
            let mut told = serde_json::Map::new();
            for ((name, bound), depth) in STACKS.iter().zip(bounds).zip([*task, *interrupt]) {
                let beside = match *bound {
                    Bound::Absent if depth == 0 => continue,
                    Bound::Proven(proven) => {
                        if u64::from(depth) > proven {
                            judged.broken.push(format!(
                                "hart {hart}'s {name} stack went {depth} octets deep, past the \
                                 {proven} that its image's build proved: the stack analysis has \
                                 a defect"
                            ));
                        }
                        serde_json::json!({ "deepest": depth, "bound": proven })
                    }
                    Bound::Declared(bytes) => {
                        if depth >= bytes {
                            judged.broken.push(format!(
                                "hart {hart}'s {name} stack went {depth} octets deep or deeper, \
                                 and its image declares {bytes}: the stack is too small"
                            ));
                        }
                        serde_json::json!({
                            "deepest": depth,
                            "size": bytes,
                            "size_is": "declared, not proven",
                        })
                    }
                    Bound::Absent | Bound::Unproven => {
                        judged.uncompared.push(format!(
                            "hart {hart}'s {name} stack went {depth} octets deep, and its \
                             image's build has no whole proof of its bound"
                        ));
                        serde_json::json!({ "deepest": depth, "bound": null })
                    }
                };
                told.insert((*name).to_owned(), beside);
            }
            harts.push(told.into());
        }
        judged.told.push(serde_json::Value::Array(harts));
        judged
    }
}

/// What a case's depths came to, of every boot that was asked.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Judged {
    /// The stacks past their bound, the interrupts that nobody serves and the steps of the clock: each fails the case.
    pub(crate) broken: Vec<String>,
    /// What was not told or compared though the device runs on: the case does not pass.
    pub(crate) uncompared: Vec<String>,
    /// Each answer, for the run's results; a reason where there was none.
    pub(crate) told: Vec<serde_json::Value>,
    /// What passed there and here between two answers of its clock, for the same.
    pub(crate) clock: Vec<serde_json::Value>,
}

impl Judged {
    /// The device's clock went beside this computer's so; none where there is nothing to compare.
    pub(crate) fn clocks(&mut self, passed: Option<crate::clocks::Passed>) {
        if let Some(passed) = passed {
            self.clock.push(passed.told);
            self.broken.extend(passed.stepped);
        }
    }

    /// Ask the device of `link`, on `boot`, and put its stacks beside `bounds`.
    /// Ask it too which interrupts nobody serves, those of `accounted` known.
    pub(crate) fn ask(
        &mut self,
        bounds: &Bounds,
        accounted: &mut crate::unserved::Accounted,
        link: &Link,
        boot: &Boot,
    ) {
        match link.call(boot, GetStackDepths, ANSWER) {
            Ok(depths) => {
                let mut judged = bounds.judge(&depths);
                self.broken.append(&mut judged.broken);
                self.uncompared.append(&mut judged.uncompared);
                self.told.append(&mut judged.told);
                match accounted.ask(link, boot) {
                    Ok(mut raised) => self.broken.append(&mut raised),
                    Err(reason) => self.uncompared.push(reason),
                }
            }
            Err(error) => {
                // A device that left the boot took its paint along: nothing is left to compare.
                let left = matches!(link.boot(ANSWER), Ok(next) if next.boot_id != boot.boot_id);
                let reason = if left {
                    "the device left the boot before it was asked".to_owned()
                } else {
                    let reason =
                        format!("the device did not say how deep its stacks went: {error}");
                    self.uncompared.push(reason.clone());
                    reason
                };
                self.told.push(reason.into());
            }
        }
    }
}

#[cfg(test)]
mod tests;
