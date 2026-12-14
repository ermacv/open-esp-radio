//! The caller's declarations of constant memory, checked against the stores
//! the analysis sees.
//!
//! A declaration is the caller's claim, and it rests on what the stores
//! seen do not show. A store the engine places into a declared range
//! refuses the declaration, naming the store. A store into a declared word
//! has three outcomes:
//! - it agrees: the whole word, and every value it may be is the declared
//!   one; listed beside the declaration;
//! - it contradicts: part of the word, or another value the analysis knows
//!   it may be; refuses the declaration, naming the store;
//! - it is not checked: the whole word, of a value the analysis does not
//!   know; listed beside the declaration with the value as the analysis
//!   holds it, and refuses nothing.
//!
//! A store whose address the engine does not know refuses nothing and
//! proves nothing.
use crate::parameter_origins::{Term, term};
use oer_tools_analysis_blobray_domain::LibraryFunction;
use oer_tools_analysis_riscv_decode::Offset;
use oer_tools_analysis_riscv_model::{
    Concrete, Declaration, DeclarationIndex, Declared, Error, ErrorCode, FunctionIndex,
    FunctionRecord, MemoryKind, Result, Work,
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

/// A store of the whole declared word whose value the analysis does not
/// know: the value as the analysis holds it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct UncheckedStore {
    pub function: LibraryFunction,
    pub offset: u64,
    pub value: Term,
}

/// A declaration no store contradicts: the stores that agree with it, and
/// those it rests on unchecked.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Checked {
    pub declaration: Declaration,
    pub agreeing: Vec<SeenStore>,
    pub unchecked: Vec<UncheckedStore>,
}

/// What one store into a declaration comes to.
enum Outcome {
    Agrees,
    Contradicts,
    Unchecked,
}

/// The stores seen so far, against each declaration.
#[derive(Debug)]
pub struct Checks<'d> {
    declarations: &'d [Declaration],
    agreeing: Vec<Vec<SeenStore>>,
    unchecked: Vec<Vec<UncheckedStore>>,
    contradicting: Vec<(usize, SeenStore)>,
}

impl<'d> Checks<'d> {
    pub fn new(declarations: &'d [Declaration]) -> Self {
        Self {
            declarations,
            agreeing: vec![Vec::new(); declarations.len()],
            unchecked: vec![Vec::new(); declarations.len()],
            contradicting: Vec::new(),
        }
    }

    /// Check every store of `function`'s `records`, whose index is `facts`.
    pub fn function<S>(
        &mut self,
        function: &LibraryFunction,
        records: &[FunctionRecord],
        facts: &FunctionIndex<'_, S>,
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
            // An atomic's or a floating-point register's word is not a value
            // the analysis holds.
            let stored = match access {
                MemoryKind::Store | MemoryKind::StoreConditional => value.as_ref(),
                _ => None,
            };
            for (index, declaration) in self.declarations.iter().enumerate() {
                for &at in address.concrete().values() {
                    c.checkpoint(1)?;
                    if !declaration
                        .declared
                        .touches(u64::from(at), Offset::new(u32::from(*width)))
                    {
                        continue;
                    }
                    let outcome = match declaration.declared {
                        Declared::Bytes { .. } => Outcome::Contradicts,
                        Declared::Word { address, .. } if address != at || *width != 4 => {
                            Outcome::Contradicts
                        }
                        Declared::Word {
                            value: declared, ..
                        } => match stored.map(|stored| stored.concrete()) {
                            Some(Concrete::Every(values))
                                if values.iter().all(|&value| value == declared) =>
                            {
                                Outcome::Agrees
                            }
                            Some(Concrete::Every(_)) => Outcome::Contradicts,
                            Some(Concrete::Some(values))
                                if values.iter().any(|&value| value != declared) =>
                            {
                                Outcome::Contradicts
                            }
                            Some(Concrete::Some(_)) | None => Outcome::Unchecked,
                        },
                    };
                    let seen = SeenStore {
                        function: function.clone(),
                        offset: *offset,
                    };
                    match outcome {
                        Outcome::Agrees => {
                            if let Some(list) = self.agreeing.get_mut(index)
                                && !list.contains(&seen)
                            {
                                list.push(seen);
                            }
                        }
                        Outcome::Contradicts => self.contradicting.push((index, seen)),
                        Outcome::Unchecked => {
                            let value = match stored {
                                Some(stored) => term(stored, facts, c)?,
                                None => Term::Unknown,
                            };
                            if let Some(list) = self.unchecked.get_mut(index)
                                && !list.iter().any(|known| {
                                    known.function == seen.function && known.offset == seen.offset
                                })
                            {
                                list.push(UncheckedStore {
                                    function: seen.function,
                                    offset: seen.offset,
                                    value,
                                });
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Every declaration with its agreeing and its unchecked stores, or the
    /// refusal that names each declaration a seen store contradicts and each
    /// such store.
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
            .zip(self.unchecked)
            .map(|((declaration, agreeing), unchecked)| Checked {
                declaration,
                agreeing,
                unchecked,
            })
            .collect())
    }
}

/// The declarations a function's analysis read, ascending.
pub fn read(records: &[FunctionRecord], c: &mut Work) -> Result<Vec<DeclarationIndex>> {
    let mut read = BTreeSet::new();
    for record in records {
        c.checkpoint(1)?;
        if let FunctionRecord::DeclaredRead { declaration, .. } = record {
            read.insert(DeclarationIndex::new(*declaration));
        }
    }
    Ok(read.into_iter().collect())
}

#[cfg(test)]
mod tests;
