//! Concrete RV32 execution of one function: a machine that fetches from
//! typed memory segments, decodes with `oer-analysis-riscv-decode`
//! under the extensions its user gives it ([`Runs`]) and runs each
//! instruction as the unprivileged ISA defines it, over a [`Bus`] its user owns for every
//! address no segment holds and for the calls it takes.
//!
//! A run ends in one [`End`]: a return to the sentinel address, or a typed
//! [`Stop`] with its program counter. Nothing is guessed: a read nobody
//! owns, an instruction outside the set, a register the entry did not give
//! or a stack byte never written stops the run.
//!
//! The ISA: <https://docs.riscv.org/reference/isa/unpriv/>.
#![forbid(unsafe_code)]

mod atomic;
mod base;
mod float;
mod memory;
mod ready;
mod runs;
mod stack;
#[cfg(test)]
mod tests;

pub use base::Registers;
pub use float::FRM;
pub use memory::{Contents, Layout, Memory, Segment};
pub use oer_analysis_riscv_decode::{FReg, Reg, Register, Rounding};
pub use runs::{A, C, F, Implemented, M, Runs, Zba, Zbb, Zbs, Zcb, Zcmp, Zicsr, Zifencei};

use memory::Fault;
use oer_analysis_riscv_decode::{
    Access, AccessKind, Computation, Csr, CsrOp, Extend, Extension, Float, Flow, Input,
    Instruction, Length, LoadWidth, LongerThan32Bits, Memory as Accesses, Operand, Target,
    Trap as DecodedTrap, TrapReturn, Value, Width, decode, length,
};
use oer_portable_values_address_space::{Address, Image};
use oer_portable_values_bounded::bits::U8;
use ready::{Instructions, Ready};
use std::collections::BTreeMap;

/// Its value's bits: the low `bytes` of a word.
const fn mask(width: Width) -> u32 {
    match width {
        Width::Byte => 0xff,
        Width::Half => 0xffff,
        Width::Word => u32::MAX,
    }
}

/// What an access attempted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Attempt {
    Fetch,
    Load,
    Store,
}

/// The bus's answer to a load.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Loaded {
    /// The value, its low `width` bytes taken.
    Value(u32),
    /// The bus owns no such address.
    NotMine,
    /// The bus owns the address but makes no access of this width.
    Refused,
}

/// The bus's answer to a store.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stored {
    Done,
    /// The bus owns no such address.
    NotMine,
    /// The bus owns the address but makes no access of this width.
    Refused,
}

/// The bus's answer to a transfer of control.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Called {
    /// The code at the target runs, and the run stops before it
    /// ([`Stop::Before`]): its owner looks at it there and goes on.
    Paused,
    /// The bus ran the callee itself, its results in the registers: the
    /// run goes on at `ra`, as after the callee's return.
    Taken,
    /// The code at the target runs.
    NotTaken,
}

/// Whether a load to the bus repeats one that changed nothing.
///
/// A load is `Unchanged` when its instruction is reached again with the
/// same address and the same registers as at its previous arrival, but for
/// its own destination, and with no store (to the bus or to a segment) and
/// no call (a jump that links) between the two. Only the device's answer
/// can end such a loop. One reached again so, but with other registers or at
/// another address, is `Moved`: a counted loop, which moves its counter, and
/// the second turn of any loop whose first left a register otherwise than it
/// found it. Every other load is `Changed`, the first arrival among them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Repeat {
    Changed,
    Moved,
    Unchanged,
}

/// What the machine reaches outside its own memory: every address no
/// segment holds, and each transfer of control, which it may take.
pub trait Bus {
    /// A load of `width` at `address`, by the instruction at `pc`, and
    /// whether it repeats one that changed nothing.
    fn load(
        &mut self,
        address: Address<Image>,
        width: Width,
        pc: Address<Image>,
        repeat: Repeat,
    ) -> Loaded;
    /// A store of the low `width` bytes of `value` at `address`, by the
    /// instruction at `pc`.
    fn store(
        &mut self,
        address: Address<Image>,
        width: Width,
        value: u32,
        pc: Address<Image>,
    ) -> Stored;
    /// Whether memory lies at `address` and no device's register, so that a hart that makes misaligned accesses
    /// makes them there: a memory that a device reaches too.
    fn is_memory(&self, address: Address<Image>) -> bool {
        let _ = address;
        false
    }
    /// A jump or a call to `target`, its link already written: the bus
    /// takes it or leaves it to the code.
    fn call(&mut self, target: Address<Image>, registers: &mut Registers) -> Called;
    /// The control register `csr`, before the access of the instruction at
    /// `pc`; none where the bus has no such register.
    fn read_csr(&mut self, csr: u16, pc: Address<Image>) -> Option<u32> {
        let _ = (csr, pc);
        None
    }
    /// Give the control register `csr`, which was read just before, `value`.
    fn write_csr(&mut self, csr: u16, value: u32) {
        let _ = (csr, value);
    }
}

/// What a run tells of itself, for its counts: nothing of it changes the run.
pub trait Watch {
    /// The instruction at `pc`, of `length` octets, is about to run.
    fn runs(&mut self, pc: Address<Image>, length: u32);
    /// `octets` at `address` are read or written, the machine's memory and the
    /// bus's alike.
    fn touches(&mut self, attempt: Attempt, address: Address<Image>, octets: u32);
}

/// Nobody watches.
impl Watch for () {
    #[inline(always)]
    fn runs(&mut self, _: Address<Image>, _: u32) {}
    #[inline(always)]
    fn touches(&mut self, _: Attempt, _: Address<Image>, _: u32) {}
}

/// Why a run stopped before its return.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stop {
    /// Neither a segment nor the bus owns `address`.
    Unmapped {
        address: Address<Image>,
        attempt: Attempt,
    },
    /// An access not aligned to its width.
    Misaligned {
        address: Address<Image>,
        attempt: Attempt,
    },
    /// A store to code or to constants.
    ReadOnly { address: Address<Image> },
    /// A fetch from a segment that is not code.
    NotCode { address: Address<Image> },
    /// A parcel that is no instruction of the machine's [`Runs`]:
    /// reserved, illegal, of another extension or of RV64. The parcel's 16
    /// or 32 bits.
    Undecoded { parcel: u32 },
    /// An instruction whose meaning is a trap, which this machine has not.
    Trap(Trap),
    /// A return from a trap (`mret`, `sret`, `dret`): it ends a handler,
    /// and this machine models no privileged state to return to.
    TrapReturn(TrapReturn),
    /// `wfi`: a wait for an interrupt, which this machine has none of. It
    /// stops, rather than going on as if one came.
    Wfi,
    /// A read of a stack byte never written.
    UnwrittenStack { address: Address<Image> },
    /// A read of a register the entry did not give and no instruction set.
    UnsetRegister { register: u8 },
    /// A read of a float register the entry did not give and no instruction set.
    UnsetFloat { register: u8 },
    /// A float operation that this machine does not model.
    FloatOperation { mnemonic: &'static str },
    /// A float operation in a rounding mode that this machine does not model.
    Rounding { rounding: Rounding },
    /// A float operation whose mode `frm` holds none.
    ReservedRounding { frm: u32 },
    /// The bus owns the address but refused the access's width.
    BusRefused {
        address: Address<Image>,
        width: Width,
    },
    /// An atomic access at an address of the bus.
    AtomicOnBus { address: Address<Image> },
    /// The bus has no such control register.
    NoCsr { csr: u16 },
    /// The bus asked to stop where control was transferred to.
    Before,
    /// The step budget ran out.
    Budget,
}

/// The instructions of the base whose meaning is a trap.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Trap {
    /// `ecall`: a call to the execution environment.
    Ecall,
    /// `ebreak`: a call to the debugger.
    Ebreak,
}

/// How a run ended.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum End {
    /// Control reached the sentinel: the registers as they stood then and
    /// the instructions run.
    Returned {
        registers: Box<Registers>,
        steps: u64,
    },
    /// The run stopped at `pc`, after `steps` instructions.
    Stopped {
        pc: Address<Image>,
        stop: Stop,
        steps: u64,
    },
}

/// Where a run goes behind an instruction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Went {
    On,
    /// On, but the bus asked to stop there first.
    ToAPause,
}

/// A sentinel that a segment holds: a return there could not be told from
/// a jump.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SentinelHeld {
    pub sentinel: Address<Image>,
}

/// One machine: its memory, its registers and its program counter.
#[derive(Clone, Debug)]
pub struct Machine {
    memory: Memory,
    registers: Registers,
    pc: Address<Image>,
    sentinel: Address<Image>,
    /// The extensions it decodes and runs.
    runs: Runs,
    /// Each bus load's last arrival since the last store or call: its
    /// address and the registers but its destination.
    arrivals: BTreeMap<Address<Image>, (Address<Image>, Registers)>,
    /// The word that `lr.w` reserved.
    reserved: Option<Address<Image>>,
    /// What it has decoded of its code.
    instructions: Instructions,
}

impl Machine {
    /// A machine about to run the function at `entry` with the extensions
    /// of `runs`, which returns to `sentinel` (`ra`); every other register
    /// but `x0` is unset until its user sets it.
    ///
    /// # Errors
    ///
    /// A segment holds `sentinel`.
    pub fn new(
        memory: Memory,
        entry: Address<Image>,
        sentinel: Address<Image>,
        runs: Runs,
    ) -> Result<Self, SentinelHeld> {
        if memory.holds(sentinel) {
            return Err(SentinelHeld { sentinel });
        }
        let mut registers = Registers::new();
        registers.set(Reg::RA, sentinel.get());
        let instructions = Instructions::of(&memory);
        Ok(Self {
            memory,
            registers,
            pc: entry,
            sentinel,
            runs,
            arrivals: BTreeMap::new(),
            reserved: None,
            instructions,
        })
    }

    /// Where it stands: the instruction that runs next, or the one that
    /// stopped it.
    pub const fn pc(&self) -> Address<Image> {
        self.pc
    }

    /// Go on at `pc`: what an owner of the privileged state does for a trap,
    /// a return from one and a wait that ended.
    pub fn go_on_at(&mut self, pc: Address<Image>) {
        self.arrivals.clear();
        self.pc = pc;
    }

    /// The registers, for the entry's arguments.
    pub const fn registers_mut(&mut self) -> &mut Registers {
        &mut self.registers
    }

    /// The memory, as the run left it.
    pub const fn memory(&self) -> &Memory {
        &self.memory
    }

    /// Run until the sentinel, a stop or `budget` instructions.
    pub fn run(&mut self, bus: &mut impl Bus, budget: u64) -> End {
        self.run_watched(bus, &mut (), budget)
    }

    /// As [`Self::run`], told to `watch`.
    pub fn run_watched(&mut self, bus: &mut impl Bus, watch: &mut impl Watch, budget: u64) -> End {
        let mut steps = 0_u64;
        loop {
            if self.pc == self.sentinel {
                return End::Returned {
                    registers: Box::new(self.registers),
                    steps,
                };
            }
            if steps >= budget {
                return End::Stopped {
                    pc: self.pc,
                    stop: Stop::Budget,
                    steps,
                };
            }
            match self.step(bus, watch) {
                Ok(Went::On) => steps = steps.saturating_add(1),
                Ok(Went::ToAPause) => {
                    return End::Stopped {
                        pc: self.pc,
                        stop: Stop::Before,
                        steps: steps.saturating_add(1),
                    };
                }
                Err(stop) => {
                    return End::Stopped {
                        pc: self.pc,
                        stop,
                        steps,
                    };
                }
            }
        }
    }

    /// One instruction of the set, as the decoder describes it: its flow,
    /// its access and its computations, each computed by the one
    /// arithmetic of the integer operations. The program counter moves
    /// only when it completes.
    fn step(&mut self, bus: &mut impl Bus, watch: &mut impl Watch) -> Result<Went, Stop> {
        let pc = self.pc;
        let Ready {
            instruction,
            flow,
            memory,
            value,
            length,
            parcel,
        } = match self.instructions.get(pc) {
            Some(ready) => ready,
            None => self.fetch()?,
        };
        watch.runs(pc, length);
        // The next instruction's address is the machine's word, wrapping
        // at 2^32 as RV32's program counter does.
        let next = pc.get().wrapping_add(length);
        // `Runs` holds no extension without semantics here, so the decoder
        // gives no other.
        if let Some(Extension::Zcmt) = instruction.extension() {
            return Err(Stop::Undecoded { parcel });
        }
        if let Instruction::Wfi = instruction {
            return Err(Stop::Wfi);
        }
        // An instruction reads its sources before it writes. What loads computes nothing but the stack's pointer, which no
        // list of a stack form has, so the one reading beside a writing is that of a form with two computations, below.
        macro_rules! r {
            ($register:expr) => {
                self.registers.read($register)
            };
        }
        // A returning stack form loads its list first.
        let mut returns = None;
        match flow {
            // `unimp` is the encoding defined illegal: it ends as every
            // parcel outside the set ends.
            Flow::Trap(DecodedTrap::Illegal) => return Err(Stop::Undecoded { parcel }),
            Flow::Trap(DecodedTrap::EnvironmentCall) => return Err(Stop::Trap(Trap::Ecall)),
            Flow::Trap(DecodedTrap::Breakpoint) => return Err(Stop::Trap(Trap::Ebreak)),
            Flow::TrapReturn(trap_return) => return Err(Stop::TrapReturn(trap_return)),
            Flow::Jump { target, link } => {
                // The target is computed as a register value, wrapping as
                // RV32 does, and is an address where it is taken.
                let target = match target {
                    Target::Direct { offset } => pc.get().wrapping_add(offset.as_u32()),
                    Target::Indirect { base, offset } => {
                        r!(base)?.wrapping_add(offset.as_u32()) & !1
                    }
                };
                return self.transfer(
                    Address::new(target),
                    link.written().unwrap_or(Reg::ZERO),
                    next,
                    bus,
                );
            }
            Flow::Return { through } => {
                if memory == Accesses::None {
                    return self.transfer(Address::new(r!(through)? & !1), Reg::ZERO, next, bus);
                }
                returns = Some(through);
            }
            Flow::Branch {
                comparison,
                left,
                right,
                offset,
            } => {
                self.pc = Address::new(if comparison.evaluate(r!(left)?, r!(right)?) {
                    pc.get().wrapping_add(offset.as_u32())
                } else {
                    next
                });
                return Ok(Went::On);
            }
            Flow::Next => {}
        }
        match memory {
            Accesses::None => {}
            Accesses::Access(Access {
                base,
                displacement,
                kind,
            }) => {
                // The base register's word and the displacement, wrapping:
                // the access's address.
                let address = Address::new(r!(base)?.wrapping_add(displacement.cast_unsigned()));
                let (attempt, octets) = match kind {
                    AccessKind::Load { width, .. } => (Attempt::Load, width.width().bytes()),
                    AccessKind::LoadReserved { .. } => (Attempt::Load, 4),
                    AccessKind::Store { width, .. } => (Attempt::Store, width.bytes()),
                    AccessKind::StoreConditional { .. } | AccessKind::Atomic { .. } => {
                        (Attempt::Store, 4)
                    }
                };
                watch.touches(attempt, address, u32::from(octets));
                match kind {
                    AccessKind::Load {
                        into: into @ Register::Integer(dest),
                        width,
                    } => {
                        let value = self.load(address, width.width(), into, bus)?;
                        let value = match width {
                            LoadWidth::Byte(Extend::Sign) => base::extend(value, Width::Byte),
                            LoadWidth::Half(Extend::Sign) => base::extend(value, Width::Half),
                            LoadWidth::Byte(Extend::Zero)
                            | LoadWidth::Half(Extend::Zero)
                            | LoadWidth::Word => value,
                        };
                        self.registers.set(dest, value);
                    }
                    AccessKind::Store {
                        from: Register::Integer(src),
                        width,
                    } => {
                        let value = r!(src)?;
                        self.store(address, width, value, bus)?;
                    }
                    AccessKind::LoadReserved { into } => {
                        let value = self.load_reserved(address)?;
                        self.registers.set(into, value);
                    }
                    AccessKind::StoreConditional { from, result } => {
                        let failed = {
                            let value = r!(from)?;
                            self.store_conditional(address, value)?
                        };
                        self.registers.set(result, u32::from(failed));
                    }
                    AccessKind::Atomic { op, from, into } => {
                        let old = {
                            let with = r!(from)?;
                            self.atomic(address, op, with)?
                        };
                        self.registers.set(into, old);
                    }
                    AccessKind::Load {
                        into: into @ Register::Float(dest),
                        width,
                    } => {
                        let word = self.load(address, width.width(), into, bus)?;
                        self.registers.set_float(dest, word);
                    }
                    AccessKind::Store {
                        from: Register::Float(src),
                        width,
                    } => {
                        let value = self.registers.read_float(src)?;
                        self.store(address, width, value, bus)?;
                    }
                }
            }
            Accesses::Stack(access) => self.stack(access, bus, watch)?,
        }
        if let Instruction::Zicsr(access) = instruction {
            self.control(access, bus)?;
        }
        if let Instruction::F(Float::Operation {
            mnemonic,
            operands,
            rounding,
        }) = instruction
        {
            self.float(mnemonic, operands, rounding, bus)?;
        }
        // A fence has no computation: one hart, and its bus sees each
        // access in program order.
        let compute = |registers: &Registers, of: Computation| {
            let input = |input| match input {
                Input::Register(register) => registers.read(register),
                Input::Immediate(value) => Ok(value),
                Input::Pc => Ok(pc.get()),
            };
            Ok((of.dest, of.op.evaluate(input(of.left)?, input(of.right)?)))
        };
        match value {
            Value::None => {}
            Value::One(one) => {
                let (dest, value) = compute(&self.registers, one)?;
                self.registers.set(dest, value);
            }
            Value::Two(first, second) => {
                let first = compute(&self.registers, first)?;
                let second = compute(&self.registers, second)?;
                for (dest, value) in [first, second] {
                    self.registers.set(dest, value);
                }
            }
        }
        if let Some(through) = returns {
            let target = self.registers.read(through)? & !1;
            return self.transfer(Address::new(target), Reg::ZERO, next, bus);
        }
        self.pc = Address::new(next);
        Ok(Went::On)
    }

    /// An access of a control register, which the bus has.
    fn control(
        &mut self,
        Csr {
            op,
            dest,
            source,
            csr,
        }: Csr,
        bus: &mut impl Bus,
    ) -> Result<(), Stop> {
        let given = match source {
            Operand::Register(register) => self.registers.read(register)?,
            Operand::Immediate(value) => value,
        };
        let old = bus.read_csr(csr, self.pc).ok_or(Stop::NoCsr { csr })?;
        let access = Csr {
            op,
            dest,
            source,
            csr,
        };
        if access.writes_csr() {
            bus.write_csr(
                csr,
                match op {
                    CsrOp::Write => given,
                    CsrOp::Set => old | given,
                    CsrOp::Clear => old & !given,
                },
            );
        }
        self.registers.set(dest, old);
        Ok(())
    }

    /// The instruction at the program counter, which is kept as it is decoded.
    fn fetch(&mut self) -> Result<Ready, Stop> {
        let pc = self.pc;
        if !pc.get().is_multiple_of(2) {
            return Err(Stop::Misaligned {
                address: pc,
                attempt: Attempt::Fetch,
            });
        }
        let low = self.fetch_parcel(pc, Width::Half)?;
        let (parcel, width) = match length(U8::<8>::field_u32::<0>(low).get()) {
            Ok(Length::Bits16) => (low, Width::Half),
            Ok(Length::Bits32) => (self.fetch_parcel(pc, Width::Word)?, Width::Word),
            // Where a longer instruction ends is not the decoder's to guess:
            // its first parcel is what stops.
            Err(LongerThan32Bits) => return Err(Stop::Undecoded { parcel: low }),
        };
        // A half's parcel has its upper bytes zero, past the instruction:
        // `decode` reads only the length the low bits give.
        match decode(&parcel.to_le_bytes(), self.runs.extensions()) {
            Ok(decoded) => {
                let ready = Ready::new(decoded, u32::from(width.bytes()), parcel);
                self.instructions.put(pc, ready);
                Ok(ready)
            }
            Err(_) => Err(Stop::Undecoded { parcel }),
        }
    }

    fn fetch_parcel(&self, pc: Address<Image>, width: Width) -> Result<u32, Stop> {
        match self.memory.fetch(pc, width) {
            Some(Ok(parcel)) => Ok(parcel),
            Some(Err(Fault::NotCode)) => Err(Stop::NotCode { address: pc }),
            Some(Err(Fault::Unmapped(address))) => Err(Stop::Unmapped {
                address,
                attempt: Attempt::Fetch,
            }),
            Some(Err(Fault::ReadOnly | Fault::Unwritten(_))) | None => Err(Stop::Unmapped {
                address: pc,
                attempt: Attempt::Fetch,
            }),
        }
    }
}

/// `address` aligned to `width`, or the stop that names it.
fn aligned(address: Address<Image>, width: Width, attempt: Attempt) -> Result<(), Stop> {
    if address.get().is_multiple_of(u32::from(width.bytes())) {
        Ok(())
    } else {
        Err(Stop::Misaligned { address, attempt })
    }
}
