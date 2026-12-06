//! Reaching definitions of indirect targets over the complete local graph.
//! A join keeps every producer, and an unknown incoming value loses the
//! proof. Register copies are followed; calls obey the integer psABI.
use crate::{
    Function, Load, Transfer, TransferKind,
    image::{self, Observation},
};
use oer_tools_analysis_riscv_lift::RiscvDecoder;
use oer_tools_analysis_riscv_model::*;
use oer_tools_analysis_riscv_program::facts::ImageFacts;
use std::collections::{BTreeMap, BTreeSet};

/// An earlier register value equal to a callback load's address base.
/// Each witness dominates the load along the complete local graph. This is
/// value identity, never equality of sets of possible producers or values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RegisterWitness {
    pub site: u32,
    pub register: u8,
}

/// Why backward transport of a load base stopped. Witnesses before this
/// boundary remain useful; no fact is asserted across the boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BaseBarrier {
    Entry,
    IncomingPaths,
    Definition,
    MemoryWrite,
    Call,
    Unsupported,
    Cycle,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LoadBase {
    pub witnesses: Vec<RegisterWitness>,
    pub barrier: (u32, BaseBarrier),
}

/// Keep the single-predecessor suffix of each proven target load's base.
/// CFG edges come from the common analyzer and instruction operations from
/// its shared semantic decoder. Joins and unclosed graphs remain barriers.
/// Memory contents are never forwarded, and a write or call stops transport
/// even when the register itself survives it.
pub(crate) fn bases(
    image: &ImageFacts<'_>,
    function: &Function,
    loads: &BTreeMap<u32, Vec<Load>>,
    observation: &Observation,
    control: &mut Work,
) -> Result<BTreeMap<u32, LoadBase>> {
    let mut out = BTreeMap::new();
    if !observation.closed_graph() {
        return Ok(out);
    }
    let code = image::function_bytes(image.file(), function)?;
    for load in loads.values().flatten() {
        control.checkpoint(1)?;
        if out.contains_key(&load.site) {
            continue;
        }
        let mut witnesses = Vec::new();
        let mut seen = BTreeSet::new();
        let (mut pc, mut register) = (load.site, load.base);
        let barrier = loop {
            control.checkpoint(1)?;
            if pc == function.address {
                break (pc, BaseBarrier::Entry);
            }
            if !seen.insert((pc, register)) {
                break (pc, BaseBarrier::Cycle);
            }
            let Some(incoming) = observation.predecessors.get(&pc) else {
                break (pc, BaseBarrier::IncomingPaths);
            };
            let [from] = incoming.as_slice() else {
                break (pc, BaseBarrier::IncomingPaths);
            };
            let Some(bytes) = code.get(from.wrapping_sub(function.address) as usize..) else {
                break (*from, BaseBarrier::Unsupported);
            };
            let Some(decoded) = RiscvDecoder.decode(bytes) else {
                break (*from, BaseBarrier::Unsupported);
            };
            if matches!(
                decoded.flow,
                InstructionFlow::Jump { link: true, .. }
                    | InstructionFlow::Indirect { link: true, .. }
            ) {
                break (*from, BaseBarrier::Call);
            }
            let op = RiscvDecoder.lift(bytes).operation();
            if op == SemanticOp::Unsupported {
                break (*from, BaseBarrier::Unsupported);
            }
            if let SemanticOp::Memory { kind, .. } = op
                && !matches!(
                    kind,
                    MemoryKind::Load | MemoryKind::LoadReserved | MemoryKind::FloatLoad
                )
            {
                break (*from, BaseBarrier::MemoryWrite);
            }
            // The decoder reports syntactic destinations, including x0.
            // Writes to x0 are discarded, so they never define its value.
            if register != 0 && op.destination_register() == Some(register) {
                // A move supplies value identity. Other definitions, loads
                // included, need a separate provenance mechanism.
                match op {
                    SemanticOp::Integer {
                        op: IntegerOp::Add,
                        left: Operand::Register(source),
                        right: Operand::Immediate(0),
                        ..
                    }
                    | SemanticOp::Integer {
                        op: IntegerOp::Add,
                        left: Operand::Register(source),
                        right: Operand::Register(0),
                        ..
                    }
                    | SemanticOp::Integer {
                        op: IntegerOp::Add,
                        left: Operand::Register(0),
                        right: Operand::Register(source),
                        ..
                    } if source != 0 => register = source,
                    _ => break (*from, BaseBarrier::Definition),
                }
            }
            pc = *from;
            witnesses.push(RegisterWitness { site: pc, register });
        };
        out.insert(load.site, LoadBase { witnesses, barrier });
    }
    Ok(out)
}

/// Conditional loads stay separate so consumers must explicitly opt in to
/// the proof obligation that every eventual target is outside the function.
#[derive(Default)]
pub(crate) struct TargetLoads {
    pub closed: BTreeMap<u32, Vec<Load>>,
    pub open_exit: BTreeMap<u32, Vec<Load>>,
}

pub(crate) fn loads(
    image: &ImageFacts<'_>,
    function: &Function,
    transfers: &[Transfer],
    observation: &Observation,
    control: &mut Work,
) -> Result<TargetLoads> {
    let mut out = TargetLoads::default();
    let code = image::function_bytes(image.file(), function)?;
    let bytes = |pc: u32| code.get(pc.wrapping_sub(function.address) as usize..);
    for transfer in transfers
        .iter()
        .filter(|transfer| transfer.target.is_none())
    {
        control.checkpoint(1)?;
        let open_exit = !observation.closed_graph();
        if open_exit
            && !(transfer.kind == TransferKind::Tail && observation.closed_except(transfer.site))
        {
            continue;
        }
        let Some(call_bytes) = bytes(transfer.site) else {
            continue;
        };
        let Some(decoded) = RiscvDecoder.decode(call_bytes) else {
            continue;
        };
        let Some((register, 0, _)) = decoded.flow.through_register() else {
            continue;
        };
        let mut pending = Vec::new();
        let mut seen = BTreeSet::new();
        let mut producers = BTreeMap::new();
        pending.push((transfer.site, register));
        let mut known = true;
        while let Some((pc, register)) = pending.pop() {
            control.checkpoint(1)?;
            if !seen.insert((pc, register)) {
                continue;
            }
            if pc == function.address {
                known = false;
                break;
            }
            let Some(incoming) = observation
                .predecessors
                .get(&pc)
                .filter(|incoming| !incoming.is_empty())
            else {
                known = false;
                break;
            };
            for &from in incoming {
                control.checkpoint(1)?;
                let Some(bytes) = bytes(from) else {
                    known = false;
                    break;
                };
                let Some(decoded) = RiscvDecoder.decode(bytes) else {
                    known = false;
                    break;
                };
                let op = RiscvDecoder.lift(bytes).operation();
                if matches!(
                    decoded.flow,
                    InstructionFlow::Jump { link: true, .. }
                        | InstructionFlow::Indirect { link: true, .. }
                ) && CallAbi::RiscvInteger.clobbered().contains(&register)
                {
                    known = false;
                    break;
                }
                // No described destination is not proof of preservation:
                // unsupported operations can have unknown writes.
                if op == SemanticOp::Unsupported {
                    known = false;
                    break;
                }
                if op.destination_register() == Some(register) {
                    match op {
                        SemanticOp::Memory {
                            kind: MemoryKind::Load,
                            width: 4,
                            base,
                            displacement,
                            ..
                        } => {
                            producers.insert(
                                from,
                                Load {
                                    site: from,
                                    exclusive_producer: incoming.as_slice() == [from],
                                    base,
                                    offset: displacement,
                                    address: None,
                                },
                            );
                        }
                        SemanticOp::Integer {
                            op: IntegerOp::Add,
                            left: Operand::Register(source),
                            right: Operand::Immediate(0),
                            ..
                        } => {
                            pending.push((from, source));
                        }
                        _ => {
                            known = false;
                            break;
                        }
                    }
                } else {
                    pending.push((from, register));
                }
            }
            if !known {
                break;
            }
        }
        if known && !producers.is_empty() {
            let mut result = Vec::new();
            for producer in producers.into_values() {
                result.push(producer);
            }
            let loads = if open_exit {
                &mut out.open_exit
            } else {
                &mut out.closed
            };
            loads.insert(transfer.site, result);
        }
    }
    Ok(out)
}
