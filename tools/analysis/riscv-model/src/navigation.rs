//! Operation-local structural facts over one borrowed function record stream.
//! No target selection, pointer interpretation or completeness claims.
use crate::*;

/// Input contracts of the existing record consumers; never inferred from data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecordPolicy {
    /// IDs are 0..N in definition order, Integer/Load operands use earlier IDs,
    /// instruction/input/transfer offsets are unique, and references agree.
    Canonical,
    /// Any u32 ID and any record order. The last expression, reference or
    /// input definition wins. Forward references and cycles are not validated.
    Dictionary,
}

/// What a function's records observe, each at its position in the space
/// `S` of the function's file: an image's addresses for a linked image,
/// a section's for a relocatable object. The records' `u64` offsets are
/// their border; [`FunctionIndex::new`] makes them addresses.
pub struct MemoryObservation<'a, S> {
    pub record: u64,
    pub offset: Address<S>,
    pub access: MemoryKind,
    pub width: Width,
    pub address: &'a AbstractValue,
    pub value: Option<&'a AbstractValue>,
}

pub struct CallInputObservation<'a, S> {
    pub record: u64,
    pub offset: Address<S>,
    pub registers: &'a [AbstractValue],
}

pub struct TransferObservation<'a, S> {
    pub record: u64,
    pub offset: Address<S>,
    pub target: &'a AbstractValue,
    pub call: bool,
}

/// The only preparation of expression, reference and callsite lookup tables.
/// Positions borrow the original records; no values or names are cloned.
/// `S` is the space of the function's file: one index holds positions of
/// one space alone.
pub struct FunctionIndex<'a, S> {
    capture_id: Option<u64>,
    extent: Option<CodeRange>,
    records: &'a [FunctionRecord],
    expressions: Expressions<'a>,
    references: Vec<usize>,
    /// Each call input, transfer and memory access by its position, made
    /// from its record's offset once, and its record.
    inputs: Vec<(Address<S>, usize)>,
    transfers: Vec<(Address<S>, usize)>,
    accesses: Vec<(Address<S>, Width, usize)>,
}

/// A function's records and their expressions by id: the part of a
/// [`FunctionIndex`] that holds no position, whatever its space.
pub struct Expressions<'a> {
    records: &'a [FunctionRecord],
    policy: RecordPolicy,
    positions: Vec<usize>,
}

/// INVARIANT: canonical records are the research's own output, made in one
/// pass in offset and id order. Removed by a record buffer whose push takes
/// only the next id and the next offset.
fn invariant(s: &str) -> Error {
    Error::new(ErrorCode::Invariant, s)
}
fn expression(records: &[FunctionRecord], record: usize) -> (u32, &Expression) {
    match &records[record] {
        FunctionRecord::Expression { id, expression, .. } => (*id, expression),
        _ => unreachable!("expression index contains only expression positions"),
    }
}
fn reference(records: &[FunctionRecord], record: usize) -> &ReferenceTarget {
    match &records[record] {
        FunctionRecord::Reference { target, .. } => target,
        _ => unreachable!("reference index contains only reference positions"),
    }
}
fn call_input<S>(
    records: &[FunctionRecord],
    (at, record): (Address<S>, usize),
) -> CallInputObservation<'_, S> {
    match &records[record] {
        FunctionRecord::CallInputs { registers, .. } => CallInputObservation {
            record: record as u64,
            offset: at,
            registers,
        },
        _ => unreachable!("input index contains only call input positions"),
    }
}
fn transfer<S>(
    records: &[FunctionRecord],
    (at, record): (Address<S>, usize),
) -> TransferObservation<'_, S> {
    match &records[record] {
        FunctionRecord::Transfer { target, call, .. } => TransferObservation {
            record: record as u64,
            offset: at,
            target,
            call: *call,
        },
        _ => unreachable!("transfer index contains only transfer positions"),
    }
}
/// A record's access width as a type: one, two or four bytes; another
/// number breaks the RV32 profile the record declares.
fn access_width(bytes: u8) -> Result<Width> {
    match bytes {
        1 => Ok(Width::Byte),
        2 => Ok(Width::Half),
        4 => Ok(Width::Word),
        other => Err(Error::new(
            ErrorCode::Integrity,
            format!("a memory access of {other} bytes"),
        )),
    }
}

fn lookup_work(len: usize) -> u64 {
    len.max(1).ilog2() as u64 + 1
}

impl<'a, S> FunctionIndex<'a, S> {
    /// The index of `records`, whose offsets are positions in the space
    /// `S`: an offset past 32 bits breaks the RV32 profile and is refused
    /// as an integrity error.
    pub fn new(records: &'a [FunctionRecord], policy: RecordPolicy, c: &mut Work) -> Result<Self> {
        let mut out = Self {
            capture_id: None,
            extent: None,
            records,
            expressions: Expressions {
                records,
                policy,
                positions: Vec::new(),
            },
            references: Vec::new(),
            inputs: Vec::new(),
            transfers: Vec::new(),
            accesses: Vec::new(),
        };
        let mut instructions = Vec::new();
        // Each value and memory access, by its offset and its place among
        // them: an instruction's stand together, in its steps' order.
        let mut effects = Vec::new();
        for (record, r) in records.iter().enumerate() {
            c.checkpoint(1)?;
            if policy == RecordPolicy::Canonical
                && let FunctionRecord::Value { offset, .. }
                | FunctionRecord::MemoryAccess { offset, .. } = r
            {
                effects.push((*offset, effects.len(), record));
            }
            match r {
                FunctionRecord::ImageContext { capture_id, extent } => {
                    if out.capture_id.is_some() && policy == RecordPolicy::Canonical {
                        return Err(invariant("duplicate image context"));
                    }
                    out.capture_id = Some(*capture_id);
                    out.extent = Some(*extent);
                }
                FunctionRecord::Instruction { .. } if policy == RecordPolicy::Canonical => {
                    instructions.push(record)
                }
                FunctionRecord::Expression { id, expression, .. } => {
                    if policy == RecordPolicy::Canonical {
                        if *id as usize != out.expressions.positions.len() {
                            return Err(invariant("noncanonical navigation expression IDs"));
                        }
                        let earlier = |v: &AbstractValue| !matches!(v, AbstractValue::Expression { id: other } if other >= id);
                        if !match expression {
                            Expression::Integer { left, right, .. } => {
                                earlier(left) && earlier(right)
                            }
                            Expression::Load { address, .. } => earlier(address),
                            _ => true,
                        } {
                            return Err(invariant("forward or cyclic navigation expression"));
                        }
                    }
                    out.expressions.positions.push(record);
                }
                FunctionRecord::Reference { .. } => out.references.push(record),
                FunctionRecord::CallInputs { offset, .. } => out
                    .inputs
                    .push((Address::of_field("call input offset", *offset)?, record)),
                FunctionRecord::Transfer { offset, .. } => out
                    .transfers
                    .push((Address::of_field("transfer offset", *offset)?, record)),
                FunctionRecord::MemoryAccess { offset, width, .. } => out.accesses.push((
                    Address::of_field("memory access offset", *offset)?,
                    access_width(*width)?,
                    record,
                )),
                _ => (),
            }
        }
        c.checkpoint(records.len() as u64 * lookup_work(records.len()))?;
        if policy == RecordPolicy::Dictionary {
            out.expressions
                .positions
                .sort_unstable_by_key(|&r| (expression(records, r).0, r));
        }
        // The source position breaks ties without a stable sort's unadmitted
        // scratch. Taking the rightmost match preserves last-definition wins.
        out.references.sort_unstable_by(|&a, &b| {
            reference(records, a)
                .symbol
                .cmp(&reference(records, b).symbol)
                .then(a.cmp(&b))
        });
        out.inputs.sort_unstable();
        out.transfers.sort_unstable();
        let instruction_offset = |r: usize| match records[r] {
            FunctionRecord::Instruction { offset, .. } => offset,
            _ => unreachable!("instruction index contains only instruction positions"),
        };
        instructions.sort_unstable_by_key(|&r| (instruction_offset(r), r));
        effects.sort_unstable();
        if policy == RecordPolicy::Canonical {
            // An offset's effects are one run: next to each other among the
            // values and accesses, whatever order the offsets come in.
            for pair in effects.windows(2) {
                let ((offset, place, a), (next, after, b)) = (pair[0], pair[1]);
                if offset == next && place.checked_add(1) != Some(after) {
                    return Err(invariant(&format!(
                        "an instruction's effects are not together: offset={offset:#x}; \
                         record[{a}] and record[{b}] have other effects between them"
                    )));
                }
            }
            let conflict = |class: &str, offset: &dyn std::fmt::LowerHex, a: usize, b: usize| {
                invariant(&format!(
                    "duplicate or inconsistent navigation facts: class={class} offset={offset:#x}; \
                     first record[{a}]={:?}; second record[{b}]={:?}; function extent={:?}; position={:?}",
                    records[a],
                    records[b],
                    out.extent,
                    c.position()
                ))
            };
            for pair in instructions.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                if instruction_offset(a) == instruction_offset(b) {
                    return Err(conflict("instruction", &instruction_offset(a), a, b));
                }
            }
            for pair in out.inputs.windows(2) {
                let ((at, a), (next, b)) = (pair[0], pair[1]);
                if at == next {
                    return Err(conflict("call-inputs", &at, a, b));
                }
            }
            for pair in out.transfers.windows(2) {
                let ((at, a), (next, b)) = (pair[0], pair[1]);
                if at == next {
                    return Err(conflict("transfer", &at, a, b));
                }
            }
            for pair in out.references.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                let (left, right) = (reference(records, a), reference(records, b));
                if left.symbol == right.symbol && left != right {
                    let offset = match records[a] {
                        FunctionRecord::Reference { ref raw, .. } => raw.offset,
                        _ => unreachable!("reference index contains only reference positions"),
                    };
                    return Err(conflict("reference", &offset, a, b));
                }
            }
        }
        Ok(out)
    }

    /// Original order and positions, including records not indexed here.
    pub fn records(&self) -> &'a [FunctionRecord] {
        self.records
    }
    pub fn capture_id(&self) -> Option<u64> {
        self.capture_id
    }

    pub fn extent(&self) -> Option<CodeRange> {
        self.extent
    }

    /// The records and their expressions, without the positions.
    pub fn expressions(&self) -> &Expressions<'a> {
        &self.expressions
    }

    /// Borrow a saved expression by exact ID, charging before lookup.
    pub fn expression(&self, id: u32, c: &mut Work) -> Result<Option<&'a Expression>> {
        self.expressions.expression(id, c)
    }

    /// As [`Expressions::value_expression`].
    pub fn value_expression(&self, value: &AbstractValue) -> Option<&'a Expression> {
        self.expressions.value_expression(value)
    }

    pub fn reference(
        &self,
        symbol: &SymbolId,
        c: &mut Work,
    ) -> Result<Option<&'a ReferenceTarget>> {
        c.checkpoint(lookup_work(self.references.len()))?;
        let end = self
            .references
            .partition_point(|&r| &reference(self.records, r).symbol <= symbol);
        Ok(end.checked_sub(1).and_then(|i| {
            let target = reference(self.records, self.references[i]);
            (&target.symbol == symbol).then_some(target)
        }))
    }

    /// State at exactly this instruction offset. No nearest-site lookup or
    /// relocation adjustment: the consumer selects its transfer instruction.
    pub fn call_inputs(
        &self,
        at: Address<S>,
        c: &mut Work,
    ) -> Result<Option<CallInputObservation<'a, S>>> {
        c.checkpoint(lookup_work(self.inputs.len()))?;
        let end = self.inputs.partition_point(|&(position, _)| position <= at);
        Ok(end
            .checked_sub(1)
            .and_then(|i| self.inputs.get(i))
            .filter(|&&(position, _)| position == at)
            .map(|&input| call_input(self.records, input)))
    }

    /// Exact recorded transfer; its target is an observation, not a selected callee.
    pub fn transfer(
        &self,
        at: Address<S>,
        c: &mut Work,
    ) -> Result<Option<TransferObservation<'a, S>>> {
        c.checkpoint(lookup_work(self.transfers.len()))?;
        let end = self
            .transfers
            .partition_point(|&(position, _)| position <= at);
        Ok(end
            .checked_sub(1)
            .and_then(|i| self.transfers.get(i))
            .filter(|&&(position, _)| position == at)
            .map(|&value| transfer(self.records, value)))
    }

    pub fn accesses(
        &self,
        c: &mut Work,
        emit: &mut dyn FnMut(MemoryObservation<'a, S>, &mut Work) -> Result<()>,
    ) -> Result<()> {
        // One unit of work a record, charged up to each access before it
        // is emitted and for the records after the last: where the budget
        // ends, the same accesses are emitted as by a walk of every record.
        let mut charged = 0;
        for &(at, width, record) in &self.accesses {
            c.checkpoint(record.saturating_sub(charged) as u64 + 1)?;
            charged = record + 1;
            let Some(FunctionRecord::MemoryAccess {
                access,
                address,
                value,
                ..
            }) = self.records.get(record)
            else {
                continue;
            };
            emit(
                MemoryObservation {
                    record: record as u64,
                    offset: at,
                    access: *access,
                    width,
                    address,
                    value: value.as_ref(),
                },
                c,
            )?;
        }
        c.checkpoint(self.records.len().saturating_sub(charged) as u64)?;
        Ok(())
    }
}

impl<'a> Expressions<'a> {
    /// The expressions of no records.
    pub fn none() -> Self {
        Self {
            records: &[],
            policy: RecordPolicy::Canonical,
            positions: Vec::new(),
        }
    }

    /// Original order and positions, including records not indexed here.
    pub fn records(&self) -> &'a [FunctionRecord] {
        self.records
    }

    /// Borrow a saved expression by exact ID, charging before lookup.
    pub fn expression(&self, id: u32, c: &mut Work) -> Result<Option<&'a Expression>> {
        c.checkpoint(match self.policy {
            RecordPolicy::Canonical => 1,
            RecordPolicy::Dictionary => lookup_work(self.positions.len()),
        })?;
        Ok(self.get_expression(id))
    }

    fn get_expression(&self, id: u32) -> Option<&'a Expression> {
        let record = match self.policy {
            RecordPolicy::Canonical => *self.positions.get(id as usize)?,
            RecordPolicy::Dictionary => {
                let end = self
                    .positions
                    .partition_point(|&r| expression(self.records, r).0 <= id);
                *self.positions.get(end.checked_sub(1)?)?
            }
        };
        let (found, value) = expression(self.records, record);
        (found == id).then_some(value)
    }

    /// Borrow an expression during a consumer-metered traversal. Blobray's
    /// canonical graph evaluators charge their own steps and use this primitive
    /// for constant-time operand access and fixed-depth shape recognition.
    pub fn value_expression(&self, value: &AbstractValue) -> Option<&'a Expression> {
        if let AbstractValue::Expression { id } = value {
            self.get_expression(*id)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests;
