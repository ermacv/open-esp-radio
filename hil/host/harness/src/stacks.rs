//! How deep a device's stacks went, against the bounds that its image's build proved.
//!
//! A run can refute a proof and never make one: a depth is the least that a stack was used, since
//! a function may leave the deepest words of its frame unwritten. A stack deeper than its bound is
//! a defect of the stack analysis and fails the case. An image without a whole proof is not
//! compared, and its case does not pass for it.

use std::time::Duration;

use oer_board_host_link::{Boot, Link};
use oer_build_image_report::memory::Measurements;
use oer_protocols_hil_protocol::{GetStackDepths, HartStacks, StackDepths};

/// How long a device may take to say how deep its stacks went: it reads some kilobytes.
const ANSWER: Duration = Duration::from_secs(2);

/// What a build says of one stack.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Bound {
    /// No call goes deeper, in octets.
    Proven(u64),
    /// The image runs on it, and its size is declared or its bound has holes.
    Unproven,
    /// The image has none.
    Absent,
}

/// The bounds of an image's stacks, by hart: the task stack's, then the interrupt stack's.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Bounds([[Bound; 2]; 2]);

/// The two stacks of a hart, as a reason names them.
const STACKS: [&str; 2] = ["task", "interrupt"];

impl Bounds {
    /// Of the program whose build `measured` its stacks.
    pub(crate) fn of(measured: &Measurements) -> Self {
        let bound = |name: String| match measured.bounds.get(&name) {
            Some(bound) if bound.complete => Bound::Proven(bound.bytes),
            Some(_) => Bound::Unproven,
            None if measured.allocated_stacks.contains_key(&name) => Bound::Unproven,
            None => Bound::Absent,
        };
        Self([0, 1].map(|hart| {
            [
                bound(format!("CPU{hart} task stack")),
                bound(format!("irq hart {hart}")),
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
                let proven = match *bound {
                    Bound::Absent if depth == 0 => continue,
                    Bound::Proven(proven) => Some(proven),
                    Bound::Absent | Bound::Unproven => None,
                };
                match proven {
                    Some(proven) if u64::from(depth) > proven => judged.broken.push(format!(
                        "hart {hart}'s {name} stack went {depth} octets deep, past the {proven} \
                         that its image's build proved: the stack analysis has a defect"
                    )),
                    Some(_) => {}
                    None => judged.uncompared.push(format!(
                        "hart {hart}'s {name} stack went {depth} octets deep, and its image's \
                         build has no whole proof of its bound"
                    )),
                }
                told.insert(
                    (*name).to_owned(),
                    serde_json::json!({ "deepest": depth, "bound": proven }),
                );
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
    /// The stacks past their bound, and the interrupts that nobody serves: each fails the case.
    pub(crate) broken: Vec<String>,
    /// What was not told or compared though the device runs on: the case does not pass.
    pub(crate) uncompared: Vec<String>,
    /// Each answer, for the run's results; a reason where there was none.
    pub(crate) told: Vec<serde_json::Value>,
}

impl Judged {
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
