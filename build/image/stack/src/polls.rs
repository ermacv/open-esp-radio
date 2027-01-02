//! The loops of a function's own instructions that read one address at every
//! turn ([`polls`]): a hart that goes round one with no store, call, fence or
//! `wfi` on the way loads that address again and again.
//!
//! A load belongs to one where a cycle of the function's graph leads from it
//! back to it past no such instruction and past no write of its base
//! register, or past none such alone where the value analysis knows its
//! address. Whether the loop [waits](Turns::Wait) or [counts](Turns::Count)
//! is asked of the registers it carries: one that moves by itself from turn
//! to turn ends the loop whatever the load reads. So does a branch that
//! constants, of the loop itself and from before it, turn out of it ([`Ring::is_spent`]): it is
//! passed for a few turns at most; and a branch that only leaves it by what another on the way found
//! of the same registers ([`Ring::is_refuted`]) is passed at none. A way round that the constants which it writes itself turn
//! out of the loop is no way ([`Ring::comes_back`]): so goes a state machine whose state the compiler keeps in a
//! register. What a load or a CSR gives
//! moves nothing by itself, so a poll up to a deadline waits. **A load whose address is made of what it gives**
//! moves it: that is a walk of a list by its links, whose next turn reads another place whatever stands there. As
//! with a count that goes round its bound, that the walk ends is the list's to say, and is not looked at. An atomic update made of
//! `lr` and `sc` does neither: it goes round only where the word [changed](Turns::Change)
//! since the turn before read it, so a word that stands still is read twice.
//!
//! Of each it is asked besides how often the load is read at the most, and that by what the hart does and not by the form of
//! the loop ([`Count`]): the ways are followed with the values that a register has on them, from the constants that it is given.
//! A load that no way comes to twice with one value is [proven](Turns::CountTo) to be read so often and no more.
//!
//! Not seen: a poll through a function that is not inlined, since its call
//! ends the search, and a loop over an indirect jump the value analysis did
//! not follow, which has no edge.

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Bound,
};

use oer_analysis_riscv_decode::{
    AccessKind, Comparison, Computation, Extensions, Flow, Input, Instruction, IntegerOp, Memory,
    Reg, decode,
};
use oer_analysis_riscv_model::CallAbi;
use oer_portable_values_address_space::{Address, Image};

/// What the value analysis knows of the address one load reads.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LoadAddress {
    /// One of these, exactly.
    Exact(BTreeSet<Address<Image>>),
    /// In the function's own frame or above it.
    Stack,
    /// Nothing.
    Unread,
}

impl LoadAddress {
    /// What is known of a load that is told of twice.
    pub(crate) fn or(self, other: Self) -> Self {
        match (self, other) {
            (Self::Exact(mut one), Self::Exact(other)) => {
                one.extend(other);
                Self::Exact(one)
            }
            (Self::Stack, Self::Stack) => Self::Stack,
            _ => Self::Unread,
        }
    }
}

/// What ends a loop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Turns {
    /// Nothing of its own: what the load reads, or the clock.
    Wait,
    /// A register that moves by itself from turn to turn, or a constant that the loop writes.
    Count,
    /// As [`Self::Count`], and the load reads so often at the most before the hart is past the loop, or does one of the things
    /// that end the search.
    CountTo(u32),
    /// The first turn that reads what the one before read.
    Change,
}

/// A load that reads one address at every turn of a loop.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Poll {
    pub site: Address<Image>,
    pub address: LoadAddress,
    pub turns: Turns,
}

type Graph = BTreeMap<Address<Image>, BTreeSet<Address<Image>>>;

/// The function's instructions, by address.
type Code = BTreeMap<Address<Image>, Instruction>;

/// The instructions of `bytes` from `start` on, but those the decoder refuses.
fn code(bytes: &[u8], start: Address<Image>, set: Extensions) -> Code {
    let mut code = Code::new();
    let mut index = 0_usize;
    while let Some(rest) = bytes.get(index..).filter(|rest| !rest.is_empty()) {
        let Some(pc) = u32::try_from(index)
            .ok()
            .and_then(|index| start.get().checked_add(index))
        else {
            break;
        };
        let length = match decode(rest, set) {
            Ok(decoded) => {
                code.insert(Address::new(pc), decoded.instruction());
                decoded.length()
            }
            Err(undecoded) => match undecoded.length() {
                Some(length) => length,
                None => break,
            },
        };
        index = index.saturating_add(length.bytes());
    }
    code
}

/// Whether a hart that passes `instruction` does something else than go round
/// and load: a store, a call, a trap, a fence (`pause` is one by its encoding)
/// or a `wfi`.
fn breaks(instruction: Instruction) -> bool {
    let stores = match instruction.memory() {
        Memory::None => false,
        Memory::Access(access) => !matches!(
            access.kind,
            AccessKind::Load { .. } | AccessKind::LoadReserved { .. }
        ),
        Memory::Stack(_) => true,
    };
    let leaves = match instruction.flow() {
        Flow::Next | Flow::Branch { .. } => false,
        Flow::Jump { link, .. } => link.written().is_some(),
        Flow::Return { .. } | Flow::TrapReturn(_) | Flow::Trap(_) => true,
    };
    stores
        || leaves
        || instruction.fence().is_some()
        || matches!(instruction, Instruction::Zifencei | Instruction::Wfi)
}

/// The base of the integer or floating-point load `instruction` is.
fn load_base(instruction: Instruction) -> Option<Reg> {
    match instruction.memory() {
        Memory::Access(access)
            if matches!(
                access.kind,
                AccessKind::Load { .. } | AccessKind::LoadReserved { .. }
            ) =>
        {
            Some(access.base)
        }
        _ => None,
    }
}

/// Take out of both graphs, one the other turned round, every node that no loop passes:
/// one that nothing leads to, or that leads to nothing.
fn trim(forward: &mut Graph, backward: &mut Graph) {
    let ends = |one: &Graph, other: &Graph| -> Vec<Address<Image>> {
        one.keys()
            .filter(|at| !other.contains_key(at))
            .copied()
            .collect()
    };
    let take = |from: &mut Graph, others: &mut Graph, at: Address<Image>| {
        for to in from.remove(&at).unwrap_or_default() {
            if let Some(rest) = others.get_mut(&to) {
                rest.remove(&at);
                if rest.is_empty() {
                    others.remove(&to);
                }
            }
        }
    };
    loop {
        let first = ends(forward, backward);
        let last = ends(backward, forward);
        if first.is_empty() && last.is_empty() {
            return;
        }
        for at in first {
            take(forward, backward, at);
        }
        for at in last {
            take(backward, forward, at);
        }
    }
}

/// The nodes `from` reaches in `graph` over at least one edge, past nodes that
/// `open` lets through.
fn reached(
    graph: &Graph,
    from: Address<Image>,
    open: &impl Fn(Address<Image>) -> bool,
) -> BTreeSet<Address<Image>> {
    let mut seen = BTreeSet::new();
    let mut work = vec![from];
    while let Some(at) = work.pop() {
        for &to in graph.get(&at).into_iter().flatten() {
            if open(to) && seen.insert(to) {
                work.push(to);
            }
        }
    }
    seen
}

/// The nodes on the cycles through `site` past open nodes alone; empty where
/// there is none.
fn cycle(
    forward: &Graph,
    backward: &Graph,
    site: Address<Image>,
    open: &impl Fn(Address<Image>) -> bool,
) -> BTreeSet<Address<Image>> {
    let ahead = reached(forward, site, open);
    if !ahead.contains(&site) {
        return BTreeSet::new();
    }
    let behind = reached(backward, site, open);
    ahead.intersection(&behind).copied().collect()
}

fn writes(instruction: Instruction) -> impl Iterator<Item = Reg> {
    instruction
        .writes()
        .integers()
        .collect::<Vec<_>>()
        .into_iter()
}

fn reads(instruction: Instruction) -> impl Iterator<Item = Reg> {
    instruction
        .reads()
        .integers()
        .collect::<Vec<_>>()
        .into_iter()
}

/// The registers whose value at `site` a later turn of `part` still reads, written in
/// `part`, and which move by themselves there: what a write of theirs is made of leads
/// back to them past no CSR, and past a load by its address alone.
fn moving(
    code: &Code,
    forward: &Graph,
    part: &BTreeSet<Address<Image>>,
    site: Address<Image>,
) -> BTreeSet<Reg> {
    // The registers read from each node on before they are written, in the part.
    let mut live: BTreeMap<Address<Image>, BTreeSet<Reg>> = BTreeMap::new();
    let mut changed = true;
    while changed {
        changed = false;
        for &at in part.iter().rev() {
            let Some(&instruction) = code.get(&at) else {
                continue;
            };
            let mut registers: BTreeSet<Reg> = forward
                .get(&at)
                .into_iter()
                .flatten()
                .filter(|to| part.contains(to))
                .filter_map(|to| live.get(to))
                .flatten()
                .copied()
                .collect();
            for register in writes(instruction) {
                registers.remove(&register);
            }
            registers.extend(reads(instruction));
            if live.get(&at) != Some(&registers) {
                live.insert(at, registers);
                changed = true;
            }
        }
    }
    // What each register's writes are made of.
    let mut made: BTreeMap<Reg, BTreeSet<Reg>> = BTreeMap::new();
    for instruction in part.iter().filter_map(|at| code.get(at)).copied() {
        let of: BTreeSet<Reg> = match load_base(instruction) {
            Some(base) => [base].into(),
            None if instruction.memory() == Memory::None && instruction.csr().is_none() => {
                reads(instruction).collect()
            }
            None => continue,
        };
        for register in writes(instruction) {
            made.entry(register).or_default().extend(&of);
        }
    }
    live.remove(&site)
        .unwrap_or_default()
        .into_iter()
        .filter(|&register| {
            let mut seen = BTreeSet::new();
            let mut work = vec![register];
            while let Some(at) = work.pop() {
                for &from in made.get(&at).into_iter().flatten() {
                    if from == register {
                        return true;
                    }
                    if seen.insert(from) {
                        work.push(from);
                    }
                }
            }
            false
        })
        .collect()
}

/// Whether `instruction` writes the value of `from` as it is: `mv` in either of its
/// encodings.
fn copies(instruction: Instruction, from: Reg) -> bool {
    let (from, zero) = (Input::Register(from), Input::Register(Reg::ZERO));
    instruction.value().single().is_some_and(|computation| {
        computation.op == IntegerOp::Add
            && [(from, Input::Immediate(0)), (from, zero), (zero, from)]
                .contains(&(computation.left, computation.right))
    })
}

/// Whether the loop `part` goes round only where its load at `site` read another value than
/// in the turn before. Its instructions are one ring: the load, then a branch that stays in
/// the ring while the value differs from a register, then that register's one write in the
/// ring, a copy of the value.
fn turns_on_a_change(
    code: &Code,
    forward: &Graph,
    part: &BTreeSet<Address<Image>>,
    site: Address<Image>,
) -> bool {
    let next = |at: Address<Image>| {
        let mut inside = forward
            .get(&at)
            .into_iter()
            .flatten()
            .filter(|to| part.contains(to));
        let first = inside.next().copied();
        first.filter(|_| inside.next().is_none())
    };
    let Some(value) = code.get(&site).and_then(|&load| writes(load).next()) else {
        return false;
    };
    // The register the value is compared with, once a branch did, and whether it took the
    // value since.
    let mut earlier = None;
    let mut copied = false;
    // Whether `value` still holds what the load read.
    let mut held = true;
    let mut at = site;
    for _ in 0..part.len() {
        let Some(to) = next(at) else {
            return false;
        };
        at = to;
        if at == site {
            return copied;
        }
        let Some(&instruction) = code.get(&at) else {
            return false;
        };
        if let Flow::Branch {
            comparison,
            left,
            right,
            offset,
        } = instruction.flow()
            && held
            && earlier.is_none()
            && (left == value) != (right == value)
        {
            let taken = Some(Address::new(at.get().wrapping_add(offset.as_u32()))) == next(at);
            if matches!(
                (comparison, taken),
                (Comparison::NotEqual, true) | (Comparison::Equal, false)
            ) {
                earlier = Some(if left == value { right } else { left });
            }
        }
        for register in writes(instruction) {
            if Some(register) == earlier {
                if copied || !held || !copies(instruction, value) {
                    return false;
                }
                copied = true;
            }
            held &= register != value;
        }
    }
    false
}

/// The values that a register may hold.
type Values = BTreeSet<u32>;

/// The most values that a computation of the loop is followed for: a counter has one or two.
const VALUES: usize = 64;

/// A function as a whole, for what a loop of it finds in a register that it never writes.
struct Whole {
    forward: Graph,
    backward: Graph,
    start: Address<Image>,
    /// Every jump of the function is known by its targets or leaves it, so no way in is missing.
    closed: bool,
}

impl Whole {
    /// What `register` holds at `at`: the constants that its writes give, on every way back. None
    /// where another value may stand there: a way back to the function's start, a write that is
    /// no constant, a call that may lose the register.
    fn constants(&self, code: &Code, register: Reg, at: Address<Image>) -> Option<Values> {
        if !self.closed {
            return None;
        }
        let kept = CallAbi::RiscvInteger.preserved().contains(&register);
        let mut values = Values::new();
        let mut seen = BTreeSet::from([at]);
        let mut work = vec![at];
        while let Some(to) = work.pop() {
            if to == self.start {
                return None;
            }
            for &from in self.backward.get(&to)? {
                let &instruction = code.get(&from)?;
                if writes(instruction).any(|written| written == register) {
                    let computation = instruction.value().single()?;
                    values.insert(without_zero(computation).constant(from)?);
                } else if !kept && calls(instruction) {
                    return None;
                } else if seen.insert(from) {
                    work.push(from);
                }
            }
        }
        (!values.is_empty()).then_some(values)
    }
}

/// Whether `instruction` calls: a jump that links.
fn calls(instruction: Instruction) -> bool {
    matches!(instruction.flow(), Flow::Jump { link, .. } if link.written().is_some())
}

/// `computation` with the zero register's value in its place.
fn without_zero(computation: Computation) -> Computation {
    let zero = |input| match input {
        Input::Register(Reg::ZERO) => Input::Immediate(0),
        other => other,
    };
    Computation {
        left: zero(computation.left),
        right: zero(computation.right),
        ..computation
    }
}

/// The most nodes, each with what is known there, that a way from a load is followed through ([`Ring::comes_back`]).
const STEPS: usize = 4096;

/// The registers whose value is known, each with it.
type Known = BTreeMap<Reg, u32>;

/// The nodes `part` of a function's loops.
struct Ring<'a> {
    code: &'a Code,
    forward: &'a Graph,
    backward: &'a Graph,
    whole: &'a Whole,
    part: &'a BTreeSet<Address<Image>>,
}

/// What a question of a branch found on its way.
#[derive(Default)]
struct Followed {
    /// The registers whose writes in the ring were followed.
    registers: BTreeSet<Reg>,
    /// What each write gives: none while it is asked, so one made of itself gives nothing.
    writes: BTreeMap<(Reg, Address<Image>), Option<Values>>,
}

impl Ring<'_> {
    /// The nodes of the ring that write `register`.
    fn writers(&self, register: Reg) -> impl Iterator<Item = Address<Image>> {
        self.part.iter().copied().filter(move |at| {
            self.code
                .get(at)
                .is_some_and(|&at| writes(at).any(|written| written == register))
        })
    }

    /// The writes of `register` that reach `at` on the ways round.
    fn reaching(&self, register: Reg, at: Address<Image>) -> BTreeSet<Address<Image>> {
        let writers: BTreeSet<_> = self.writers(register).collect();
        let mut reaching = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let mut work = vec![at];
        while let Some(to) = work.pop() {
            for &from in self.backward.get(&to).into_iter().flatten() {
                if writers.contains(&from) {
                    reaching.insert(from);
                } else if self.part.contains(&from) && seen.insert(from) {
                    work.push(from);
                }
            }
        }
        reaching
    }

    /// What `register` holds as the ring comes to `at`, once each of the registers that it is
    /// made of has had a write of the ring: the values that the writes reaching `at` give, on all
    /// the ways round, or the constants that stood in it before the ring, which never writes it.
    fn values(&self, register: Reg, at: Address<Image>, followed: &mut Followed) -> Option<Values> {
        if register == Reg::ZERO {
            return Some([0].into());
        }
        if self.writers(register).next().is_none() {
            return self.whole.constants(self.code, register, at);
        }
        followed.registers.insert(register);
        let mut values = Values::new();
        for from in self.reaching(register, at) {
            values.extend(self.written(register, from, followed)?);
        }
        (!values.is_empty() && values.len() <= VALUES).then_some(values)
    }

    /// What the write of `register` at `from` gives.
    fn written(
        &self,
        register: Reg,
        from: Address<Image>,
        followed: &mut Followed,
    ) -> Option<Values> {
        if let Some(known) = followed.writes.get(&(register, from)) {
            return known.clone();
        }
        followed.writes.insert((register, from), None);
        let computation = self.code.get(&from)?.value().single()?;
        let mut input = |input| match input {
            Input::Register(input) => self.values(input, from, followed),
            Input::Immediate(value) => Some([value].into()),
            Input::Pc => Some([from.get()].into()),
        };
        let (left, right) = (input(computation.left)?, input(computation.right)?);
        let values: Values = left
            .iter()
            .flat_map(|&left| {
                right
                    .iter()
                    .map(move |&right| computation.op.evaluate(left, right))
            })
            .collect();
        followed
            .writes
            .insert((register, from), Some(values.clone()));
        Some(values)
    }

    /// Whether the node `at` is a branch that the ring passes for a few turns at most. What
    /// it compares is made of constants alone, the ring's and those that stood before it; no way
    /// round through the branch goes past the writes of a register that the ring makes them in;
    /// and with any of those values it leaves the ring. So once a turn has written them, each of
    /// the next, the branch is not passed again.
    fn is_spent(&self, at: Address<Image>) -> bool {
        let Some(&instruction) = self.code.get(&at) else {
            return false;
        };
        let Flow::Branch {
            comparison,
            left,
            right,
            offset,
        } = instruction.flow()
        else {
            return false;
        };
        let mut followed = Followed::default();
        let (Some(left), Some(right)) = (
            self.values(left, at, &mut followed),
            self.values(right, at, &mut followed),
        ) else {
            return false;
        };
        let taken = Address::new(at.get().wrapping_add(offset.as_u32()));
        let after = self
            .code
            .range((Bound::Excluded(at), Bound::Unbounded))
            .next()
            .map(|(&after, _)| after);
        let leaves = left.iter().all(|&left| {
            right.iter().all(|&right| {
                let to = if comparison.evaluate(left, right) {
                    Some(taken)
                } else {
                    after
                };
                to.is_some_and(|to| !self.part.contains(&to))
            })
        });
        leaves
            && followed.registers.into_iter().all(|register| {
                let writers: BTreeSet<_> = self.writers(register).collect();
                let past = |at| self.part.contains(&at) && !writers.contains(&at);
                cycle(self.forward, self.backward, at, &past).is_empty()
            })
    }

    /// What the ring finds of two registers as it goes from the branch at `from` to `to`: the comparison that
    /// holds of them there. None where `from` is no branch, or goes to `to` either way.
    fn finds(&self, from: Address<Image>, to: Address<Image>) -> Option<(Comparison, Reg, Reg)> {
        let Flow::Branch {
            comparison,
            left,
            right,
            offset,
        } = self.code.get(&from)?.flow()
        else {
            return None;
        };
        let taken = Address::new(from.get().wrapping_add(offset.as_u32()));
        let (after, _) = self
            .code
            .range((Bound::Excluded(from), Bound::Unbounded))
            .next()?;
        if taken == *after {
            return None;
        }
        let holds = if to == taken {
            comparison
        } else {
            comparison.opposite()
        };
        Some((holds, left, right))
    }

    /// Whether the node `at` is a branch that no turn of the ring passes: on every way round to it another
    /// branch found the opposite of what it stays in the ring for, of the same registers, which nothing on the way
    /// writes.
    fn is_refuted(&self, at: Address<Image>) -> bool {
        let mut stays = self
            .forward
            .get(&at)
            .into_iter()
            .flatten()
            .filter(|to| self.part.contains(to));
        let (Some(&to), None) = (stays.next(), stays.next()) else {
            return false;
        };
        let Some((needs, left, right)) = self.finds(at, to) else {
            return false;
        };
        let mut seen = BTreeSet::new();
        let mut work = vec![at];
        while let Some(to) = work.pop() {
            for &from in self.backward.get(&to).into_iter().flatten() {
                if !self.part.contains(&from)
                    || self.finds(from, to) == Some((needs.opposite(), left, right))
                {
                    continue;
                }
                let written = self.code.get(&from).is_none_or(|&from| {
                    writes(from).any(|register| register == left || register == right)
                });
                if from == at || written {
                    return false;
                }
                if seen.insert(from) {
                    work.push(from);
                }
            }
        }
        true
    }
}

impl Ring<'_> {
    /// What stands in `register` each time that the hart comes to `at`, where that is one constant.
    fn always(&self, register: Reg, at: Address<Image>) -> Option<u32> {
        let values = self.whole.constants(self.code, register, at)?;
        values.first().copied().filter(|_| values.len() == 1)
    }

    /// What is known behind `instruction` at `at`, where `known` was before it.
    fn behind(at: Address<Image>, instruction: Instruction, known: &Known) -> Known {
        let stands = |input| match input {
            Input::Register(Reg::ZERO) => Some(0),
            Input::Register(register) => known.get(&register).copied(),
            Input::Immediate(value) => Some(value),
            Input::Pc => Some(at.get()),
        };
        let gives = instruction.value().single().and_then(|computation| {
            Some(
                computation
                    .op
                    .evaluate(stands(computation.left)?, stands(computation.right)?),
            )
        });
        let mut behind = known.clone();
        for register in writes(instruction) {
            match gives {
                Some(value) => behind.insert(register, value),
                None => behind.remove(&register),
            };
        }
        behind
    }

    /// Whether a way round leads from `site` back to it, once each branch goes where the constants on that way
    /// take it: a state that the loop writes into a register as a constant turns the hart out where the graph alone has a
    /// way on. What stands at the way's begin is what always stands there, so what holds of one turn holds of each. A
    /// way that is too long to follow comes back.
    fn comes_back(&self, site: Address<Image>) -> bool {
        let asked: BTreeSet<Reg> = self
            .part
            .iter()
            .filter_map(|at| self.code.get(at))
            .flat_map(|&at| reads(at))
            .collect();
        let known: Known = asked
            .into_iter()
            .filter_map(|register| Some((register, self.always(register, site)?)))
            .collect();
        let mut seen = BTreeSet::from([(site, known.clone())]);
        let mut work = vec![(site, known)];
        while let Some((at, known)) = work.pop() {
            let Some(&instruction) = self.code.get(&at) else {
                return true;
            };
            let behind = Self::behind(at, instruction, &known);
            for &to in self.forward.get(&at).into_iter().flatten() {
                let refused = self.finds(at, to).is_some_and(|(holds, left, right)| {
                    let stands = |register| match register {
                        Reg::ZERO => Some(0),
                        register => known.get(&register).copied(),
                    };
                    matches!(
                        (stands(left), stands(right)),
                        (Some(left), Some(right)) if !holds.evaluate(left, right)
                    )
                });
                if refused || !self.part.contains(&to) {
                    continue;
                }
                if to == site || seen.len() >= STEPS {
                    return true;
                }
                if seen.insert((to, behind.clone())) {
                    work.push((to, behind.clone()));
                }
            }
        }
        false
    }
}

/// The most pairs of a place and a value that a count is followed through ([`Count`]).
const PAIRS: usize = 16_384;

/// A place, and what the counting register holds as the hart comes there; none where that is not known, or where nobody asks
/// it again before it is written anew.
type Pair = (Address<Image>, Option<u32>);

/// What the hart does of a count: the ways of a function, each turned by the values of one register that it has on them.
///
/// The form of the loop is not asked. A write of a constant gives the register a value, an addition of a constant the next one,
/// and any other write none that is known. A branch that compares a known value with constants leads only where that
/// comparison does; every other branch leads both ways.
struct Count<'a> {
    code: &'a Code,
    whole: &'a Whole,
    register: Reg,
    /// The places from which the load is reached before a write gives the register a value that is not made of its own: where it
    /// matters what it holds.
    asks: BTreeSet<Address<Image>>,
    /// Where a branch of the count leads at which it compares the register, by what stands on the other side.
    against: BTreeMap<Address<Image>, Option<Values>>,
}

impl<'a> Count<'a> {
    fn of(code: &'a Code, whole: &'a Whole, register: Reg, site: Address<Image>) -> Self {
        let mut count = Self {
            code,
            whole,
            register,
            asks: BTreeSet::from([site]),
            against: BTreeMap::new(),
        };
        let mut work = vec![site];
        while let Some(at) = work.pop() {
            for &from in whole.backward.get(&at).into_iter().flatten() {
                if !count.writes_anew(from) && count.asks.insert(from) {
                    work.push(from);
                }
            }
        }
        for &at in &count.asks {
            let Some(Flow::Branch { left, right, .. }) = code.get(&at).map(|at| at.flow()) else {
                continue;
            };
            let other = match (left == register, right == register) {
                (true, false) => right,
                (false, true) => left,
                _ => continue,
            };
            let values = match other {
                Reg::ZERO => Some([0].into()),
                other => whole.constants(code, other, at),
            };
            count.against.insert(at, values);
        }
        count
    }

    /// What the addition at `at` adds to the register, where the instruction is one.
    fn step(&self, instruction: Instruction) -> Option<u32> {
        let computation = instruction.value().single()?;
        let own = writes(instruction).any(|written| written == self.register);
        match (computation.op, computation.left, computation.right) {
            (IntegerOp::Add, Input::Register(from), Input::Immediate(by))
                if own && from == self.register =>
            {
                Some(by)
            }
            _ => None,
        }
    }

    /// Whether the instruction at `at` gives the register a value that is not made of its own.
    fn writes_anew(&self, at: Address<Image>) -> bool {
        self.code.get(&at).is_none_or(|&instruction| {
            let kept = CallAbi::RiscvInteger.preserved().contains(&self.register);
            let writes = writes(instruction).any(|written| written == self.register);
            (writes && self.step(instruction).is_none()) || (!kept && calls(instruction))
        })
    }

    /// What the register holds behind the instruction at `at`.
    fn behind(&self, (at, value): Pair) -> Option<u32> {
        let &instruction = self.code.get(&at)?;
        if let Some(by) = self.step(instruction) {
            return value.map(|value| value.wrapping_add(by));
        }
        if !self.writes_anew(at) {
            return value;
        }
        let written = writes(instruction).any(|written| written == self.register);
        let computation = instruction.value().single().filter(|_| written)?;
        without_zero(computation).constant(at)
    }

    /// Whether the hart goes from `from` to `to` with `value` in the register before it.
    fn leads(&self, (from, value): Pair, to: Address<Image>) -> bool {
        let (Some(value), Some(Some(others))) = (value, self.against.get(&from)) else {
            return true;
        };
        let Some(Flow::Branch {
            comparison,
            left,
            offset,
            ..
        }) = self.code.get(&from).map(|at| at.flow())
        else {
            return true;
        };
        let taken = Address::new(from.get().wrapping_add(offset.as_u32()));
        let after = self
            .code
            .range((Bound::Excluded(from), Bound::Unbounded))
            .next()
            .map(|(&after, _)| after);
        others.iter().any(|&other| {
            let holds = if left == self.register {
                comparison.evaluate(value, other)
            } else {
                comparison.evaluate(other, value)
            };
            (holds && to == taken) || (!holds && Some(to) == after)
        })
    }

    /// The pairs that the hart comes to behind `pair`.
    fn next(&self, pair: Pair) -> impl Iterator<Item = Pair> {
        let behind = self.behind(pair);
        let ways = self.whole.forward.get(&pair.0).into_iter().flatten();
        ways.filter(move |&&to| self.leads(pair, to))
            .map(move |&to| (to, behind.filter(|_| self.asks.contains(&to))))
    }

    /// What the register holds each time that the hart comes to `site`, by every way from the writes that give it a value, past
    /// stores and calls too. None where there are more than [`PAIRS`].
    fn at(&self, site: Address<Image>) -> Option<BTreeSet<Pair>> {
        if !self.whole.closed {
            return None;
        }
        let mut seen = BTreeSet::new();
        let mut work = Vec::new();
        if self.asks.contains(&self.whole.start) {
            work.push((self.whole.start, None));
        }
        let anew = self.asks.iter().flat_map(|at| self.whole.backward.get(at));
        for &at in anew.flatten().filter(|at| !self.asks.contains(at)) {
            work.extend(
                self.next((at, None))
                    .filter(|(to, _)| self.asks.contains(to)),
            );
        }
        while let Some(pair) = work.pop() {
            if seen.len() >= PAIRS {
                return None;
            }
            if seen.insert(pair) {
                work.extend(self.next(pair).filter(|(to, _)| self.asks.contains(to)));
            }
        }
        seen.retain(|(at, _)| *at == site);
        Some(seen)
    }

    /// How often the load at `site` is met at the most on one way through the places `plain`. None where a way comes to it
    /// again with the same value, for then it may do so for good.
    fn most(&self, site: Address<Image>, plain: &BTreeSet<Address<Image>>) -> Option<u32> {
        let met = self.at(site)?;
        // From each time that it is met the next ones, and how many come before each.
        let mut ways: BTreeMap<Pair, BTreeSet<Pair>> = BTreeMap::new();
        let mut before: BTreeMap<Pair, usize> = met.iter().map(|&pair| (pair, 0)).collect();
        let mut passed = 0_usize;
        for &pair in &met {
            let mut seen = BTreeSet::new();
            let mut work = vec![pair];
            while let Some(from) = work.pop() {
                for to in self.next(from).filter(|(to, _)| plain.contains(to)) {
                    if !seen.insert(to) {
                        continue;
                    }
                    passed = passed.saturating_add(1);
                    if passed >= PAIRS {
                        return None;
                    }
                    if to.0 == site {
                        let count = before.get_mut(&to)?;
                        *count = count.saturating_add(1);
                        ways.entry(pair).or_default().insert(to);
                    } else {
                        work.push(to);
                    }
                }
            }
        }
        let mut most: BTreeMap<Pair, u32> = BTreeMap::new();
        let mut work: Vec<(Pair, u32)> = before
            .iter()
            .filter(|(_, before)| **before == 0)
            .map(|(&pair, _)| (pair, 1))
            .collect();
        while let Some((pair, times)) = work.pop() {
            most.insert(pair, times);
            for &to in ways.get(&pair).into_iter().flatten() {
                let far = most.entry(to).or_default();
                *far = (*far).max(times.saturating_add(1));
                let left = before.get_mut(&to)?;
                *left = left.saturating_sub(1);
                if *left == 0 {
                    work.push((to, *far));
                }
            }
        }
        // What is still behind another lies on a round.
        let ends = before.values().all(|before| *before == 0);
        most.into_values().max().filter(|_| ends)
    }
}

/// How often the load at `site` is met at the most on one way through the places `plain`, by the count of any register that a
/// branch there compares and that is written there.
fn most(
    code: &Code,
    whole: &Whole,
    plain: &BTreeSet<Address<Image>>,
    site: Address<Image>,
) -> Option<u32> {
    let instructions = || plain.iter().filter_map(|at| code.get(at)).copied();
    let written: BTreeSet<Reg> = instructions().flat_map(writes).collect();
    let compared: BTreeSet<Reg> = instructions()
        .filter_map(|at| match at.flow() {
            Flow::Branch { left, right, .. } => Some([left, right]),
            _ => None,
        })
        .flatten()
        .filter(|register| written.contains(register))
        .collect();
    compared
        .into_iter()
        .filter_map(|register| Count::of(code, whole, register, site).most(site, plain))
        .min()
}

/// What ends the loops through `site` past the nodes `open` lets through, or nothing where
/// there is none, the constants on the way asked too ([`Ring::comes_back`]). The nodes that write a register which moves by itself, and the branches that
/// are passed for a few turns at most or at none, are taken out until a loop is left in which there is
/// neither, or no loop.
fn turns(
    code: &Code,
    forward: &Graph,
    backward: &Graph,
    whole: &Whole,
    site: Address<Image>,
    open: &impl Fn(Address<Image>) -> bool,
) -> Option<Turns> {
    let mut part = cycle(forward, backward, site, open);
    if part.is_empty() {
        return None;
    }
    // What the loops end by whose nodes were taken out.
    let mut around = None;
    loop {
        let moving = moving(code, forward, &part, site);
        let ring = Ring {
            code,
            forward,
            backward,
            whole,
            part: &part,
        };
        let spent: BTreeSet<_> = part
            .iter()
            .copied()
            .filter(|&at| ring.is_spent(at) || ring.is_refuted(at))
            .collect();
        if moving.is_empty() && spent.is_empty() {
            if !ring.comes_back(site) {
                return around;
            }
            return Some(if turns_on_a_change(code, forward, &part, site) {
                Turns::Change
            } else {
                Turns::Wait
            });
        }
        let still = |at: Address<Image>| {
            part.contains(&at)
                && !spent.contains(&at)
                && code
                    .get(&at)
                    .is_some_and(|&at| !writes(at).any(|register| moving.contains(&register)))
        };
        let inner = cycle(forward, backward, site, &still);
        if inner.is_empty() || inner == part {
            return Some(Turns::Count);
        }
        part = inner;
        around = Some(Turns::Count);
    }
}

/// The loads of the function at `start` of `bytes`, whose graph is `edges`, that read one
/// address at every turn of a loop past no store, call, fence or `wfi`; `addresses` is what
/// the value analysis knows of each load, and `closed` whether no jump leads into the function but by
/// `edges`.
pub(crate) fn polls(
    bytes: &[u8],
    start: Address<Image>,
    set: Extensions,
    edges: &[(Address<Image>, Address<Image>)],
    closed: bool,
    addresses: &BTreeMap<Address<Image>, LoadAddress>,
) -> Vec<Poll> {
    // No edge leads back: no loop.
    if !edges.iter().any(|(from, to)| to <= from) {
        return Vec::new();
    }
    let code = code(bytes, start, set);
    let plain = |at: Address<Image>| code.get(&at).is_some_and(|&at| !breaks(at));
    let mut forward = Graph::new();
    let mut backward = Graph::new();
    let mut whole = Whole {
        forward: Graph::new(),
        backward: Graph::new(),
        start,
        closed,
    };
    for &(from, to) in edges {
        whole.forward.entry(from).or_default().insert(to);
        whole.backward.entry(to).or_default().insert(from);
        if plain(from) && plain(to) {
            forward.entry(from).or_default().insert(to);
            backward.entry(to).or_default().insert(from);
        }
    }
    trim(&mut forward, &mut backward);
    let mut polls = Vec::new();
    for &site in forward.keys() {
        let Some(base) = code.get(&site).and_then(|&at| load_base(at)) else {
            continue;
        };
        let address = match addresses.get(&site) {
            Some(known) => known.clone(),
            None if base == Reg::SP => LoadAddress::Stack,
            None => LoadAddress::Unread,
        };
        let one = matches!(&address, LoadAddress::Exact(at) if at.len() == 1);
        let stays = |at: Address<Image>| {
            one || code
                .get(&at)
                .is_some_and(|&at| !writes(at).any(|register| register == base))
        };
        if let Some(mut turns) = turns(&code, &forward, &backward, &whole, site, &stays) {
            if turns != Turns::Change {
                let plain = cycle(&forward, &backward, site, &|_| true);
                if let Some(most) = most(&code, &whole, &plain, site) {
                    turns = Turns::CountTo(most);
                }
            }
            polls.push(Poll {
                site,
                address,
                turns,
            });
        }
    }
    polls
}

#[cfg(test)]
mod tests;
