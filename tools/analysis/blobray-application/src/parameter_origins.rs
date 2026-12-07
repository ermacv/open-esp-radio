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
use oer_tools_analysis_blobray_domain::{ArgumentValue, LibraryFunction, UnknownCause};
use oer_tools_analysis_riscv_model::{Result, Work};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// One site of a chain: `caller` calls the chain's previous function at
/// `offset`, passing the value as its argument `argument`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Site {
    pub caller: LibraryFunction,
    pub offset: u64,
    pub kind: Kind,
    pub argument: u8,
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
    pub offset: u64,
    pub kind: Kind,
    /// `a0`..`a7` at the site; empty when the site has no register state.
    pub arguments: Vec<ArgumentValue>,
}

/// Every direct call and every taken address of one library analysis, by
/// the callee's name.
#[derive(Debug, Default)]
pub struct CallIndex {
    calls: BTreeMap<Vec<u8>, Vec<Edge>>,
    taken: BTreeMap<Vec<u8>, Vec<Taken>>,
}

impl CallIndex {
    pub fn call(&mut self, callee: Vec<u8>, edge: Edge) {
        self.calls.entry(callee).or_default().push(edge);
    }

    pub fn take(&mut self, function: Vec<u8>, taken: Taken) {
        self.taken.entry(function).or_default().push(taken);
    }
}

/// Every origin of parameter `parameter` (`a<parameter>`) of `function`.
pub fn origins(
    index: &CallIndex,
    function: &[u8],
    parameter: u8,
    c: &mut Work,
) -> Result<Vec<Origin>> {
    let mut walk = Walk {
        index,
        chain: Vec::new(),
        open: Vec::new(),
        origins: Vec::new(),
    };
    walk.expand(function, parameter, c)?;
    Ok(walk.origins)
}

struct Walk<'a> {
    index: &'a CallIndex,
    chain: Vec<Site>,
    /// The (function, parameter) pairs on the chain.
    open: Vec<(&'a [u8], u8)>,
    origins: Vec<Origin>,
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
                offset: edge.offset,
                kind: edge.kind,
                argument: parameter,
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

#[cfg(test)]
mod tests;
