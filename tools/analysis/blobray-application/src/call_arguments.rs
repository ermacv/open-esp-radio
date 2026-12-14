//! The argument registers at every call site of named functions.
//!
//! Analog PHY-I2C, PBus and RFPLL registers are written through calls such as
//! `bus_write(block, host, register, value)`, which no memory access
//! records. The analysis keeps the register state before each opaque
//! transfer (`CallInputs`); this view reads `a0`..`a7` there.
//!
//! The values are may-values of one call site, without interprocedural
//! expansion: a value does not prove that the path reaching the call runs.
use crate::references::{self, Kind, Target, Targets};
use oer_tools_analysis_blobray_domain::{ArgumentValue, LibraryFunction, UnknownCause};
use oer_tools_analysis_riscv_decode::Address;
use oer_tools_analysis_riscv_model::{
    AbstractValue, Error, ErrorCode, Expression, FunctionIndex, Result, ValueAlternative, Work,
};
use serde::{Deserialize, Serialize};

/// The integer argument registers `a0`..`a7`, `x10`..`x17`.
const ARGUMENTS: std::ops::Range<usize> = 10..18;

/// One call or tail call of a named function.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallSite {
    /// The transfer instruction's offset, or its image address.
    pub offset: u64,
    #[serde(with = "oer_tools_analysis_riscv_model::symbol_name")]
    pub target: Vec<u8>,
    pub kind: Kind,
    pub destination: Option<Target>,
    pub alternatives: Option<usize>,
    /// `a0`..`a7` before the transfer; empty when the analysis kept no
    /// register state at this site.
    pub arguments: Vec<ArgumentValue>,
}

/// Arguments at the same relocation, exact-transfer and may-transfer sites
/// selected by `callers`. Input state always belongs to this transfer.
pub fn call_sites<S>(
    facts: &FunctionIndex<'_, S>,
    names: &[String],
    targets: &Targets,
    c: &mut Work,
) -> Result<Vec<CallSite>> {
    references::call_sites(
        facts.records(),
        references::Names::Listed(names),
        targets,
        c,
    )?
    .into_iter()
    .filter(|site| {
        site.kind != Kind::Relocation
            || matches!(
                site.relocation_kind,
                Some(
                    oer_tools_analysis_riscv_model::ReferenceKind::Call
                        | oer_tools_analysis_riscv_model::ReferenceKind::Branch
                )
            )
    })
    .map(|site| {
        Ok(CallSite {
            offset: site.site,
            target: site.target,
            kind: site.kind,
            destination: site.destination,
            alternatives: site.alternatives,
            arguments: arguments(facts, Address::of_field("call site", site.site)?, c)?,
        })
    })
    .collect()
}

pub(crate) fn arguments<S>(
    facts: &FunctionIndex<'_, S>,
    at: Address<S>,
    c: &mut Work,
) -> Result<Vec<ArgumentValue>> {
    let Some(input) = facts.call_inputs(at, c)? else {
        return Ok(Vec::new());
    };
    input
        .registers
        .get(ARGUMENTS)
        .unwrap_or_default()
        .iter()
        .map(|value| argument(value, facts, c))
        .collect()
}

fn argument<S>(
    value: &AbstractValue,
    facts: &FunctionIndex<'_, S>,
    c: &mut Work,
) -> Result<ArgumentValue> {
    c.checkpoint(1)?;
    let unknown = |cause| ArgumentValue::Unknown { cause };
    Ok(match value {
        AbstractValue::Unknown => unknown(UnknownCause::NoValue),
        AbstractValue::Expression { id } => match facts.expression(*id, c)? {
            Some(Expression::EntryRegister { register })
                if ARGUMENTS.contains(&usize::from(*register)) =>
            {
                ArgumentValue::EntryArgument {
                    index: register - 10,
                }
            }
            Some(Expression::EntryRegister { register }) => ArgumentValue::EntryRegister {
                register: *register,
            },
            Some(Expression::Load { .. }) => unknown(UnknownCause::Load),
            Some(Expression::CallResult { callsite, .. }) => unknown(UnknownCause::CallResult {
                callsite: *callsite,
            }),
            Some(Expression::Integer { .. }) => unknown(UnknownCause::Arithmetic),
            None => {
                return Err(Error::new(
                    ErrorCode::Integrity,
                    format!("an argument names expression {id}, which its function does not hold"),
                ));
            }
        },
        AbstractValue::Alternatives { values } => ArgumentValue::Alternatives {
            values: values
                .values()
                .iter()
                .map(|value| leaf(value, facts, c))
                .collect::<Result<_>>()?,
        },
        AbstractValue::Constant { value } => ArgumentValue::Constant { value: *value },
        AbstractValue::ImageAddress { address } => {
            ArgumentValue::ImageAddress { address: *address }
        }
        AbstractValue::Section { section, offset } => ArgumentValue::Section {
            section: *section,
            offset: *offset,
        },
        AbstractValue::Symbol { symbol, addend } => leaf(
            &ValueAlternative::Symbol {
                symbol: symbol.clone(),
                addend: *addend,
            },
            facts,
            c,
        )?,
        AbstractValue::EntryStack { offset } => ArgumentValue::EntryStack { offset: *offset },
    })
}

fn leaf<S>(
    value: &ValueAlternative,
    facts: &FunctionIndex<'_, S>,
    c: &mut Work,
) -> Result<ArgumentValue> {
    c.checkpoint(1)?;
    Ok(match value {
        ValueAlternative::Constant { value } => ArgumentValue::Constant { value: *value },
        ValueAlternative::ImageAddress { address } => {
            ArgumentValue::ImageAddress { address: *address }
        }
        ValueAlternative::Section { section, offset } => ArgumentValue::Section {
            section: *section,
            offset: *offset,
        },
        ValueAlternative::Symbol { symbol, addend } => ArgumentValue::Symbol {
            name: facts
                .reference(symbol, c)?
                .map(|target| target.name.clone())
                .unwrap_or_else(|| format!("symbol{}", symbol.index).into_bytes()),
            addend: *addend,
        },
        ValueAlternative::EntryStack { offset } => ArgumentValue::EntryStack { offset: *offset },
    })
}

#[cfg(test)]
mod tests;

/// One function with its call sites of the named functions.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallingFunction {
    pub function: LibraryFunction,
    pub sites: Vec<crate::call_arguments::CallSite>,
}
