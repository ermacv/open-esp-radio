//! A device's address in a word of the frame, a call, and the address again:
//! known where the frame keeps the word to itself, and forgotten elsewhere.
use super::*;

/// The address in the word.
const DEVICE: u32 = 0x2010_0000;
/// The word: `WORD(sp)`.
const WORD: i32 = 8;

const A0: Reg = Reg::constant::<10>();
const A1: Reg = Reg::constant::<11>();
const A2: Reg = Reg::constant::<12>();
const A3: Reg = Reg::constant::<13>();
const A4: Reg = Reg::constant::<14>();
const A5: Reg = Reg::constant::<15>();

/// One instruction: what it does and where it goes.
type Line = (SemanticOp, InstructionFlow);

fn next(op: SemanticOp) -> Line {
    (op, InstructionFlow::Next)
}
fn add(dest: Reg, left: Reg, by: i32) -> Line {
    integer(IntegerOp::Add, dest, left, Operand::Immediate(by as u32))
}
fn integer(op: IntegerOp, dest: Reg, left: Reg, right: Operand) -> Line {
    next(SemanticOp::Integer {
        op,
        dest,
        left: Operand::Register(left),
        right,
    })
}
fn memory(kind: MemoryKind, width: Width, register: Reg, base: Reg, displacement: i32) -> Line {
    let load = kind == MemoryKind::Load;
    next(SemanticOp::Memory {
        kind,
        base,
        displacement,
        width,
        dest: load.then_some(register),
        source: (!load).then_some(register),
        swap: false,
        signed: false,
    })
}
fn load(dest: Reg, base: Reg, displacement: i32) -> Line {
    memory(MemoryKind::Load, Width::Word, dest, base, displacement)
}
fn store(source: Reg, base: Reg, displacement: i32) -> Line {
    memory(MemoryKind::Store, Width::Word, source, base, displacement)
}
fn call() -> Line {
    (
        SemanticOp::Link { dest: Reg::RA },
        InstructionFlow::Jump {
            displacement: 0x1000,
            link: true,
        },
    )
}

struct Lines(Vec<SemanticOp>);
impl FunctionDecoder for Lines {
    fn decode(&self, _: &[u8]) -> Option<DecodedOp> {
        unreachable!()
    }
    fn reference(
        &self,
        _: &FunctionRelocation,
        _: &[FunctionRelocation],
        _: u32,
        _: &mut Work,
    ) -> Result<NormalizedReference> {
        unreachable!()
    }
}
impl FunctionSemantics for Lines {
    fn lift(&self, bytes: &[u8]) -> Lifted {
        Lifted::one(self.0[usize::from(bytes[0])])
    }
    fn value_relocation(&self, _: &FunctionRelocation, _: SemanticOp) -> ValueRelocation {
        unreachable!()
    }
}

#[derive(Default)]
struct Accesses(Vec<AbstractValue>);
impl FunctionSink for Accesses {
    fn record(&mut self, record: &FunctionRecord, _: &mut Work) -> Result<()> {
        if let FunctionRecord::MemoryAccess { address, .. } = record {
            self.0.push(address.clone());
        }
        Ok(())
    }
}

/// The address of the last access of a function that lowers `sp` by 64,
/// stores the device's address in the word, does `between`, and loads
/// through the word's address again.
fn reached(between: &[Line], abi: Option<CallAbi>) -> AbstractValue {
    let mut lines = Vec::from([
        add(Reg::SP, Reg::SP, -64),
        next(SemanticOp::Upper {
            dest: A5,
            value: DEVICE,
            pc_relative: false,
        }),
        store(A5, Reg::SP, WORD),
    ]);
    lines.extend_from_slice(between);
    lines.extend([load(A4, Reg::SP, WORD), load(A3, A4, 0)]);
    let bytes: Vec<u8> = (0..lines.len())
        .flat_map(|line| [u8::try_from(line).unwrap(), 0])
        .collect();
    let nodes: Vec<Node> = lines
        .iter()
        .zip((0_u64..).step_by(2))
        .map(|(&(_, flow), offset)| Node {
            offset,
            decoded: DecodedOp {
                length: 2,
                text: String::new(),
                flow,
            },
            conflict: false,
        })
        .collect();
    let edges: Vec<Edge> = nodes
        .windows(2)
        .map(|pair| Edge {
            from: pair[0].offset,
            target: Some(pair[1].offset),
            relation: EdgeKind::Fallthrough,
            external: false,
        })
        .collect();
    let input = FunctionInput {
        traps: crate::TrapSemantics::Unknown,
        image: None,
        section: 1,
        extent: CodeRange {
            start: 0,
            length: bytes.len() as u64,
        },
        bytes: &bytes,
        relocations: &PreparedReferences::empty(),
        data_ranges: &[],
        jumps: &[],
        returns: &NoSummaries,
        call_behavior: &UnknownCallBehavior,
    };
    let mut accesses = Accesses::default();
    analyze_with(
        &input,
        &nodes,
        &edges,
        &Lines(lines.into_iter().map(|(op, _)| op).collect()),
        &mut Work::new(u64::MAX),
        &mut accesses,
        true,
        abi,
        false,
        false,
        &mut Vec::new(),
        true,
    )
    .unwrap();
    accesses.0.pop().expect("the last load's address")
}

fn kept(between: &[Line]) -> bool {
    reached(between, Some(CallAbi::RiscvInteger)) == (AbstractValue::Constant { value: DEVICE })
}

#[test]
fn a_word_below_every_address_the_function_makes_lives_through_a_call() {
    assert!(kept(&[call()]));
    // An object above the word is given away.
    assert!(kept(&[add(A0, Reg::SP, WORD + 4), call()]));
    assert!(kept(&[
        add(A0, Reg::SP, 32),
        call(),
        add(A1, A0, 4),
        call()
    ]));
    // A store through a pointer that may be any.
    assert!(kept(&[store(A1, A2, 0)]));
}

#[test]
fn without_the_calling_convention_the_word_is_forgotten() {
    assert_ne!(
        reached(&[call()], None),
        AbstractValue::Constant { value: DEVICE }
    );
    assert_ne!(
        reached(&[store(A1, A2, 0)], None),
        AbstractValue::Constant { value: DEVICE }
    );
}

#[test]
fn a_word_whose_address_is_given_away_is_forgotten() {
    assert!(!kept(&[add(A0, Reg::SP, WORD), call()]));
    // Its middle, too.
    assert!(!kept(&[add(A0, Reg::SP, WORD + 2), call()]));
    // Given away behind the call it is asked after.
    assert!(!kept(&[call(), add(A0, Reg::SP, WORD), call()]));
}

#[test]
fn a_word_above_an_object_given_away_is_forgotten() {
    assert!(!kept(&[add(A0, Reg::SP, WORD - 4), call()]));
}

#[test]
fn a_copy_of_sp_gives_the_whole_frame_away() {
    assert!(!kept(&[add(A0, Reg::SP, 0), call()]));
    // `sp` itself stored where another may read it.
    assert!(!kept(&[store(Reg::SP, A2, 0), call()]));
}

#[test]
fn an_address_made_by_arithmetic_is_an_address_given_away() {
    let register = Operand::Register(A1);
    assert!(!kept(&[
        integer(IntegerOp::Add, A0, Reg::SP, register),
        call()
    ]));
    assert!(!kept(&[
        integer(IntegerOp::Or, A0, Reg::SP, Operand::Immediate(8)),
        call()
    ]));
    // Down from an object that lies above the word.
    assert!(!kept(&[
        add(A0, Reg::SP, 32),
        add(A0, A0, WORD - 32),
        call()
    ]));
}

#[test]
fn a_frame_with_a_pointer_to_its_top_keeps_nothing() {
    let s0 = Reg::constant::<8>();
    // A table that begins at the word, by a number that is not known.
    assert!(!kept(&[
        add(s0, Reg::SP, 64),
        integer(IntegerOp::Add, A0, s0, Operand::Register(A1)),
        store(A2, A0, WORD - 64),
    ]));
}

#[test]
fn a_frame_that_moves_sp_itself_keeps_nothing() {
    // Room for a call's arguments, and back.
    assert!(!kept(&[
        call(),
        add(Reg::SP, Reg::SP, -16),
        call(),
        add(Reg::SP, Reg::SP, 16),
    ]));
    // The word written behind the first call, so that the call with the moved
    // `sp` alone decides.
    assert!(!kept(&[
        call(),
        next(SemanticOp::Upper {
            dest: A5,
            value: DEVICE,
            pc_relative: false,
        }),
        store(A5, Reg::SP, WORD),
        add(Reg::SP, Reg::SP, -16),
        call(),
        add(Reg::SP, Reg::SP, 16),
    ]));
    // A frame of a size that the code computes.
    let size = Operand::Register(A1);
    assert!(!kept(&[
        integer(IntegerOp::Sub, A0, Reg::SP, size),
        add(Reg::SP, A0, 0),
        call(),
        add(Reg::SP, Reg::SP, 0),
    ]));
}

#[test]
fn a_store_to_the_word_is_no_one_else_s_business() {
    assert!(!kept(&[store(A1, Reg::SP, WORD), call()]));
    assert!(!kept(&[
        memory(MemoryKind::Store, Width::Byte, A1, Reg::SP, WORD + 1),
        call(),
    ]));
    // One beside it leaves it.
    assert!(kept(&[store(A1, Reg::SP, WORD + 4), call()]));
}

#[test]
fn a_word_of_the_caller_s_frame_is_forgotten() {
    // The word at 64(sp) is the caller's: it is put there and asked back
    // through the function's own word.
    assert!(!kept(&[
        store(A5, Reg::SP, 64),
        store(A1, Reg::SP, WORD),
        call(),
        load(A5, Reg::SP, 64),
        store(A5, Reg::SP, WORD),
    ]));
}
