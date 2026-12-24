//! The accelerators' one owner: each command's calculation, timed.

use core::mem::MaybeUninit;

use oer_hil_services_ecc_facts::{
    Calculate, Calculated, Chain, Chained, Clocks, Encrypt, Encrypted, End, Found, MOST_MICROS,
    Number, Operands, Operate, Operated, Work,
};
use oer_portable_machine_riscv::HartCycles;
use oer_portable_machine_riscv::interrupt_free;
use oer_portable_memory_placement::{Next, Place, Right};
use oer_portable_time_contracts_settle::SettleCounter as _;
use oer_portable_values_counter::{Reading, Ticks};
use oer_soc_espressif_esp32s31_composition::Esp32s31;
use oer_soc_espressif_esp32s31_composition::crypto::{EccWaits, ecc_interrupt};
use oer_soc_espressif_esp32s31_composition::start::{self, Timer};
use oer_soc_espressif_esp32s31_hal::peripherals::aes::{
    AesPolled, AesRegisters, KeyWords, Registers as _, State,
};
use oer_soc_espressif_esp32s31_hal::peripherals::crypto_clocks::{CryptoClocks, Reference240};
use oer_soc_espressif_esp32s31_hal::peripherals::ecc::{
    Accelerator, Calculation, Done, EccMemories, EccParts, EccPlacement, Memory, ModBase,
    SecurityMode, Status, VerificationResult, WorkMode, split,
};
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;
use oer_soc_espressif_family_interrupt_table::signal::{FromHandler, IrqSignal};
use oer_soc_espressif_family_platform_executor::Executor;

use crate::clocks::{self, Group};
use crate::image::{EccDone, WakeToken};
use crate::operate::Pace;

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// The end of a calculation, from the accelerator's handler to the task
    /// that awaits it.
    static ENDED: IrqSignal<Executor<Esp32s31, 0>> = IrqSignal::new::<FromHandler<EccDone>, WakeToken>(), in critical_data "ecc_facts";
}

/// The accelerator's handler: it clears the status and tells the end.
pub(crate) fn interrupt(
    done: &mut Done<'static, EccPlacement>,
) -> oer_soc_espressif_family_interrupt_table::Leaves {
    ecc_interrupt(done, &ENDED);
    oer_soc_espressif_family_interrupt_table::Leaves::Over
}

/// The micros an AES block is polled for.
const BLOCK_MICROS: u32 = 100;

/// Both accelerators, their clocks and the time.
pub(crate) struct Bench<'t> {
    ecc: Accelerator<'static, EccPlacement>,
    memories: EccMemories,
    aes: AesPolled,
    fuses: Fuses,
    group: Group,
    cycles: CycleCounter,
    per_micro: Ticks<HartCycles>,
    before: Clocks,
    timer: Timer<'t>,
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
    pub(crate) aes: AesPolled,
    pub(crate) clocks: CryptoClocks,
    pub(crate) reference: Reference240,
}

/// The status of a calculation, which the handler and the task reach.
static STATUS: Place<StatusRight, MaybeUninit<Status<EccPlacement>>> =
    Place::new(MaybeUninit::uninit());
/// The right that opens it: the one after the console's.
pub(crate) type StatusRight = Next<start::First>;

impl<'t> Bench<'t> {
    /// Read the words before anything of the image wrote them, then set the
    /// clocks up.
    pub(crate) fn new(
        crypto: Crypto,
        cycles: CycleCounter,
        per_micro: Ticks<HartCycles>,
        timer: Timer<'t>,
        right: Right<StatusRight>,
    ) -> (Self, Done<'static, EccPlacement>) {
        let EccParts {
            engine,
            status,
            memories,
            surroundings,
        } = crypto.ecc;
        let before = clocks::read(&crypto.clocks, &crypto.reference, &surroundings, &memories);
        let fuses = surroundings.fuses.read_rd_repeat_data2();
        let status: &'static _ = STATUS.take(right).write(status);
        let (ecc, done) = split(engine, status);
        (
            Self {
                ecc,
                memories,
                aes: crypto.aes,
                fuses: Fuses {
                    constant_time: fuses.ecc_force_const_time(),
                    level: fuses.sec_dpa_level().get().to_le_bytes()[0],
                },
                group: Group::new(crypto.clocks, crypto.reference),
                cycles,
                per_micro,
                before,
                timer,
            },
            done,
        )
    }

    pub(crate) const fn found(&self) -> Found {
        Found {
            before: self.before,
            fused_constant_time: self.fuses.constant_time,
            fused_level: self.fuses.level,
            cycles_a_micro: self.per_micro.count(),
        }
    }

    /// Everything of `request` in its place but the start.
    fn set_up(&mut self, request: &Calculate) {
        self.memories.power_up();
        self.group.select(request.source).ecc.run_from_reset();
        self.ecc.hold();
        self.ecc.erase();
        self.load(&request.operands);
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

    fn number(&self, memory: Memory) -> Number {
        let mut number = Number::default();
        self.ecc.read(memory, &mut number);
        number
    }

    fn memories(&self) -> Operands {
        Operands {
            k: self.number(Memory::K),
            px: self.number(Memory::Px),
            py: self.number(Memory::Py),
            qx: self.number(Memory::Qx),
            qy: self.number(Memory::Qy),
            qz: self.number(Memory::Qz),
        }
    }

    /// Start `work` and poll it to its end: the cycles, or `None` after
    /// [`MOST_MICROS`], the block then reset by its clock word.
    fn run(&mut self, work: Work) -> Option<Ticks<HartCycles>> {
        let start = self.cycles.sample();
        let polled = self.ecc.poll(calculation(work));
        loop {
            let ended = polled.is_ended();
            let now = self.cycles.sample().since(start);
            if ended {
                return Some(now);
            }
            if now >= self.per_micro.saturating_mul(MOST_MICROS) {
                self.group.views().ecc.run_from_reset();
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
            cycles: cycles.count(),
            on_curve: self.on_curve(),
            memories: self.memories(),
        };
        self.ecc.erase();
        Calculated::Ended(end)
    }

    fn on_curve(&self) -> bool {
        matches!(self.ecc.verdict(), VerificationResult::OnCurve)
    }

    /// The operation by the product's driver, which is set up for it.
    pub(crate) async fn operate(&mut self, request: &Operate) -> Operated {
        let views = self.group.select(request.source);
        crate::operate::run(
            &mut oer_soc_espressif_esp32s31_composition::crypto::EccEngine::new(
                &mut self.ecc,
                views.ecc,
                &mut self.memories,
                EccWaits::new(&ENDED, self.timer),
                self.cycles,
            ),
            Pace {
                cycles: self.cycles,
                timer: self.timer,
            },
            request,
        )
        .await
    }

    /// `a` × `b` modulo p, by the configured accelerator.
    fn product(&mut self, a: &Number, b: &Number) -> Option<Number> {
        self.ecc.load(Memory::Px, a);
        self.ecc.load(Memory::Py, b);
        self.run(Work::ModMultiply)?;
        Some(self.number(Memory::Py))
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
        let cycles = self.cycles.sample().since(start);
        self.ecc.erase();
        match root {
            Some(root) => Chained::Ended {
                cycles: cycles.count(),
                multiplications,
                root,
            },
            None => Chained::Late,
        }
    }

    pub(crate) fn encrypt(&mut self, request: &Encrypt) -> Encrypted {
        let (cycles, per_micro) = (self.cycles, self.per_micro);
        let aes = &mut self.aes.on(self.group.select(request.source).aes);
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
        let (mut least, mut most) = (Ticks::MAX, Ticks::ZERO);
        for _ in 0..request.blocks {
            aes.write_block(&block);
            let Some(cycles) = interrupt_free(|| one_block(aes, cycles, per_micro)) else {
                return Encrypted::Late;
            };
            least = least.min(cycles);
            most = most.max(cycles);
            block = aes.read_block();
        }
        Encrypted::Ended {
            least: least.count(),
            most: most.count(),
            block,
        }
    }

    pub(crate) fn sample(&self) -> Reading<HartCycles> {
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
fn one_block(
    aes: &mut AesRegisters<'_>,
    cycles: CycleCounter,
    per_micro: Ticks<HartCycles>,
) -> Option<Ticks<HartCycles>> {
    let start = cycles.sample();
    aes.start();
    loop {
        let idle = aes.state() == State::Idle.bits();
        let now = cycles.sample().since(start);
        if idle {
            return Some(now);
        }
        if now >= per_micro.saturating_mul(BLOCK_MICROS) {
            return None;
        }
    }
}
