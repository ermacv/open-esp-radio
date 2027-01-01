//! The instructions that a machine has decoded: each once, with all that the machine asks of it at every run of it. What is
//! written over one has it decoded anew.

use crate::memory::{Contents, Memory};
use oer_analysis_riscv_decode::{Decoded, Flow, Instruction, Memory as Accesses, Value};
use oer_portable_values_address_space::{Address, Image};

/// An instruction with what the decoder says of it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Ready {
    pub(crate) instruction: Instruction,
    pub(crate) flow: Flow,
    pub(crate) memory: Accesses,
    pub(crate) value: Value,
    /// Its octets, and the 16 or 32 bits that it is.
    pub(crate) length: u32,
    pub(crate) parcel: u32,
}

impl Ready {
    pub(crate) fn new(decoded: Decoded, length: u32, parcel: u32) -> Self {
        let instruction = decoded.instruction();
        Self {
            instruction,
            flow: instruction.flow(),
            memory: instruction.memory(),
            value: instruction.value(),
            length,
            parcel,
        }
    }
}

/// Of the longest instruction that is decoded.
const LONGEST: u32 = 4;

/// The places of one segment of code, one for each halfword.
#[derive(Clone, Debug)]
struct Code {
    base: u32,
    octets: u32,
    /// One more than the place among [`Instructions::decoded`]; nought where none is.
    at: Vec<u32>,
}

/// The instructions decoded so far.
#[derive(Clone, Debug)]
pub(crate) struct Instructions {
    code: Vec<Code>,
    decoded: Vec<Ready>,
}

impl Instructions {
    /// None yet of `memory`'s code.
    pub(crate) fn of(memory: &Memory) -> Self {
        let code = memory
            .segments()
            .iter()
            .filter_map(|segment| match segment.contents() {
                Contents::Code(bytes) | Contents::Image(bytes) => Some(Code {
                    base: segment.base().get(),
                    octets: u32::try_from(bytes.len()).unwrap_or(u32::MAX),
                    at: vec![0; bytes.len().div_ceil(2)],
                }),
                Contents::ReadOnly(_) | Contents::Data(_) | Contents::Stack(_) => None,
            })
            .collect();
        Self {
            code,
            decoded: Vec::new(),
        }
    }

    /// The place of `pc`, if it lies in code on an even address of its segment.
    fn place(&mut self, pc: u32) -> Option<&mut u32> {
        self.code.iter_mut().find_map(|code| {
            let offset = pc.checked_sub(code.base).filter(|at| *at < code.octets)?;
            if offset & 1 != 0 {
                return None;
            }
            code.at.get_mut(usize::try_from(offset / 2).ok()?)
        })
    }

    /// The instruction at `pc`, if it was decoded.
    #[inline]
    pub(crate) fn get(&self, pc: Address<Image>) -> Option<Ready> {
        for code in &self.code {
            let Some(offset) = pc.get().checked_sub(code.base) else {
                continue;
            };
            if offset < code.octets {
                if offset & 1 != 0 {
                    return None;
                }
                let at = code.at.get(usize::try_from(offset / 2).ok()?)?;
                let at = usize::try_from(at.checked_sub(1)?).ok()?;
                return self.decoded.get(at).copied();
            }
        }
        None
    }

    /// `ready` is the instruction at `pc`.
    pub(crate) fn put(&mut self, pc: Address<Image>, ready: Ready) {
        let Ok(next) = u32::try_from(self.decoded.len()) else {
            return;
        };
        if let Some(place) = self.place(pc.get()) {
            *place = next.saturating_add(1);
            self.decoded.push(ready);
        }
    }

    /// `octets` were written at `address`: every instruction that has one of them is decoded anew.
    #[inline]
    pub(crate) fn written(&mut self, address: Address<Image>, octets: u32) {
        let first = address.get();
        let last = first.saturating_add(octets.saturating_sub(1));
        for code in &mut self.code {
            let end = code.base.saturating_add(code.octets);
            if last < code.base || first >= end {
                continue;
            }
            // The first instruction that may reach into what was written begins so many octets before it.
            let from = first.saturating_sub(code.base).saturating_sub(LONGEST - 1) / 2;
            let to = last.saturating_sub(code.base) / 2;
            for at in from..=to {
                if let Some(place) = usize::try_from(at).ok().and_then(|at| code.at.get_mut(at)) {
                    *place = 0;
                }
            }
        }
    }
}
