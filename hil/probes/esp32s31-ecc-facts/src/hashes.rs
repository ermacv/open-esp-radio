//! One block of a hash: by the SHA accelerator, and by the crates on the hart.

use oer_hil_services_ecc_facts::{
    Compress, Compressed, Derive, Derived, Hash, HashEnd, HashKind, Hashed, Least, Step, Stepped,
};
use oer_portable_crypto_contracts_engine::{
    block::EngineStopped,
    hash::{HashEngine, Sha1, Sha256},
};
use oer_portable_crypto_modes::{hmac, pbkdf2};
use oer_portable_machine_mmio::{On, ResetLine as _};
use oer_portable_machine_riscv::{HartCycles, interrupt_free};
use oer_portable_time_contracts_settle::SettleCounter as _;
use oer_portable_values_counter::{Reading, Ticks};
use oer_soc_espressif_esp32s31_composition::crypto::ShaEngine;
use oer_soc_espressif_esp32s31_hal::peripherals::crypto_clocks::ShaClock;
use oer_soc_espressif_esp32s31_hal::peripherals::sha::{
    Accelerator, BlockWords, ShaPlacement, ShaPolled, ShaSupply, State, StateWords, Supplied as _,
    Supply as _,
};

use crate::bench::Clock;

type Sha<'c> = Accelerator<On<'c, ShaPlacement>>;
type Cycles = Ticks<HartCycles>;

/// The least and the most of a cell.
#[derive(Clone, Copy)]
struct Spread {
    least: Cycles,
    most: Cycles,
}

impl Spread {
    const EMPTY: Self = Self {
        least: Ticks::MAX,
        most: Ticks::ZERO,
    };

    fn add(&mut self, cycles: Cycles) {
        self.least = self.least.min(cycles);
        self.most = self.most.max(cycles);
    }

    const fn told(self) -> Least {
        Least {
            least: self.least.count(),
            most: self.most.count(),
        }
    }
}

/// How a block was hashed.
struct Block {
    cycles: Cycles,
    seen_busy: bool,
}

/// Start by `start` and poll to the end; none after the clock's longest.
fn one<'c>(sha: &mut Sha<'c>, clock: Clock, start: impl FnOnce(&mut Sha<'c>)) -> Option<Block> {
    let from = clock.cycles.sample();
    start(sha);
    let seen_busy = matches!(sha.state(), State::Busy);
    let mut busy = seen_busy;
    loop {
        let now = clock.cycles.sample().since(from);
        if !busy {
            return Some(Block {
                cycles: now,
                seen_busy,
            });
        }
        if now >= clock.longest {
            return None;
        }
        busy = matches!(sha.state(), State::Busy);
    }
}

/// All the words of the state as they lie.
fn state_of(sha: &Sha<'_>) -> StateWords {
    let mut state = StateWords::default();
    sha.read_state(&mut state);
    state
}

fn select(sha: &mut Sha<'_>, kind: HashKind) {
    match kind {
        HashKind::Sha1 => sha.sha1(),
        HashKind::Sha256 => sha.sha256(),
    }
}

pub(crate) fn hash(
    sha: &mut ShaPolled,
    supply: ShaClock<'_>,
    clock: Clock,
    request: &Hash,
) -> Hashed {
    let mut supply = ShaSupply::new(supply);
    let on = supply.on();
    let mut sha = Accelerator::new(sha.accelerator().opened(on.clocked()));
    sha.disable_interrupt();
    sha.hold();
    let ended = message(&mut sha, clock, request);
    // Its reset is the way out of a block that did not end; what it erases is a question.
    on.reset_line().assert();
    on.reset_line().release();
    let erased = [
        state_of(&sha) == StateWords::default(),
        sha.read_block() == BlockWords::default(),
    ];
    sha.write_state(&StateWords::default());
    sha.write_block(&BlockWords::default());
    ended.map_or(Hashed::Late, |end| Hashed::Ended(HashEnd { erased, ..end }))
}

pub(crate) fn step(
    sha: &mut ShaPolled,
    supply: ShaClock<'_>,
    clock: Clock,
    request: &Step,
) -> Stepped {
    let mut supply = ShaSupply::new(supply);
    let on = supply.on();
    let mut sha = Accelerator::new(sha.accelerator().opened(on.clocked()));
    sha.disable_interrupt();
    sha.hold();
    let stepped = rounds(&mut sha, clock, request);
    on.reset_line().assert();
    on.reset_line().release();
    stepped.unwrap_or(Stepped::Late)
}

fn rounds(sha: &mut Sha<'_>, clock: Clock, request: &Step) -> Option<Stepped> {
    sha.sha1();
    let mut block = BlockWords::default();
    for (word, value) in block
        .iter_mut()
        .zip(request.first.iter().chain(&request.tail))
    {
        *word = *value;
    }
    sha.write_block(&block);
    // What a state of five words leaves is no zero.
    sha.write_state(&[u32::MAX; 8]);
    let mut words = request.first;
    let mut asked = words;
    let mut cycles = Spread::EMPTY;
    for _ in 0..request.rounds {
        let (ended, took) = interrupt_free(|| {
            let from = clock.cycles.sample();
            for state in [&request.inner, &request.outer] {
                asked = words;
                sha.write_state(state);
                sha.write_block(&words);
                if one(sha, clock, Accelerator::resume).is_none() {
                    return (None, clock.cycles.sample().since(from));
                }
                sha.read_state(&mut words);
            }
            (Some(()), clock.cycles.sample().since(from))
        });
        ended?;
        cycles.add(took);
    }
    let message_stays = sha
        .read_block()
        .iter()
        .eq(asked.iter().chain(&request.tail));
    Some(Stepped::Ended {
        cycles: cycles.told(),
        last: words,
        message_stays,
    })
}

fn message(sha: &mut Sha<'_>, clock: Clock, request: &Hash) -> Option<HashEnd> {
    let other = match request.kind {
        HashKind::Sha1 => HashKind::Sha256,
        HashKind::Sha256 => HashKind::Sha1,
    };
    let (mut next, mut whole) = (Spread::EMPTY, Spread::EMPTY);
    let mut seen_busy = 0_u16;
    select(sha, request.kind);
    sha.write_block(&request.block);
    let first = interrupt_free(|| one(sha, clock, Accelerator::start))?;
    seen_busy = seen_busy.saturating_add(u16::from(first.seen_busy));
    let mut state = state_of(sha);
    let mut between = StateWords::default();
    for _ in 1..request.blocks {
        select(sha, other);
        sha.write_block(&request.between);
        interrupt_free(|| one(sha, clock, Accelerator::start))?;
        sha.read_state(&mut between);
        select(sha, request.kind);
        let (block, took) = interrupt_free(|| {
            let from = clock.cycles.sample();
            sha.write_state(&state);
            sha.write_block(&request.block);
            let block = one(sha, clock, Accelerator::resume);
            sha.read_state(&mut state);
            (block, clock.cycles.sample().since(from))
        });
        let block = block?;
        seen_busy = seen_busy.saturating_add(u16::from(block.seen_busy));
        next.add(block.cycles);
        whole.add(took);
    }
    Some(HashEnd {
        first: first.cycles.count(),
        next: next.told(),
        whole: whole.told(),
        seen_busy,
        state,
        between,
        erased: [false; 2],
    })
}

/// Rounds of a block of a password's key.
const ROUNDS: u32 = 4096;

/// The key and the code by `engine`, or the engine's stop.
pub(crate) async fn derive(
    engine: &mut ShaEngine<'_>,
    sample: impl Fn() -> Reading<HartCycles>,
    request: &Derive,
) -> Result<Derived, EngineStopped> {
    let mut longest = Ticks::ZERO;
    let start = sample();
    let mut password = hmac::Key::<Sha1>::default();
    HashEngine::<Sha1>::with_run(engine, |run| password.set(run, &request.password)).flatten()?;
    let mut key = [0; 8];
    // The first block of the key is five words, and the second gives the other three.
    let mut words = key.iter_mut();
    for number in [1, 2] {
        let mut block = pbkdf2::Block::<Sha1>::default();
        let mut left = ROUNDS;
        while left > 0 {
            let from = sample();
            left = HashEngine::<Sha1>::with_run(engine, |run| {
                if left == ROUNDS {
                    block.begin(run, &password, &request.ssid, number)?;
                    return Ok(left.saturating_sub(1));
                }
                let now = left.min(u32::from(request.turn).max(1));
                block.go_on(run, &password, now)?;
                Ok(left.saturating_sub(now))
            })
            .flatten()?;
            longest = longest.max(sample().since(from));
            embassy_futures::yield_now().await;
        }
        for (value, word) in block.sum().iter().zip(&mut words) {
            *word = *value;
        }
    }
    let cycles = sample().since(start);
    let mut code = [0; 8];
    hmac::tag::<Sha256, _>(
        engine,
        &request.password,
        [request.ssid.as_slice()],
        &mut code,
    )?;
    Ok(Derived::Ended {
        cycles: cycles.count(),
        longest: longest.count(),
        key,
        code,
    })
}

/// The initial states of FIPS 180-4, 5.3.1 and 5.3.3.
const SHA1: [u32; 5] = [
    0x6745_2301,
    0xefcd_ab89,
    0x98ba_dcfe,
    0x1032_5476,
    0xc3d2_e1f0,
];
const SHA256: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

pub(crate) fn compress(request: &Compress, sample: impl Fn() -> Reading<HartCycles>) -> Compressed {
    let mut block = [0; 64];
    for (octet, value) in block
        .iter_mut()
        .zip(request.block.iter().flat_map(|word| word.to_le_bytes()))
    {
        *octet = value;
    }
    let blocks = [block.into()];
    let timed = |work: &mut Work| {
        let mut cycles = Spread::EMPTY;
        for _ in 0..request.blocks {
            cycles.add(interrupt_free(|| {
                let from = sample();
                match work {
                    Work::Sha1(state) => sha1::compress(state, &blocks),
                    Work::Sha256(state) => sha2::compress256(state, &blocks),
                }
                sample().since(from)
            }));
        }
        cycles.told()
    };
    let mut work = match request.kind {
        HashKind::Sha1 => Work::Sha1(SHA1),
        HashKind::Sha256 => Work::Sha256(SHA256),
    };
    let cycles = timed(&mut work);
    let mut state = StateWords::default();
    let words: &[u32] = match &work {
        Work::Sha1(words) => words,
        Work::Sha256(words) => words,
    };
    for (word, value) in state.iter_mut().zip(words) {
        *word = value.swap_bytes();
    }
    Compressed { cycles, state }
}

/// A hash's state by the crates.
enum Work {
    Sha1([u32; 5]),
    Sha256([u32; 8]),
}
