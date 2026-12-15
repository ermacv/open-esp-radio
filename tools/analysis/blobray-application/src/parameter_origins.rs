//! Which constants reach parameter N of a function: at each direct call
//! site its argument N, and where that argument is the caller's own entry
//! parameter, the same question of the caller, to the end of every chain.
//!
//! The walk reads the call sites' register state (`CallInputs`) of one
//! library analysis, through [`crate::call_arguments::arguments`], and
//! the references the analysis proved. Its answer is every origin with
//! the chain of sites that carries it, or, where a chain stops, the site
//! and the cause. Nothing is dropped: a function whose address is taken
//! may be called from anywhere, which the answer says beside the origins
//! found through direct calls.
//!
//! Functions are joined by name: a call names its callee by its symbol
//! (an image's target, or an object's relocation), and a caller's own
//! parameter is followed to the callers of the caller's name. Two
//! functions of one name are one function to the walk.
use crate::references::{Kind, Stored};
use oer_portable_address_space::Offset;
use oer_tools_analysis_blobray_domain::{ArgumentValue, LibraryFunction, UnknownCause};
use oer_tools_analysis_riscv_decode::IntegerOp;
use oer_tools_analysis_riscv_model::{
    AbstractValue, Error, ErrorCode, Expression, FunctionIndex, FunctionRecord, MemoryKind, Result,
    ValueAlternative, Work,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// One site of a chain: `caller` calls the chain's previous function at
/// `offset`, passing the value as its argument `argument`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Site {
    pub caller: LibraryFunction,
    pub offset: u64,
    pub kind: Kind,
    pub argument: u8,
    /// The caller's declarations its analysis read (their indexes): the
    /// site, its target or its argument may rest on them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub declarations: Vec<u32>,
}

/// A value an origin ends in.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Leaf {
    Constant {
        value: u32,
    },
    ImageAddress {
        address: u32,
    },
    Symbol {
        #[serde(with = "oer_tools_analysis_riscv_model::symbol_name")]
        name: Vec<u8>,
        addend: i64,
    },
    Section {
        section: u32,
        offset: i64,
    },
}

/// A use of a function's address other than a direct call: the function
/// may be called through it from anywhere.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Taken {
    /// A relocation of an object that takes the address (not a call).
    Relocation {
        function: LibraryFunction,
        offset: u64,
    },
    /// A word of an image's data, or an address made in code.
    Stored { stored: Stored },
}

/// Why a chain stops short of a value.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Stop {
    /// The argument at the chain's last site is no leaf: the cause the
    /// analysis gives.
    Expression { cause: UnknownCause },
    /// The argument is an address on the caller's stack.
    EntryStack { offset: i64 },
    /// The argument is an entry register that is no argument register.
    EntryRegister { register: u8 },
    /// The site has no register state (a gap before it).
    NoRegisterState,
    /// The chain's last function has no name to follow its callers by.
    UnnamedCaller,
    /// The chain's last function is called by no direct call of the
    /// inputs: an entry point, or reached only from outside them.
    NoCaller,
    /// The chain's last function's address is taken: further callers
    /// may exist that no direct call shows.
    AddressTaken { references: Vec<Taken> },
    /// The (function, parameter) pair is already on the chain.
    Cycle,
}

/// One origin of the parameter: a value with the chain that carries it to
/// the function, or the stop with its chain.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Origin {
    Value { value: Leaf, chain: Vec<Site> },
    Unknown { chain: Vec<Site>, stop: Stop },
}

/// One direct call of a function, with its argument registers.
#[derive(Clone, Debug)]
pub struct Edge {
    pub caller: LibraryFunction,
    /// The call site's position from the start of its function's space:
    /// its section's offset in an object, its VMA in an image.
    pub offset: Offset,
    pub kind: Kind,
    /// `a0`..`a7` at the site; empty when the site has no register state.
    pub arguments: Vec<ArgumentValue>,
    /// The declarations the caller's analysis read.
    pub declarations: Vec<oer_tools_analysis_riscv_model::DeclarationIndex>,
}

/// The direct calls and taken addresses of one library analysis, by the
/// callee's name, for the names indexed so far, and every function that
/// defines each name.
#[derive(Debug, Default)]
pub struct CallIndex {
    calls: BTreeMap<Vec<u8>, Vec<Edge>>,
    taken: BTreeMap<Vec<u8>, Vec<Taken>>,
    definitions: BTreeMap<Vec<u8>, Vec<LibraryFunction>>,
    /// The names whose every call and taken address the index holds.
    indexed: BTreeSet<Vec<u8>>,
}

impl CallIndex {
    /// `function` defines its name: an analyzed or a blocked function.
    pub fn define(&mut self, function: &LibraryFunction) {
        if let Some(name) = &function.name {
            self.definitions
                .entry(name.clone())
                .or_default()
                .push(function.clone());
        }
    }

    pub fn call(&mut self, callee: Vec<u8>, edge: Edge) {
        self.calls.entry(callee).or_default().push(edge);
    }

    pub fn take(&mut self, function: Vec<u8>, taken: Taken) {
        self.taken.entry(function).or_default().push(taken);
    }

    /// The index now holds every call and taken address of `names`.
    pub fn indexed(&mut self, names: impl IntoIterator<Item = Vec<u8>>) {
        self.indexed.extend(names);
    }
}

/// A name the walk joined that more than one function defines: the walk
/// took them as one.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedName {
    #[serde(with = "oer_tools_analysis_riscv_model::symbol_name")]
    pub name: Vec<u8>,
    pub definitions: Vec<LibraryFunction>,
}

/// What the walk found: every origin, and every name it joined whose
/// functions are several.
#[derive(Clone, Debug)]
pub struct Walked {
    pub origins: Vec<Origin>,
    pub shared: Vec<SharedName>,
}

/// How far the walk came over the index it was given.
#[derive(Clone, Debug)]
pub enum Reach {
    /// It reached only indexed names: its answer.
    Walked(Walked),
    /// It reached these names, which the index does not hold yet.
    Needs(BTreeSet<Vec<u8>>),
}

/// Every origin of parameter `parameter` (`a<parameter>`) of `function`, or
/// every name the walk reached that `index` does not hold yet.
pub fn origins(index: &CallIndex, function: &[u8], parameter: u8, c: &mut Work) -> Result<Reach> {
    let mut walk = Walk {
        index,
        chain: Vec::new(),
        open: Vec::new(),
        origins: Vec::new(),
        joined: BTreeSet::new(),
        needs: BTreeSet::new(),
    };
    walk.expand(function, parameter, c)?;
    if !walk.needs.is_empty() {
        return Ok(Reach::Needs(walk.needs));
    }
    let shared = walk
        .joined
        .iter()
        .filter_map(|name| {
            let definitions = index.definitions.get(*name)?;
            (definitions.len() > 1).then(|| SharedName {
                name: name.to_vec(),
                definitions: definitions.clone(),
            })
        })
        .collect();
    Ok(Reach::Walked(Walked {
        origins: walk.origins,
        shared,
    }))
}

struct Walk<'a> {
    index: &'a CallIndex,
    chain: Vec<Site>,
    /// The (function, parameter) pairs on the chain.
    open: Vec<(&'a [u8], u8)>,
    origins: Vec<Origin>,
    /// Every name whose callers the walk looked up.
    joined: BTreeSet<&'a [u8]>,
    /// Every name the walk reached that the index does not hold.
    needs: BTreeSet<Vec<u8>>,
}

impl<'a> Walk<'a> {
    fn stop(&mut self, stop: Stop) {
        self.origins.push(Origin::Unknown {
            chain: self.chain.clone(),
            stop,
        });
    }

    fn expand(&mut self, function: &[u8], parameter: u8, c: &mut Work) -> Result<()> {
        c.checkpoint(1)?;
        if self
            .open
            .iter()
            .any(|&(open, index)| open == function && index == parameter)
        {
            self.stop(Stop::Cycle);
            return Ok(());
        }
        let index = self.index;
        if !index.indexed.contains(function) {
            self.needs.insert(function.to_vec());
            return Ok(());
        }
        if let Some((name, _)) = index.definitions.get_key_value(function) {
            self.joined.insert(name.as_slice());
        }
        let called = index.calls.get_key_value(function);
        let taken = index.taken.get(function);
        if called.is_none() && taken.is_none() {
            self.stop(Stop::NoCaller);
        }
        if let Some(references) = taken {
            self.stop(Stop::AddressTaken {
                references: references.clone(),
            });
        }
        // A function without direct callers opens no pair: its chains end
        // here.
        let Some((name, edges)) = called else {
            return Ok(());
        };
        self.open.push((name, parameter));
        for edge in edges {
            c.checkpoint(1)?;
            self.chain.push(Site {
                caller: edge.caller.clone(),
                offset: u64::from(edge.offset.get()),
                kind: edge.kind,
                argument: parameter,
                declarations: edge
                    .declarations
                    .iter()
                    .map(|declaration| declaration.get())
                    .collect(),
            });
            match edge.arguments.get(usize::from(parameter)) {
                None => self.stop(Stop::NoRegisterState),
                Some(value) => self.value(value, &edge.caller, c)?,
            }
            self.chain.pop();
        }
        self.open.pop();
        Ok(())
    }

    fn value(
        &mut self,
        value: &'a ArgumentValue,
        caller: &'a LibraryFunction,
        c: &mut Work,
    ) -> Result<()> {
        c.checkpoint(1)?;
        let leaf = match value {
            ArgumentValue::Constant { value } => Leaf::Constant { value: *value },
            ArgumentValue::ImageAddress { address } => Leaf::ImageAddress { address: *address },
            ArgumentValue::Symbol { name, addend } => Leaf::Symbol {
                name: name.clone(),
                addend: *addend,
            },
            ArgumentValue::Section { section, offset } => Leaf::Section {
                section: *section,
                offset: *offset,
            },
            ArgumentValue::Alternatives { values } => {
                for value in values {
                    self.value(value, caller, c)?;
                }
                return Ok(());
            }
            ArgumentValue::EntryArgument { index } => {
                match caller.name.as_deref() {
                    Some(name) => self.expand(name, *index, c)?,
                    None => self.stop(Stop::UnnamedCaller),
                }
                return Ok(());
            }
            ArgumentValue::EntryRegister { register } => {
                self.stop(Stop::EntryRegister {
                    register: *register,
                });
                return Ok(());
            }
            ArgumentValue::EntryStack { offset } => {
                self.stop(Stop::EntryStack { offset: *offset });
                return Ok(());
            }
            ArgumentValue::Unknown { cause } => {
                self.stop(Stop::Expression { cause: *cause });
                return Ok(());
            }
        };
        self.origins.push(Origin::Value {
            value: leaf,
            chain: self.chain.clone(),
        });
        Ok(())
    }
}

/// A store's address as the analysis holds it: a tree of the function's
/// expressions down to their leaves.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Term {
    Constant {
        value: u32,
    },
    ImageAddress {
        address: u32,
    },
    Symbol {
        #[serde(with = "oer_tools_analysis_riscv_model::symbol_name")]
        name: Vec<u8>,
        addend: i64,
    },
    Section {
        section: u32,
        offset: i64,
    },
    /// An address on the function's stack at its entry plus `offset`.
    EntryStack {
        offset: i64,
    },
    /// The function's own argument `a<index>` at its entry.
    EntryArgument {
        index: u8,
    },
    /// Another register's value at the function's entry.
    EntryRegister {
        register: u8,
    },
    /// The result register `register` of the call at `callsite`.
    CallResult {
        callsite: u64,
        register: u8,
    },
    /// A word loaded from `address`.
    Load {
        address: Box<Term>,
        width: u8,
        signed: bool,
    },
    Integer {
        op: IntegerOp,
        left: Box<Term>,
        right: Box<Term>,
    },
    /// One of a finite set.
    Alternatives {
        values: Vec<Term>,
    },
    /// No value held.
    Unknown,
}

/// A store of the function's own parameter: where it puts it.
#[derive(Clone, Debug, Serialize)]
pub struct Store {
    pub function: LibraryFunction,
    pub offset: u64,
    pub width: u8,
    pub address: Term,
}

/// Every store in `function`'s body whose value is its own parameter
/// `a<parameter>` at entry, with the address it writes. The analysis
/// records a store's value as its source register masked to the store's
/// width (`riscv-analysis` `values.rs`, the memory transfer), so the
/// parameter is stored where the value is exactly that mask of the entry
/// register, wherever the body kept it between entry and the store.
pub fn stores<S>(
    function: &LibraryFunction,
    facts: &FunctionIndex<'_, S>,
    parameter: u8,
    c: &mut Work,
) -> Result<Vec<Store>> {
    let mut found = Vec::new();
    for record in facts.records() {
        c.checkpoint(1)?;
        let FunctionRecord::MemoryAccess {
            offset,
            access: MemoryKind::Store,
            width,
            address,
            value: Some(AbstractValue::Expression { id }),
            ..
        } = record
        else {
            continue;
        };
        if !is_parameter(*id, *width, facts, parameter, c)? {
            continue;
        }
        found.push(Store {
            function: function.clone(),
            offset: *offset,
            width: *width,
            address: term(address, facts, c)?,
        });
    }
    Ok(found)
}

/// Whether expression `id`, a store's value of `width` bytes, is the entry
/// register of `a<parameter>` masked to that width.
fn is_parameter<S>(
    id: u32,
    width: u8,
    facts: &FunctionIndex<'_, S>,
    parameter: u8,
    c: &mut Work,
) -> Result<bool> {
    let stored = facts.expression(id, c)?.ok_or_else(|| missing(id))?;
    let Expression::Integer {
        op: IntegerOp::And,
        left: AbstractValue::Expression { id: source },
        right: AbstractValue::Constant { value: mask },
    } = stored
    else {
        return Ok(false);
    };
    let width_mask = match width {
        1 => 0xff,
        2 => 0xffff,
        _ => u32::MAX,
    };
    if *mask != width_mask {
        return Ok(false);
    }
    let source = facts
        .expression(*source, c)?
        .ok_or_else(|| missing(*source))?;
    Ok(*source
        == Expression::EntryRegister {
            register: parameter.saturating_add(10),
        })
}

fn missing(id: u32) -> Error {
    Error::new(
        ErrorCode::Integrity,
        format!("a value names expression {id}, which its function does not hold"),
    )
}

fn leaf<S>(value: &ValueAlternative, facts: &FunctionIndex<'_, S>, c: &mut Work) -> Result<Term> {
    c.checkpoint(1)?;
    Ok(match value {
        ValueAlternative::Constant { value } => Term::Constant { value: *value },
        ValueAlternative::ImageAddress { address } => Term::ImageAddress { address: *address },
        ValueAlternative::Section { section, offset } => Term::Section {
            section: *section,
            offset: *offset,
        },
        ValueAlternative::Symbol { symbol, addend } => Term::Symbol {
            name: facts
                .reference(symbol, c)?
                .map(|target| target.name.clone())
                .unwrap_or_else(|| format!("symbol{}", symbol.index).into_bytes()),
            addend: *addend,
        },
        ValueAlternative::EntryStack { offset } => Term::EntryStack { offset: *offset },
    })
}

/// `value` as a tree. The expressions are a DAG of earlier records, so the
/// tree is finite; each node is charged.
pub(crate) fn term<S>(
    value: &AbstractValue,
    facts: &FunctionIndex<'_, S>,
    c: &mut Work,
) -> Result<Term> {
    c.checkpoint(1)?;
    Ok(match value {
        AbstractValue::Unknown => Term::Unknown,
        AbstractValue::Constant { value } => Term::Constant { value: *value },
        AbstractValue::ImageAddress { address } => Term::ImageAddress { address: *address },
        AbstractValue::Section { section, offset } => Term::Section {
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
        AbstractValue::EntryStack { offset } => Term::EntryStack { offset: *offset },
        AbstractValue::Alternatives { values } => Term::Alternatives {
            values: values
                .values()
                .iter()
                .map(|value| leaf(value, facts, c))
                .collect::<Result<_>>()?,
        },
        AbstractValue::Expression { id } => {
            match facts.expression(*id, c)?.ok_or_else(|| missing(*id))? {
                Expression::EntryRegister { register } if (10..18).contains(register) => {
                    Term::EntryArgument {
                        index: register - 10,
                    }
                }
                Expression::EntryRegister { register } => Term::EntryRegister {
                    register: *register,
                },
                Expression::CallResult { callsite, register } => Term::CallResult {
                    callsite: *callsite,
                    register: *register,
                },
                Expression::Load {
                    address,
                    width,
                    signed,
                } => Term::Load {
                    address: Box::new(term(address, facts, c)?),
                    width: *width,
                    signed: *signed,
                },
                Expression::Integer { op, left, right } => Term::Integer {
                    op: *op,
                    left: Box::new(term(left, facts, c)?),
                    right: Box::new(term(right, facts, c)?),
                },
            }
        }
    })
}

#[cfg(test)]
mod tests;
