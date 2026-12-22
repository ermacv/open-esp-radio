//! The accelerators' one owner: each command's calculation, timed.

use core::sync::atomic::{AtomicU32, Ordering};

use oer_hil_services_ecc_facts::{
    self as service, By, Calculate, Calculated, Chain, Chained, Clocks, Cut, Delivered, Encrypt,
    Encrypted, End, Found, MOST_MICROS, Next, Number, Operands, Start, Then, WasCut, Work,
};
use oer_ip_espressif_ecc_block::{
    Accelerator, Calculation, Memory, ModBase, SecurityMode, VerificationResult, WorkMode,
    registers::Interrupt,
};
use oer_portable_riscv::interrupt_free;
use oer_portable_settle::SettleCounter as _;
use oer_soc_espressif_esp32s31_hal::peripherals::aes::{
    AesInterrupt, AesParts, AesRegisters, AesState, KeyWords, Registers as _,
};
use oer_soc_espressif_esp32s31_hal::peripherals::crypto_clocks::{CryptoClocks, Reference240};
use oer_soc_espressif_esp32s31_hal::peripherals::ecc::{EccParts, EccPlacement};
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;
use oer_soc_espressif_family_platform_interrupt_table::Silent;

use crate::clocks::{self, Group};

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// The runs of the accelerator's handler since the task last took them.
    static RUNS: AtomicU32 = AtomicU32::new(0), in critical_data "ecc_facts";
}

/// The accelerator's handler: it clears the status and counts itself.
pub(crate) fn interrupt(part: &mut Interrupt<EccPlacement>) {
    part.trigger_int_clr_calc_done_int_clr();
    RUNS.fetch_add(1, Ordering::SeqCst);
}

/// The micros a stale or a late interrupt is waited for.
const DRAIN_MICROS: u32 = 100;
/// The micros an AES block is polled for.
const BLOCK_MICROS: u32 = 100;

/// Both accelerators, their clocks and the time.
pub(crate) struct Bench {
    ecc: Accelerator<EccPlacement>,
    fuses: Fuses,
    group: Group,
    cycles: CycleCounter,
    per_micro: u32,
    before: Clocks,
}

/// What the eFuse says of the accelerator, read once.
#[derive(Clone, Copy)]
struct Fuses {
    constant_time: bool,
    level: u8,
}

/// What of the crypto group the root gives.
pub(crate) struct Crypto {
    pub(crate) ecc: EccParts,
    pub(crate) aes: AesParts,
    pub(crate) silent: Silent<AesInterrupt>,
    pub(crate) clocks: CryptoClocks,
    pub(crate) reference: Reference240,
}

impl Bench {
    /// Read the words before anything of the image wrote them, then switch
    /// the accelerator on: the clocks, its memories' power, its gate and its
    /// reset.
    pub(crate) fn new(
        crypto: Crypto,
        cycles: CycleCounter,
        per_micro: u32,
    ) -> (Self, Interrupt<EccPlacement>) {
        let EccParts {
            accelerator,
            interrupt,
            mut memories,
            surroundings,
        } = crypto.ecc;
        let before = clocks::read(&crypto.clocks, &crypto.reference, &surroundings, &memories);
        let fuses = surroundings.fuses.read_rd_repeat_data2();
        let mut group = Group::new(crypto.clocks, crypto.reference, crypto.aes, crypto.silent);
        memories.power_up();
        group.run_ecc_from_reset();
        (
            Self {
                ecc: accelerator,
                fuses: Fuses {
                    constant_time: fuses.ecc_force_const_time(),
                    level: fuses.sec_dpa_level().get().to_le_bytes()[0],
                },
                group,
                cycles,
                per_micro,
                before,
            },
            interrupt,
        )
    }

    pub(crate) const fn found(&self) -> Found {
        Found {
            before: self.before,
            fused_constant_time: self.fuses.constant_time,
            fused_level: self.fuses.level,
            cycles_a_micro: self.per_micro,
        }
    }

    /// Whether `micros` have gone since `start`.
    fn gone(&self, start: u32, micros: u32) -> bool {
        self.cycles.sample().wrapping_sub(start) >= self.per_micro.saturating_mul(micros)
    }

    fn wait(&self, micros: u32) {
        let start = self.cycles.sample();
        while !self.gone(start, micros) {}
    }

    /// Everything of `request` in its place but the start.
    fn set_up(&mut self, request: &Calculate) {
        self.group.select(request.source);
        self.ecc.hold();
        self.ecc.erase();
        self.load(&request.operands);
        self.ecc.configure(calculation(request.work));
    }

    fn load(&mut self, operands: &Operands) {
        for (memory, number) in [
            (Memory::K, &operands.k),
            (Memory::Px, &operands.px),
            (Memory::Py, &operands.py),
            (Memory::Qx, &operands.qx),
            (Memory::Qy, &operands.qy),
            (Memory::Qz, &operands.qz),
        ] {
            self.ecc.load(memory, number);
        }
    }

    fn memories(&self) -> Operands {
        Operands {
            k: self.ecc.number(Memory::K),
            px: self.ecc.number(Memory::Px),
            py: self.ecc.number(Memory::Py),
            qx: self.ecc.number(Memory::Qx),
            qy: self.ecc.number(Memory::Qy),
            qz: self.ecc.number(Memory::Qz),
        }
    }

    /// Start `work`, which is configured, and poll it to its end: the cycles, or
    /// `None` after [`MOST_MICROS`], the block then reset by its clock word.
    fn run(&mut self, work: Work) -> Option<u32> {
        let start = self.cycles.sample();
        self.ecc.start(calculation(work));
        loop {
            let started = self.ecc.is_started();
            let now = self.cycles.sample().wrapping_sub(start);
            if !started {
                return Some(now);
            }
            if self.gone(start, MOST_MICROS) {
                self.group.run_ecc_from_reset();
                return None;
            }
        }
    }

    pub(crate) fn calculate(&mut self, request: &Calculate) -> Calculated {
        self.set_up(request);
        let Some(cycles) = interrupt_free(|| self.run(request.work)) else {
            return Calculated::Late;
        };
        let end = End {
            cycles,
            on_curve: self.on_curve(),
            memories: self.memories(),
        };
        self.ecc.erase();
        Calculated::Ended(end)
    }

    fn started(&self) -> Start {
        if self.ecc.is_started() {
            Start::Set
        } else {
            Start::Clear
        }
    }

    fn on_curve(&self) -> bool {
        matches!(self.ecc.verdict(), VerificationResult::OnCurve)
    }

    /// Enable the interrupt and let the handler clear what earlier
    /// calculations left: its runs.
    fn listen(&mut self) -> u32 {
        RUNS.store(0, Ordering::SeqCst);
        self.ecc.enable_interrupt();
        self.wait(DRAIN_MICROS);
        RUNS.swap(0, Ordering::SeqCst)
    }

    pub(crate) fn cut(&mut self, request: &Cut) -> WasCut {
        let work = calculation(request.calculate.work);
        self.set_up(&request.calculate);
        self.listen();
        let (at_the_cut, after, memories, next) = interrupt_free(|| {
            let start = self.cycles.sample();
            self.ecc.start(work);
            while !self.gone(start, u32::from(request.micros)) {}
            let at_the_cut = self.started();
            match request.by {
                By::ClearedStart => self.ecc.configure(work),
                By::ClockReset => self.group.run_ecc_from_reset(),
            }
            let after = self.started();
            match request.then {
                Then::Wait => (at_the_cut, after, self.memories(), self.cleared(start)),
                Then::Multiply { k, px, py } => {
                    let memories = self.memories();
                    self.set_up(&Calculate {
                        operands: Operands {
                            k,
                            px,
                            py,
                            ..Operands::default()
                        },
                        ..request.calculate
                    });
                    let next = match self.run(request.calculate.work) {
                        Some(cycles) => Next::Product {
                            cycles,
                            x: self.ecc.number(Memory::Px),
                            y: self.ecc.number(Memory::Py),
                        },
                        None => Next::Late,
                    };
                    (at_the_cut, after, memories, next)
                }
            }
        });
        self.wait(DRAIN_MICROS);
        let runs = RUNS.load(Ordering::SeqCst);
        self.ecc.disable_interrupt();
        self.ecc.erase();
        WasCut {
            at_the_cut,
            after,
            runs,
            memories,
            next,
        }
    }

    /// Poll the start of the calculation begun at `start` to its clearing.
    fn cleared(&mut self, start: u32) -> Next {
        loop {
            let started = self.ecc.is_started();
            let now = self.cycles.sample().wrapping_sub(start);
            if !started {
                return Next::Cleared(now);
            }
            if self.gone(start, MOST_MICROS) {
                self.group.run_ecc_from_reset();
                return Next::Late;
            }
        }
    }

    pub(crate) fn interrupted(&mut self, request: &service::Interrupted) -> Delivered {
        self.set_up(&request.calculate);
        let stale = self.listen();
        let start = self.cycles.sample();
        self.ecc.start(calculation(request.calculate.work));
        let mut cycles = 0;
        while !self.gone(start, MOST_MICROS) {
            if RUNS.load(Ordering::SeqCst) != 0 {
                cycles = self.cycles.sample().wrapping_sub(start);
                break;
            }
        }
        let started = self.started();
        self.wait(DRAIN_MICROS);
        let runs = RUNS.load(Ordering::SeqCst);
        self.ecc.disable_interrupt();
        self.ecc.erase();
        Delivered {
            stale,
            runs,
            cycles,
            start: started,
        }
    }

    /// `a` × `b` modulo p, by the configured accelerator.
    fn product(&mut self, a: &Number, b: &Number) -> Option<Number> {
        self.ecc.load(Memory::Px, a);
        self.ecc.load(Memory::Py, b);
        self.run(Work::ModMultiply)?;
        Some(self.ecc.number(Memory::Py))
    }

    /// base^((p + 1) / 4): 253 squarings and seven products. The exponent is
    /// (2^32 - 1) 2^222 + 2^190 + 2^94.
    pub(crate) fn chain(&mut self, request: &Chain) -> Chained {
        self.set_up(&Calculate {
            source: request.source,
            work: Work::ModMultiply,
            operands: Operands::default(),
        });
        let start = self.cycles.sample();
        let mut multiplications = 0_u16;
        let root = interrupt_free(|| {
            let mut raise = |number: Number, squarings: u16, factor: Option<&Number>| {
                let mut number = number;
                for _ in 0..squarings {
                    number = self.product(&number, &number)?;
                    multiplications = multiplications.saturating_add(1);
                }
                if let Some(factor) = factor {
                    number = self.product(&number, factor)?;
                    multiplications = multiplications.saturating_add(1);
                }
                Some(number)
            };
            // The base to 2^n - 1, n doubled five times.
            let mut ones = request.base;
            for squarings in [1, 2, 4, 8, 16] {
                ones = raise(ones, squarings, Some(&ones))?;
            }
            let high = raise(ones, 32, Some(&request.base))?;
            let middle = raise(high, 96, Some(&request.base))?;
            raise(middle, 94, None)
        });
        let cycles = self.cycles.sample().wrapping_sub(start);
        self.ecc.erase();
        match root {
            Some(root) => Chained::Ended {
                cycles,
                multiplications,
                root,
            },
            None => Chained::Late,
        }
    }

    pub(crate) fn encrypt(&mut self, request: &Encrypt) -> Encrypted {
        self.group.select(request.source);
        let (cycles, per_micro) = (self.cycles, self.per_micro);
        self.group.with_aes(|aes| {
            // The AES driver's order (`AesBlocks::initialize`).
            aes.run_from_reset();
            aes.disable_interrupt();
            aes.disable_dma();
            aes.disable_pseudo_rounds();
            aes.hold();
            let mut key = KeyWords::default();
            for (word, given) in key.iter_mut().zip(request.key) {
                *word = given;
            }
            aes.write_key(&key);
            aes.encrypt128();
            let mut block = request.block;
            let (mut least, mut most) = (u32::MAX, 0);
            for _ in 0..request.blocks {
                aes.write_block(&block);
                let Some(cycles) = interrupt_free(|| one_block(aes, cycles, per_micro)) else {
                    return Encrypted::Late;
                };
                least = least.min(cycles);
                most = most.max(cycles);
                block = aes.read_block();
            }
            Encrypted::Ended { least, most, block }
        })
    }

    pub(crate) fn sample(&self) -> u32 {
        self.cycles.sample()
    }
}

const fn calculation(work: Work) -> Calculation {
    let (work, security) = match work {
        Work::Multiply => (WorkMode::PointMultiply, SecurityMode::Plain),
        Work::MultiplyConstantTime => (WorkMode::PointMultiply, SecurityMode::ConstantTime),
        Work::Check => (WorkMode::PointVerify, SecurityMode::Plain),
        Work::Add => (WorkMode::PointAdd, SecurityMode::Plain),
        Work::ModMultiply => (WorkMode::ModMultiply, SecurityMode::Plain),
        Work::ModDivide => (WorkMode::ModDivide, SecurityMode::Plain),
    };
    Calculation {
        work,
        base: ModBase::Prime,
        security,
    }
}

/// One AES block from its start to the read that saw its end.
fn one_block(aes: &mut AesRegisters, cycles: CycleCounter, per_micro: u32) -> Option<u32> {
    let start = cycles.sample();
    aes.start();
    loop {
        let idle = aes.state() == AesState::Idle.bits();
        let now = cycles.sample().wrapping_sub(start);
        if idle {
            return Some(now);
        }
        if now >= per_micro.saturating_mul(BLOCK_MICROS) {
            return None;
        }
    }
}
