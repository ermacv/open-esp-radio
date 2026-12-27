//! The accelerators' one owner: each command's calculation, timed.

use oer_hil_services_ecc_facts::{
    Calculate, Calculated, Chain, Chained, Clocks, Encrypt, Encrypted, End, Found, LONGEST, Look,
    Looked, Number, Operands, Operate, Operated, Work,
};
use oer_portable_machine_riscv::HartCycles;
use oer_portable_machine_riscv::interrupt_free;
use oer_portable_time_contracts_settle::SettleCounter as _;
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U32;
use oer_portable_values_counter::{Reading, Ticks};
use oer_soc_espressif_esp32s31_composition::Esp32s31;
use oer_soc_espressif_esp32s31_composition::crypto::{EccFact, EccRight, EccWaits, ecc_interrupt};
use oer_soc_espressif_esp32s31_composition::start::Timer;
use oer_soc_espressif_esp32s31_hal::peripherals::aes::{
    AesPolled, AesRegisters, KeyWords, Registers as _, State,
};
use oer_soc_espressif_esp32s31_hal::peripherals::crypto_clocks::{CryptoClocks, EccClock};
use oer_soc_espressif_esp32s31_hal::peripherals::ecc::{
    Calculation, Done, Ecc, EccMemories, EccPlacement, EccSupply, EccSurroundings, Memory, ModBase,
    SecurityMode, VerificationResult, WorkMode,
};
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;
use oer_soc_espressif_family_interrupt_table::signal::{FromHandler, IrqSignal};
use oer_soc_espressif_family_platform_executor::Executor;

use crate::clocks::{self, source};
use crate::image::{EccDone, WakeToken};
use crate::operate::Pace;

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// The end of a calculation, from the accelerator's handler to the task
    /// that awaits it.
    static ENDED: IrqSignal<Executor<Esp32s31, 0>, EccFact> = IrqSignal::new::<FromHandler<EccDone>, WakeToken>(), in critical_data "ecc_facts";
}

/// The accelerator's handler: it clears the status and tells the end.
pub(crate) fn interrupt(
    done: &mut Done<EccPlacement>,
) -> oer_soc_espressif_family_interrupt_table::Leaves {
    ecc_interrupt(done, &ENDED);
    oer_soc_espressif_family_interrupt_table::Leaves::Over
}

/// How long an AES block is polled for.
const LONGEST_BLOCK: Duration = Duration::from_millis(10);

/// The accelerator with the right to [`interrupt`], which has its part.
pub(crate) type Served = Ecc<EccPlacement, EccRight<EccDone, 0>>;

/// Both accelerators, their clocks and the time.
pub(crate) struct Bench<'t> {
    curve: Curve,
    aes: AesPolled,
    fuses: Fuses,
    clocks: CryptoClocks,
    before: Clocks,
    timer: Timer<'t>,
    surroundings: EccSurroundings,
    level: U32<2>,
}

/// The ECC accelerator and the time: what a command calculates with while the clocks that it
/// switched on are lent to it.
struct Curve {
    ecc: Served,
    memories: EccMemories,
    cycles: CycleCounter,
    per_micro: Ticks<HartCycles>,
}

/// MEASURE: a level for as long as this lives.
struct Leveled<'d>(&'d mut EccSurroundings);

impl<'d> Leveled<'d> {
    fn at(words: &'d mut EccSurroundings, level: U32<2>) -> Self {
        if level.get() != 0 {
            words.divider.modify_dpa_ctrl0(|w| {
                w.set_reg_sec_dpa_level(level);
            });
            words.divider.modify_dpa_ctrl0(|w| {
                w.set_reg_sec_dpa_cfg_sel();
            });
        }
        Self(words)
    }
}

impl Drop for Leveled<'_> {
    fn drop(&mut self) {
        self.0.divider.modify_dpa_ctrl0(|w| {
            w.clear_reg_sec_dpa_cfg_sel();
        });
        self.0.divider.modify_dpa_ctrl0(|w| {
            w.set_reg_sec_dpa_level(U32::constant::<0>());
        });
    }
}

/// What the eFuse says of the accelerator, read once.
#[derive(Clone, Copy)]
struct Fuses {
    constant_time: bool,
    level: U32<2>,
}

/// What of the crypto group the root gives.
pub(crate) struct Crypto {
    pub(crate) ecc: Served,
    pub(crate) memories: EccMemories,
    pub(crate) surroundings: EccSurroundings,
    pub(crate) aes: AesPolled,
    pub(crate) clocks: CryptoClocks,
}

impl Curve {
    /// Everything of `request` in its place but the start.
    fn set_up(&mut self, clock: &EccClock<'_>, request: &Calculate) {
        self.memories.power_up();
        clock.run_from_reset();
        self.ecc.hold();
        self.ecc.erase();
        self.load(&request.operands);
    }

    /// The calculation is over: nothing of it is left, and the block's gate is closed.
    fn rest(&mut self, clock: &EccClock<'_>) {
        self.ecc.erase();
        clock.close();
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
    /// [`LONGEST`], the block then reset by its clock word.
    fn run(&mut self, clock: &EccClock<'_>, work: Work) -> Option<Ticks<HartCycles>> {
        let start = self.cycles.sample();
        let polled = self.ecc.poll(calculation(work));
        loop {
            let ended = polled.is_ended();
            let now = self.cycles.sample().since(start);
            if ended {
                return Some(now);
            }
            if now >= cycles_of(self.per_micro, LONGEST) {
                clock.run_from_reset();
                return None;
            }
        }
    }

    /// One multiplication, its raw status read once, `after` the start: the
    /// cycles before that read and whether it saw the end. `None` as
    /// [`Self::run`].
    fn look_once(
        &mut self,
        clock: &EccClock<'_>,
        after: Ticks<HartCycles>,
    ) -> Option<(Ticks<HartCycles>, bool)> {
        let start = self.cycles.sample();
        let polled = self.ecc.poll(calculation(Work::ModMultiply));
        let at = loop {
            let now = self.cycles.sample().since(start);
            if now >= after {
                break now;
            }
        };
        let ended = polled.is_ended();
        while !polled.is_ended() {
            if self.cycles.sample().since(start) >= cycles_of(self.per_micro, LONGEST) {
                clock.run_from_reset();
                return None;
            }
        }
        Some((at, ended))
    }

    fn on_curve(&self) -> bool {
        matches!(self.ecc.verdict(), VerificationResult::OnCurve)
    }

    /// `a` × `b` modulo p, by the configured accelerator.
    fn product(&mut self, clock: &EccClock<'_>, a: &Number, b: &Number) -> Option<Number> {
        self.ecc.load(Memory::Px, a);
        self.ecc.load(Memory::Py, b);
        self.run(clock, Work::ModMultiply)?;
        Some(self.number(Memory::Py))
    }
}

impl<'t> Bench<'t> {
    /// Read the words before anything of the image wrote them. The clocks are off: each
    /// command switches them on from its source, for as long as it runs.
    pub(crate) fn new(
        crypto: Crypto,
        cycles: CycleCounter,
        per_micro: Ticks<HartCycles>,
        timer: Timer<'t>,
    ) -> Self {
        let Crypto {
            ecc,
            memories,
            surroundings,
            ..
        } = crypto;
        let before = clocks::read(&crypto.clocks, &surroundings, &memories);
        let fuses = surroundings.fuses.read_rd_repeat_data2();
        Self {
            curve: Curve {
                ecc,
                memories,
                cycles,
                per_micro,
            },
            aes: crypto.aes,
            fuses: Fuses {
                constant_time: fuses.ecc_force_const_time(),
                level: fuses.sec_dpa_level(),
            },
            clocks: crypto.clocks,
            before,
            timer,
            surroundings,
            level: U32::constant::<0>(),
        }
    }

    /// MEASURE
    pub(crate) fn set_level(&mut self, level: u8) -> oer_hil_services_ecc_facts::LevelNow {
        self.level = U32::new(u32::from(level)).unwrap_or(U32::constant::<0>());
        let word = self.surroundings.divider.read_dpa_ctrl0();
        oer_hil_services_ecc_facts::LevelNow {
            register: oer_hil_services_ecc_facts::Level {
                level: word.reg_sec_dpa_level().get().to_le_bytes()[0],
                selected: word.reg_sec_dpa_cfg_sel(),
            },
            fused: self
                .surroundings
                .fuses
                .read_rd_repeat_data2()
                .sec_dpa_level()
                .get()
                .to_le_bytes()[0],
        }
    }

    pub(crate) const fn found(&self) -> Found {
        Found {
            before: self.before,
            fused_constant_time: self.fuses.constant_time,
            fused_level: self.fuses.level.get().to_le_bytes()[0],
            cycles_a_micro: self.curve.per_micro.count(),
        }
    }

    pub(crate) fn look(&mut self, request: &Look) -> Looked {
        let operands = Operands {
            px: request.px,
            py: request.py,
            ..Operands::default()
        };
        let _level = Leveled::at(&mut self.surroundings, self.level);
        let mut on = self.clocks.on(source(request.source));
        let (clock, curve) = (&on.lend().ecc, &mut self.curve);
        curve.set_up(
            clock,
            &Calculate {
                source: request.source,
                work: Work::ModMultiply,
                operands,
            },
        );
        let (mut latest_running, mut earliest_ended) = (None, None);
        for later in 0..request.runs {
            // The product lies where an operand was.
            curve.load(&operands);
            let after = Ticks::new(request.from).saturating_add(Ticks::new(u32::from(later)));
            let Some((at, ended)) = interrupt_free(|| curve.look_once(clock, after)) else {
                return Looked::Late;
            };
            let at = at.count();
            if ended {
                earliest_ended = Some(earliest_ended.map_or(at, |earliest: u32| earliest.min(at)));
            } else {
                latest_running = Some(latest_running.map_or(at, |latest: u32| latest.max(at)));
            }
        }
        curve.rest(clock);
        Looked::Ended {
            latest_running,
            earliest_ended,
        }
    }

    pub(crate) fn calculate(&mut self, request: &Calculate) -> Calculated {
        let _level = Leveled::at(&mut self.surroundings, self.level);
        let mut on = self.clocks.on(source(request.source));
        let (clock, curve) = (&on.lend().ecc, &mut self.curve);
        curve.set_up(clock, request);
        let Some(cycles) = interrupt_free(|| curve.run(clock, request.work)) else {
            return Calculated::Late;
        };
        let end = End {
            cycles: cycles.count(),
            on_curve: curve.on_curve(),
            memories: curve.memories(),
        };
        curve.rest(clock);
        Calculated::Ended(end)
    }

    /// The operation by the product's driver, which is set up for it.
    pub(crate) async fn operate(&mut self, request: &Operate) -> Operated {
        let _level = Leveled::at(&mut self.surroundings, self.level);
        let mut on = self.clocks.on(source(request.source));
        let curve = &mut self.curve;
        crate::operate::run(
            &mut oer_soc_espressif_esp32s31_composition::crypto::EccEngine::new(
                &mut curve.ecc,
                EccSupply::new(on.lend().ecc, &mut curve.memories),
                EccWaits::new(&ENDED, self.timer),
                curve.cycles,
            ),
            Pace {
                cycles: curve.cycles,
                timer: self.timer,
            },
            request,
        )
        .await
    }

    /// base^((p + 1) / 4): 253 squarings and seven products. The exponent is
    /// (2^32 - 1) 2^222 + 2^190 + 2^94.
    pub(crate) fn chain(&mut self, request: &Chain) -> Chained {
        let _level = Leveled::at(&mut self.surroundings, self.level);
        let mut on = self.clocks.on(source(request.source));
        let (clock, curve) = (&on.lend().ecc, &mut self.curve);
        curve.set_up(
            clock,
            &Calculate {
                source: request.source,
                work: Work::ModMultiply,
                operands: Operands::default(),
            },
        );
        let start = curve.cycles.sample();
        let mut multiplications = 0_u16;
        let root = interrupt_free(|| {
            let mut raise = |number: Number, squarings: u16, factor: Option<&Number>| {
                let mut number = number;
                for _ in 0..squarings {
                    number = curve.product(clock, &number, &number)?;
                    multiplications = multiplications.saturating_add(1);
                }
                if let Some(factor) = factor {
                    number = curve.product(clock, &number, factor)?;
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
        let cycles = curve.cycles.sample().since(start);
        curve.rest(clock);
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
        let (cycles, per_micro) = (self.curve.cycles, self.curve.per_micro);
        let _level = Leveled::at(&mut self.surroundings, self.level);
        let mut on = self.clocks.on(source(request.source));
        let aes = &mut self.aes.on(on.lend().aes);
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
        aes.close_gate();
        Encrypted::Ended {
            least: least.count(),
            most: most.count(),
            block,
        }
    }

    pub(crate) fn sample(&self) -> Reading<HartCycles> {
        self.curve.cycles.sample()
    }
}

/// The cycles of `span`, of which `per_micro` make a microsecond.
fn cycles_of(per_micro: Ticks<HartCycles>, span: Duration) -> Ticks<HartCycles> {
    per_micro.saturating_mul(span.record_micros())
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
        if now >= cycles_of(per_micro, LONGEST_BLOCK) {
            return None;
        }
    }
}
