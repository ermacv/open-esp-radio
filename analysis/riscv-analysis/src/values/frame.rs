//! The words of a function's own frame that a call leaves as they were.
//!
//! Assumed with the calling convention ([`CallAbi`], whose documentation holds
//! the premise whole), and nowhere without it.
use super::*;

/// The frame of a function that lowers `sp` once, before its first call, and
/// what of it the function keeps to itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Frame {
    /// `sp` in the function's body, from its value at the entry.
    sp: i64,
    /// Its own words end here: at the lowest address in the frame that the
    /// function makes, or at the frame's top.
    end: i64,
}

impl Frame {
    /// The frame of the function of `nodes`, or none where the words it keeps
    /// to itself are not told: it moves `sp` behind its first call or by what
    /// is no constant, makes an address of `sp` by more than a constant's
    /// addition, or has a pointer to the frame's top.
    pub(super) fn of(nodes: &[Node], operations: &[Operation]) -> Option<Self> {
        let mut sp = 0_i64;
        let mut lowest = None::<i64>;
        let mut called = false;
        for (node, operation) in nodes.iter().zip(operations) {
            if operation.gap.is_some() {
                return None;
            }
            for &step in operation.steps.steps() {
                let moved = match step {
                    SemanticOp::Integer {
                        op: IntegerOp::Add,
                        dest,
                        left: Operand::Register(Reg::SP),
                        right: Operand::Immediate(by),
                    } if operation.relocation.is_none() => Some((dest, i64::from(by as i32))),
                    _ => None,
                };
                match moved {
                    Some((Reg::SP, by)) if by < 0 && called => return None,
                    Some((Reg::SP, by)) => sp = sp.checked_add(by.min(0))?,
                    // The frame's top is no object's start: what lies below it is
                    // reached from there.
                    Some((_, by)) if sp.checked_add(by)? >= 0 => return None,
                    Some((_, by)) => lowest = Some(lowest.map_or(by, |low| low.min(by))),
                    None if step.destination_register() == Some(Reg::SP) => return None,
                    None => match step {
                        SemanticOp::Memory { source, .. } if source != Some(Reg::SP) => {}
                        step if step.reads_register(Reg::SP) => return None,
                        _ => {}
                    },
                }
            }
            called |= operation.opaque_call
                || matches!(
                    node.decoded.flow,
                    InstructionFlow::Jump { link: true, .. }
                        | InstructionFlow::Indirect { link: true, .. }
                );
        }
        let end = match lowest {
            Some(low) => sp.checked_add(low)?.min(0),
            None => 0,
        };
        Some(Self { sp, end })
    }

    /// Whether `value`, made in a register that is not `sp`, names no word
    /// that this frame keeps to itself. The function made an address of one
    /// by a way its instructions do not show one by one: a subtraction from
    /// the address of an object above it.
    pub(super) fn keeps_from(&self, value: Value, sets: &Sets) -> bool {
        let own =
            |value: &Value| matches!(value, Value::Stack(at) if (self.sp..self.end).contains(at));
        match value {
            Value::Set(_) => {
                let set = sets.get(value);
                !set.values
                    .get(..set.len)
                    .is_none_or(|values| values.iter().any(own))
            }
            value => !own(&value),
        }
    }

    /// Give `state`, which an instruction left from `before`, the frame's own
    /// words that it forgot: by a call, or by a store whose address may be
    /// any. An access to the frame at a known address has said itself what it
    /// leaves.
    pub(super) fn restore(&self, before: &State, state: &mut State, effects: &[Effects]) {
        if before[Reg::SP.get()] != Value::Stack(self.sp)
            || effects.iter().any(|effects| {
                matches!(
                    effects.memory,
                    Some((_, _, Value::Stack(_) | Value::Set(_), _))
                )
            })
        {
            return;
        }
        for &(at, value) in before.slots.iter().flatten() {
            if let WordAddress::Stack(offset) = at
                && offset >= self.sp
                && offset.checked_add(4).is_some_and(|end| end <= self.end)
                && state.word(at).is_none()
            {
                state.remember_word(at, value);
            }
        }
    }
}

#[cfg(test)]
mod tests;
