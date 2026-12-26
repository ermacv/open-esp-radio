//! Typed local semantics. No machine state, memory environment or repository access.
use crate::*;
pub use oer_analysis_riscv_decode::Reg;
pub(crate) use oer_analysis_riscv_decode::{Comparison, IntegerOp};

/// RV32 operations; a register operand is one of the 32 integer registers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operand {
    Register(Reg),
    Immediate(u32),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MemoryKind {
    Load,
    Store,
    LoadReserved,
    StoreConditional,
    Atomic,
    /// A word loaded into a floating-point register: no integer destination.
    FloatLoad,
    /// A floating-point register's word stored: no integer source.
    FloatStore,
}

/// An instruction's bounded local effect, before abstract interpretation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SemanticOp {
    Fence {
        fm: u8,
        predecessor: u8,
        successor: u8,
    },
    Integer {
        op: IntegerOp,
        dest: Reg,
        left: Operand,
        right: Operand,
    },
    Upper {
        dest: Reg,
        value: u32,
        pc_relative: bool,
    },
    Link {
        dest: Reg,
    },
    Memory {
        kind: MemoryKind,
        base: Reg,
        displacement: i32,
        width: Width,
        dest: Option<Reg>,
        source: Option<Reg>,
        swap: bool,
        signed: bool,
    },
    /// `dest` takes a value outside the integer model, such as a
    /// floating-point comparison, move or conversion result.
    Opaque {
        dest: Reg,
    },
    None,
    Unsupported,
}

impl SemanticOp {
    /// Whether a described input names `register`, or the operation is
    /// `Unsupported` (which conservatively may read any register).
    ///
    /// This is not a complete machine-instruction read set: `Link` omits
    /// the indirect jump's base, `None` can represent a branch, and `Opaque`
    /// can omit inputs. A false result alone cannot prove a register unused;
    /// callers must retain their ISA and control-flow checks. Register zero
    /// is treated like any other explicitly named operand.
    pub fn reads_register(self, register: Reg) -> bool {
        match self {
            Self::Integer { left, right, .. } => {
                [left, right].contains(&Operand::Register(register))
            }
            Self::Memory { base, source, .. } => base == register || source == Some(register),
            Self::Unsupported => true,
            Self::Fence { .. }
            | Self::Upper { .. }
            | Self::Link { .. }
            | Self::Opaque { .. }
            | Self::None => false,
        }
    }

    /// The described integer destination, including `x0`, even for an
    /// `Opaque` value. Callers decide whether to discard writes to zero.
    ///
    /// `None` means no destination is described, not that the machine
    /// instruction writes nothing. In particular, `Unsupported` must still
    /// invalidate proofs that require known effects.
    pub fn destination_register(self) -> Option<Reg> {
        match self {
            Self::Integer { dest, .. }
            | Self::Upper { dest, .. }
            | Self::Link { dest }
            | Self::Opaque { dest } => Some(dest),
            Self::Memory { dest, .. } => dest,
            Self::Fence { .. } | Self::None | Self::Unsupported => None,
        }
    }
}

/// The most operations one instruction lifts to.
///
/// SOURCE: the RISC-V Code Size Reduction (Zc) specification, Zcmp,
/// `cm.popretz`: the longest form loads its 13 listed registers
/// (`{ra, s0-s11}`), zeroes `a0`, raises `sp` and returns.
pub const MAX_STEPS: usize = 16;

/// What one instruction does: its operations in the order the ISA gives.
///
/// Most instructions are one operation. A form that moves several registers
/// at once (a register list's push or pop, a pair of moves) is several,
/// each a plain operation. A reader that takes an instruction as one
/// operation asks [`Lifted::operation`], which answers `Unsupported` for a
/// form of several steps: it may write any register.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Lifted {
    steps: [SemanticOp; MAX_STEPS],
    /// At most [`MAX_STEPS`]: both constructors take no more.
    len: usize,
}

impl Lifted {
    /// An instruction that is one operation.
    pub const fn one(operation: SemanticOp) -> Self {
        let mut steps = [SemanticOp::None; MAX_STEPS];
        steps[0] = operation;
        Self { steps, len: 1 }
    }

    /// An instruction of the steps `steps` yields, in their order. The
    /// lifter proves at compile time that none of its forms has more than
    /// [`MAX_STEPS`]; the steps past it are not taken.
    pub fn steps_of(steps: impl IntoIterator<Item = SemanticOp>) -> Self {
        let mut out = [SemanticOp::None; MAX_STEPS];
        let len = out
            .iter_mut()
            .zip(steps)
            .map(|(slot, step)| *slot = step)
            .count();
        Self { steps: out, len }
    }

    /// The operations, in the order the instruction performs them.
    pub fn steps(&self) -> &[SemanticOp] {
        // `len` is at most `MAX_STEPS`, so the range is always inside.
        self.steps.get(..self.len).unwrap_or(&self.steps)
    }

    /// The instruction as one operation: its one step, or `Unsupported`
    /// when it has several, which a reader of one operation cannot take.
    pub fn operation(&self) -> SemanticOp {
        match self.steps() {
            [one] => *one,
            _ => SemanticOp::Unsupported,
        }
    }
}

impl From<SemanticOp> for Lifted {
    fn from(operation: SemanticOp) -> Self {
        Self::one(operation)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ValueRelocation {
    Ignore,
    UpperAbsolute,
    UpperPcRelative,
    CallUpper,
    LowerAbsolute,
    LowerPcRelative,
    Unsupported,
}
/// Extends structural decoding without adding filesystem or execution authority.
pub trait FunctionSemantics: FunctionDecoder {
    /// A wait that preserves integer registers but allows external memory
    /// changes. The common evaluator discards remembered words at this point.
    fn interrupt_wait(&self, _bytes: &[u8]) -> bool {
        false
    }
    fn branch(&self, _bytes: &[u8]) -> Option<(Comparison, Operand, Operand)> {
        None
    }
    fn lift(&self, bytes: &[u8]) -> Lifted;
    /// The integer registers the instruction in `bytes` reads that its
    /// lifted operation does not follow, as a mask by register number.
    /// Of an operation the decoder does not lift, every register but `x0`;
    /// a decoder whose every lifted operation names its reads answers
    /// none for the others.
    fn unfollowed_reads(&self, bytes: &[u8]) -> u32 {
        if self.lift(bytes).operation() == SemanticOp::Unsupported {
            !1
        } else {
            0
        }
    }
    fn value_relocation(
        &self,
        relocation: &FunctionRelocation,
        operation: SemanticOp,
    ) -> ValueRelocation;
}
/// Values are relative to this recipe's input/object unless an exact symbol is supplied.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize, Hash)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum AbstractValue {
    Unknown,
    Alternatives { values: ValueAlternatives },
    Expression { id: u32 },
    Constant { value: u32 },
    ImageAddress { address: u32 },
    Section { section: u32, offset: i64 },
    Symbol { symbol: SymbolId, addend: i64 },
    EntryStack { offset: i64 },
}
/// Maximum exact alternatives retained by the finite-value profile.
pub const MAX_VALUE_ALTERNATIVES: usize = 8;
/// Nonrecursive exact leaves. Alternatives never contain expressions or other sets.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize, Hash)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ValueAlternative {
    Constant { value: u32 },
    ImageAddress { address: u32 },
    Section { section: u32, offset: i64 },
    Symbol { symbol: SymbolId, addend: i64 },
    EntryStack { offset: i64 },
}
impl ValueAlternative {
    pub fn as_value(&self) -> AbstractValue {
        match self {
            Self::Constant { value } => AbstractValue::Constant { value: *value },
            Self::ImageAddress { address } => AbstractValue::ImageAddress { address: *address },
            Self::Section { section, offset } => AbstractValue::Section {
                section: *section,
                offset: *offset,
            },
            Self::Symbol { symbol, addend } => AbstractValue::Symbol {
                symbol: symbol.clone(),
                addend: *addend,
            },
            Self::EntryStack { offset } => AbstractValue::EntryStack { offset: *offset },
        }
    }
    pub fn from_value(value: &AbstractValue) -> Option<Self> {
        Some(match value {
            AbstractValue::Constant { value } => Self::Constant { value: *value },
            AbstractValue::ImageAddress { address } => Self::ImageAddress { address: *address },
            AbstractValue::Section { section, offset } => Self::Section {
                section: *section,
                offset: *offset,
            },
            AbstractValue::Symbol { symbol, addend } => Self::Symbol {
                symbol: symbol.clone(),
                addend: *addend,
            },
            AbstractValue::EntryStack { offset } => Self::EntryStack { offset: *offset },
            _ => return None,
        })
    }
}
/// Canonical, bounded set; serde rejects oversized, singleton and noncanonical sets.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Hash)]
#[serde(transparent)]
pub struct ValueAlternatives(Vec<ValueAlternative>);
impl ValueAlternatives {
    pub fn new(mut values: Vec<ValueAlternative>) -> Result<Self> {
        if values.len() > MAX_VALUE_ALTERNATIVES {
            return Err(Error::new(
                ErrorCode::InvalidRequest,
                "too many value alternatives",
            ));
        }
        values.sort_unstable();
        values.dedup();
        if values.len() < 2 {
            return Err(Error::new(
                ErrorCode::InvalidRequest,
                "alternatives require at least two distinct values",
            ));
        }
        Ok(Self(values))
    }
    pub fn values(&self) -> &[ValueAlternative] {
        &self.0
    }
    pub fn allocated_bytes(&self) -> u64 {
        (self.0.capacity() * std::mem::size_of::<ValueAlternative>()) as u64
            + self
                .0
                .iter()
                .map(|v| match v {
                    ValueAlternative::Symbol { symbol, .. } => {
                        symbol.object.artifact.allocated_bytes()
                    }
                    _ => 0,
                })
                .sum::<u64>()
    }
}
impl<'de> Deserialize<'de> for ValueAlternatives {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = ValueAlternatives;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("2..=8 sorted distinct exact alternatives")
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut values = Vec::with_capacity(MAX_VALUE_ALTERNATIVES);
                while let Some(value) = seq.next_element::<ValueAlternative>()? {
                    if values.len() == MAX_VALUE_ALTERNATIVES
                        || values.last().is_some_and(|v| v >= &value)
                    {
                        return Err(serde::de::Error::custom(
                            "oversized or noncanonical alternatives",
                        ));
                    }
                    values.push(value);
                }
                if values.len() < 2 {
                    return Err(serde::de::Error::custom("alternatives require two values"));
                }
                Ok(ValueAlternatives(values))
            }
        }
        deserializer.deserialize_seq(Visitor)
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RelocationSite {
    pub section: u32,
    pub index: u64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SemanticGapReason {
    WaitMemory,
    UnsupportedInstruction,
    OpaqueCall,
    ConflictingBoundary,
    UnresolvedRelocation,
    UnexpandedControlFlow,
    AlternativeLimit,
    /// This function's expression pool is full; new expressions are unknown.
    ExpressionLimit,
}
/// None in an old manifest means analysis was not performed, not zero coverage.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SemanticSummary {
    pub complete: bool,
    pub values: u64,
    pub known_values: u64,
    pub accesses: u64,
    pub known_addresses: u64,
    pub gaps: u64,
}

/// Explicit assumption about integer calling conventions; not inferred from ELF flags.
///
/// Two things are assumed with it, and neither is read from the machine code:
///
/// 1. **A callee leaves the registers it has to preserve** as it found them
///    ([`Self::callee_saved`], [`Self::unallocatable`]), and gives its result
///    in [`Self::results`].
/// 2. **What a function's frame keeps to itself, nobody else changes**: a word
///    of the frame below the lowest address in it that the function makes lives
///    through a call and through a store whose address is not known. This rests
///    on the compiler in two ways:
///    - an address made of an object is never taken below that object's start,
///      by the function, by its callee or by whoever else holds it, and the
///      function makes the start of each object that it gives away or reaches
///      by a number that is not known: it does not count down from the end;
///    - at the bottom of the frame lie the arguments a call passes on the
///      stack, which the psABI lets the callee change. The compiler does not
///      read them back as its own: a word it asks again after the call is none
///      of them.
///
///    A function whose own instructions do not show both ends of this has no
///    such word: one that moves `sp` behind its first call or by what is no
///    constant, stores `sp`, makes an address of it by more than adding a
///    constant, or has a pointer to its frame's top.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CallAbi {
    RiscvInteger,
}

impl CallAbi {
    /// The integer registers that carry a call's first argument words, in
    /// order (`a0` to `a7`).
    pub const fn arguments(self) -> [Reg; 8] {
        match self {
            Self::RiscvInteger => [
                Reg::constant::<10>(),
                Reg::constant::<11>(),
                Reg::constant::<12>(),
                Reg::constant::<13>(),
                Reg::constant::<14>(),
                Reg::constant::<15>(),
                Reg::constant::<16>(),
                Reg::constant::<17>(),
            ],
        }
    }

    /// The integer registers that carry a call's result (`a0`, `a1`).
    pub const fn results(self) -> [Reg; 2] {
        match self {
            Self::RiscvInteger => [Reg::A0, Reg::A1],
        }
    }

    /// The integer registers a callee saves and restores (`sp`, `s0` to
    /// `s11`).
    ///
    /// SOURCE: RISC-V ELF psABI, Integer Register Convention: "Preserved
    /// across calls" is "Yes" for `sp` and `s0`–`s11`.
    pub const fn callee_saved(self) -> [Reg; 13] {
        match self {
            Self::RiscvInteger => [
                Reg::constant::<2>(),
                Reg::constant::<8>(),
                Reg::constant::<9>(),
                Reg::constant::<18>(),
                Reg::constant::<19>(),
                Reg::constant::<20>(),
                Reg::constant::<21>(),
                Reg::constant::<22>(),
                Reg::constant::<23>(),
                Reg::constant::<24>(),
                Reg::constant::<25>(),
                Reg::constant::<26>(),
                Reg::constant::<27>(),
            ],
        }
    }

    /// The integer registers no function allocates (`gp`, `tp`): a call
    /// leaves them as it found them, and no callee saves them.
    ///
    /// SOURCE: RISC-V ELF psABI, Integer Register Convention: `gp` and `tp`
    /// are "Unallocatable".
    pub const fn unallocatable(self) -> [Reg; 2] {
        match self {
            Self::RiscvInteger => [Reg::constant::<3>(), Reg::constant::<4>()],
        }
    }

    /// The integer registers a call leaves as it found them: the
    /// callee-saved and the unallocatable ones, ascending.
    pub fn preserved(self) -> Vec<Reg> {
        let mut preserved: Vec<Reg> = self
            .callee_saved()
            .into_iter()
            .chain(self.unallocatable())
            .collect();
        preserved.sort_unstable();
        preserved
    }

    /// The integer registers a call may clobber: every one but `zero` and
    /// the preserved ones.
    pub const fn clobbered(self) -> [Reg; 16] {
        match self {
            Self::RiscvInteger => [
                Reg::constant::<1>(),
                Reg::constant::<5>(),
                Reg::constant::<6>(),
                Reg::constant::<7>(),
                Reg::constant::<10>(),
                Reg::constant::<11>(),
                Reg::constant::<12>(),
                Reg::constant::<13>(),
                Reg::constant::<14>(),
                Reg::constant::<15>(),
                Reg::constant::<16>(),
                Reg::constant::<17>(),
                Reg::constant::<28>(),
                Reg::constant::<29>(),
                Reg::constant::<30>(),
                Reg::constant::<31>(),
            ],
        }
    }
}
/// Flat DAG. References must point to earlier records in the same function.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Hash)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Expression {
    EntryRegister {
        register: u8,
    },
    Integer {
        op: IntegerOp,
        left: AbstractValue,
        right: AbstractValue,
    },
    Load {
        address: AbstractValue,
        width: u8,
        signed: bool,
    },
    CallResult {
        callsite: u64,
        register: u8,
    },
}

/// The numbers a value may be, as far as the analysis knows them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Concrete {
    /// It is one of these, and nothing else.
    Every(Vec<u32>),
    /// It may be one of these, or something the analysis does not know.
    Some(Vec<u32>),
}

impl Concrete {
    /// The numbers named, whole or not.
    pub fn values(&self) -> &[u32] {
        match self {
            Self::Every(values) | Self::Some(values) => values,
        }
    }
}

impl AbstractValue {
    /// The constants and image addresses the value may be: a constant, an
    /// image address, or the alternatives of those kinds, all of them when
    /// every alternative is one.
    pub fn concrete(&self) -> Concrete {
        match self {
            Self::Constant { value } => Concrete::Every(vec![*value]),
            Self::ImageAddress { address } => Concrete::Every(vec![*address]),
            Self::Alternatives { values } => {
                let known: Vec<u32> = values
                    .values()
                    .iter()
                    .filter_map(|value| match value {
                        ValueAlternative::Constant { value } => Some(*value),
                        ValueAlternative::ImageAddress { address } => Some(*address),
                        _ => None,
                    })
                    .collect();
                if known.len() == values.values().len() {
                    Concrete::Every(known)
                } else {
                    Concrete::Some(known)
                }
            }
            _ => Concrete::Some(Vec::new()),
        }
    }

    /// The bytes the value holds outside itself: the measure of its work
    /// where an analysis charges a value by its size.
    pub fn allocated_bytes(&self) -> u64 {
        match self {
            Self::Alternatives { values } => values.allocated_bytes(),
            Self::Symbol { symbol, .. } => symbol.object.artifact.allocated_bytes(),
            _ => 0,
        }
    }
}
impl Expression {
    /// The bytes the expression's operands hold outside it, as
    /// [`AbstractValue::allocated_bytes`] measures them.
    pub fn allocated_bytes(&self) -> u64 {
        match self {
            Self::Integer { left, right, .. } => left.allocated_bytes() + right.allocated_bytes(),
            Self::Load { address, .. } => address.allocated_bytes(),
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_every_concrete_number_it_names_or_some_of_them() {
        assert_eq!(
            AbstractValue::Constant { value: 7 }.concrete(),
            Concrete::Every(vec![7])
        );
        assert_eq!(
            AbstractValue::ImageAddress { address: 0x40 }.concrete(),
            Concrete::Every(vec![0x40])
        );
        let alternatives = |values: Vec<ValueAlternative>| AbstractValue::Alternatives {
            values: ValueAlternatives::new(values).unwrap(),
        };
        assert_eq!(
            alternatives(vec![
                ValueAlternative::Constant { value: 1 },
                ValueAlternative::ImageAddress { address: 0x40 },
            ])
            .concrete(),
            Concrete::Every(vec![1, 0x40])
        );
        let partly = alternatives(vec![
            ValueAlternative::Constant { value: 1 },
            ValueAlternative::EntryStack { offset: -8 },
        ])
        .concrete();
        assert_eq!(partly, Concrete::Some(vec![1]));
        assert_eq!(partly.values(), [1]);
        for unknown in [AbstractValue::Unknown, AbstractValue::Expression { id: 3 }] {
            assert_eq!(unknown.concrete(), Concrete::Some(Vec::new()));
        }
    }

    #[test]
    fn branch_predicates_cover_equality_and_signed_boundaries() {
        // Eq, Ne, Lt, Ge, Ltu, Geu, in that order. Reversed operands
        // exercise both directions at zero, MIN, MAX and the sign boundary.
        for (left, right, expected) in [
            (0, 0, [true, false, false, true, false, true]),
            (u32::MAX, u32::MAX, [true, false, false, true, false, true]),
            (
                0x80000000,
                0x80000000,
                [true, false, false, true, false, true],
            ),
            (0, u32::MAX, [false, true, false, true, true, false]),
            (u32::MAX, 0, [false, true, true, false, false, true]),
            (
                0x7fffffff,
                0x80000000,
                [false, true, false, true, true, false],
            ),
            (
                0x80000000,
                0x7fffffff,
                [false, true, true, false, false, true],
            ),
            (
                0x80000000,
                u32::MAX,
                [false, true, true, false, true, false],
            ),
            (
                u32::MAX,
                0x80000000,
                [false, true, false, true, false, true],
            ),
            (0, 1, [false, true, true, false, true, false]),
            (1, 0, [false, true, false, true, false, true]),
        ] {
            for (test, expected) in [
                Comparison::Equal,
                Comparison::NotEqual,
                Comparison::Less,
                Comparison::GreaterOrEqual,
                Comparison::LessUnsigned,
                Comparison::GreaterOrEqualUnsigned,
            ]
            .into_iter()
            .zip(expected)
            {
                assert_eq!(
                    test.evaluate(left, right),
                    expected,
                    "{test:?} {left:#x} {right:#x}"
                );
            }
        }
    }

    /// Integer register `number`, as a test states it.
    fn x(number: u8) -> Reg {
        Reg::every()[usize::from(number)]
    }

    fn assert_registers(op: SemanticOp, inputs: &[u8], destination: Option<u8>) {
        assert_eq!(
            op.destination_register().map(Reg::number),
            destination,
            "{op:?}"
        );
        for register in 0..32 {
            assert_eq!(
                op.reads_register(x(register)),
                inputs.contains(&register),
                "{op:?}, x{register}"
            );
        }
    }

    #[test]
    fn register_queries_retain_explicit_operands_and_zero_destinations() {
        for dest in [0, 10, 31] {
            assert_registers(
                SemanticOp::Integer {
                    op: IntegerOp::Add,
                    dest: x(dest),
                    left: Operand::Register(x(0)),
                    right: Operand::Immediate(10),
                },
                &[0],
                Some(dest),
            );
            assert_registers(
                SemanticOp::Integer {
                    op: IntegerOp::Add,
                    dest: x(dest),
                    left: Operand::Register(x(11)),
                    right: Operand::Register(x(12)),
                },
                &[11, 12],
                Some(dest),
            );
            assert_registers(
                SemanticOp::Integer {
                    op: IntegerOp::Add,
                    dest: x(dest),
                    left: Operand::Immediate(11),
                    right: Operand::Register(x(12)),
                },
                &[12],
                Some(dest),
            );
            for op in [
                SemanticOp::Upper {
                    dest: x(dest),
                    value: 11,
                    pc_relative: false,
                },
                SemanticOp::Upper {
                    dest: x(dest),
                    value: 12,
                    pc_relative: true,
                },
                SemanticOp::Link { dest: x(dest) },
                SemanticOp::Opaque { dest: x(dest) },
            ] {
                assert_registers(op, &[], Some(dest));
            }
        }
        assert_registers(SemanticOp::None, &[], None);
        assert_registers(
            SemanticOp::Fence {
                fm: 0,
                predecessor: 15,
                successor: 15,
            },
            &[],
            None,
        );
    }

    #[test]
    fn memory_queries_cover_bases_sources_and_optional_integer_destinations() {
        for (kind, dest, source, inputs) in [
            (MemoryKind::Load, Some(10), None, &[11][..]),
            (MemoryKind::Store, None, Some(12), &[11, 12][..]),
            (MemoryKind::LoadReserved, Some(10), None, &[11][..]),
            (
                MemoryKind::StoreConditional,
                Some(10),
                Some(12),
                &[11, 12][..],
            ),
            (MemoryKind::Atomic, Some(10), Some(12), &[11, 12][..]),
            (MemoryKind::FloatLoad, None, None, &[11][..]),
            (MemoryKind::FloatStore, None, None, &[11][..]),
            (MemoryKind::Atomic, Some(0), Some(0), &[0, 11][..]),
        ] {
            assert_registers(
                SemanticOp::Memory {
                    kind,
                    base: x(11),
                    displacement: 10,
                    width: Width::Word,
                    dest: dest.map(x),
                    source: source.map(x),
                    swap: false,
                    signed: false,
                },
                inputs,
                dest,
            );
        }
        assert_registers(
            SemanticOp::Memory {
                kind: MemoryKind::Load,
                base: x(0),
                displacement: 12,
                width: Width::Word,
                dest: Some(x(10)),
                source: None,
                swap: false,
                signed: false,
            },
            &[0],
            Some(10),
        );
    }

    #[test]
    fn unsupported_may_read_any_register_without_describing_a_destination() {
        assert_eq!(SemanticOp::Unsupported.destination_register(), None);
        for register in 0..32 {
            assert!(
                SemanticOp::Unsupported.reads_register(x(register)),
                "x{register}"
            );
        }
    }

    #[test]
    fn a_record_writes_each_operation_by_its_name_as_before() {
        use oer_analysis_riscv_decode::ShiftAddScale;
        // The names records held before the shift-add took its scale.
        let names = r#"["add","sub","and","or","xor","shl","shr","sar","lt","ltu","mul","mulh","mulhsu","mulhu","div","divu","rem","remu","shift-add1","shift-add2","shift-add3","and-not","or-not","xor-not","min","minu","max","maxu","rotate-left","rotate-right","count-leading-zeros","count-trailing-zeros","pop-count","sign-extend-byte","sign-extend-half","or-combine-bytes","byte-reverse","bit-set","bit-clear","bit-invert","bit-extract"]"#;
        use IntegerOp::*;
        let every = vec![
            Add,
            Sub,
            And,
            Or,
            Xor,
            Shl,
            Shr,
            Sar,
            Lt,
            Ltu,
            Mul,
            Mulh,
            Mulhsu,
            Mulhu,
            Div,
            Divu,
            Rem,
            Remu,
            ShiftAdd(ShiftAddScale::One),
            ShiftAdd(ShiftAddScale::Two),
            ShiftAdd(ShiftAddScale::Three),
            AndNot,
            OrNot,
            XorNot,
            Min,
            Minu,
            Max,
            Maxu,
            RotateLeft,
            RotateRight,
            CountLeadingZeros,
            CountTrailingZeros,
            PopCount,
            SignExtendByte,
            SignExtendHalf,
            OrCombineBytes,
            ByteReverse,
            BitSet,
            BitClear,
            BitInvert,
            BitExtract,
        ];
        assert_eq!(serde_json::to_string(&every).unwrap(), names);
    }

    #[test]
    fn the_preserved_registers_are_the_callee_saved_and_the_unallocatable() {
        let abi = CallAbi::RiscvInteger;
        assert_eq!(
            abi.preserved()
                .into_iter()
                .map(Reg::number)
                .collect::<Vec<_>>(),
            [2, 3, 4, 8, 9, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27]
        );
        assert!(
            abi.callee_saved()
                .iter()
                .all(|register| !abi.unallocatable().contains(register))
        );
    }

    #[test]
    fn the_psabi_register_roles_partition_the_integer_registers() {
        let abi = CallAbi::RiscvInteger;
        let mut roles: Vec<u8> = abi
            .preserved()
            .into_iter()
            .chain(abi.clobbered())
            .map(Reg::number)
            .collect();
        roles.sort_unstable();
        assert_eq!(roles, (1..32).collect::<Vec<u8>>());
        let clobbered = abi.clobbered();
        for register in abi.arguments().into_iter().chain(abi.results()) {
            assert!(clobbered.contains(&register), "{register:?}");
        }
        assert_eq!(abi.results(), [abi.arguments()[0], abi.arguments()[1]]);
    }
}
