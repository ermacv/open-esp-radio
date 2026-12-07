//! The caller's declarations of constant memory, checked against the stores
//! the analysis sees.
//!
//! A declaration is the caller's claim. A store the engine places into a
//! declared range refuses the declaration, naming the store; for a declared
//! word, a store of another value does, and a store of the declared value
//! agrees with it and is listed beside it. A store whose address the engine
//! does not know refuses nothing and proves nothing.
use oer_tools_analysis_blobray_domain::LibraryFunction;
use oer_tools_analysis_riscv_model::{
    AbstractValue, Declaration, Declared, Error, ErrorCode, FunctionRecord, MemoryKind, Result,
    ValueAlternative, Work,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// A store the analysis saw: its function and offset.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeenStore {
    pub function: LibraryFunction,
    pub offset: u64,
}

/// A declaration no store contradicts, with the stores that agree with it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checked {
    pub declaration: Declaration,
    pub agreeing: Vec<SeenStore>,
}

/// The stores seen so far, against each declaration.
#[derive(Debug)]
pub struct Checks<'d> {
    declarations: &'d [Declaration],
    agreeing: Vec<Vec<SeenStore>>,
    contradicting: Vec<(usize, SeenStore)>,
}

impl<'d> Checks<'d> {
    pub fn new(declarations: &'d [Declaration]) -> Self {
        Self {
            declarations,
            agreeing: vec![Vec::new(); declarations.len()],
            contradicting: Vec::new(),
        }
    }

    /// Check every store of `function`'s `records`.
    pub fn function(
        &mut self,
        function: &LibraryFunction,
        records: &[FunctionRecord],
        c: &mut Work,
    ) -> Result<()> {
        if self.declarations.is_empty() {
            return Ok(());
        }
        for record in records {
            c.checkpoint(1)?;
            let FunctionRecord::MemoryAccess {
                offset,
                access:
                    access @ (MemoryKind::Store
                    | MemoryKind::StoreConditional
                    | MemoryKind::Atomic
                    | MemoryKind::FloatStore),
                width,
                address,
                value,
                ..
            } = record
            else {
                continue;
            };
            let addresses = concrete(address);
            let stored = match (access, value) {
                (MemoryKind::Store, Some(value)) => single(value),
                _ => None,
            };
            for (index, declaration) in self.declarations.iter().enumerate() {
                for &at in &addresses {
                    c.checkpoint(1)?;
                    if !declaration
                        .declared
                        .touches(u64::from(at), u64::from(*width))
                    {
                        continue;
                    }
                    let seen = SeenStore {
                        function: function.clone(),
                        offset: *offset,
                    };
                    let agrees = matches!(
                        declaration.declared,
                        Declared::Word { address, value }
                            if address == at && *width == 4 && stored == Some(value)
                    );
                    if agrees {
                        if let Some(list) = self.agreeing.get_mut(index)
                            && !list.contains(&seen)
                        {
                            list.push(seen);
                        }
                    } else {
                        self.contradicting.push((index, seen));
                    }
                }
            }
        }
        Ok(())
    }

    /// Every declaration with its agreeing stores, or the refusal that names
    /// each declaration a seen store contradicts and each such store.
    pub fn finish(self) -> Result<Vec<Checked>> {
        if !self.contradicting.is_empty() {
            let mut named = Vec::new();
            for (index, store) in &self.contradicting {
                let source = self
                    .declarations
                    .get(*index)
                    .map_or("", |declaration| declaration.source.as_str());
                let function = store
                    .function
                    .name
                    .as_deref()
                    .map(String::from_utf8_lossy)
                    .unwrap_or_default();
                named.push(format!(
                    "`{source}` is contradicted by the store at {:#x} in {function}",
                    store.offset
                ));
            }
            named.dedup();
            return Err(Error::new(
                ErrorCode::Conflict,
                format!(
                    "a declaration the image's stores contradict: {}",
                    named.join("; ")
                ),
            ));
        }
        Ok(self
            .declarations
            .iter()
            .cloned()
            .zip(self.agreeing)
            .map(|(declaration, agreeing)| Checked {
                declaration,
                agreeing,
            })
            .collect())
    }
}

/// The declarations a function's analysis read, ascending.
pub fn read(records: &[FunctionRecord], c: &mut Work) -> Result<Vec<u32>> {
    let mut read = BTreeSet::new();
    for record in records {
        c.checkpoint(1)?;
        if let FunctionRecord::DeclaredRead { declaration, .. } = record {
            read.insert(*declaration);
        }
    }
    Ok(read.into_iter().collect())
}

/// The addresses a value may be, where the analysis knows each.
fn concrete(value: &AbstractValue) -> Vec<u32> {
    match value {
        AbstractValue::Constant { value } => vec![*value],
        AbstractValue::ImageAddress { address } => vec![*address],
        AbstractValue::Alternatives { values } => values
            .values()
            .iter()
            .filter_map(|value| match value {
                ValueAlternative::Constant { value } => Some(*value),
                ValueAlternative::ImageAddress { address } => Some(*address),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// The one value a stored value is, where the analysis knows it.
fn single(value: &AbstractValue) -> Option<u32> {
    match value {
        AbstractValue::Constant { value } => Some(*value),
        AbstractValue::ImageAddress { address } => Some(*address),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
