//! The DMA controller beside the harts: it copies between the SRAM and the PSRAM while they
//! load past the cache, and the cache does what a buffer behind it needs.
//!
//! No program of this repository transfers by this controller. What is here is a measurement
//! and no driver: one channel, one chain of nodes, no interrupt.

#![expect(
    unsafe_code,
    reason = "the probe's claim of the controller's words, a buffer's address behind the cache, and the lines that are dropped"
)]

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use oer_hil_services_hart_1::{
    COPIED, CopyEnd, HELD, Kept, MOST_KEPT, Other, UPKEEPS, WalkBy, Way, Work,
};
use oer_portable_machine_mmio::Fence;
use oer_portable_machine_riscv::{HartCycles, cycle32, cycle64};
use oer_portable_memory_placement::{Placed, Right, Sole};
use oer_portable_values_bounded::{Index, bits::U32};
use oer_portable_values_counter::Ticks;
use oer_soc_espressif_esp32s31_hal::{dma_static, system::memory::map};
use oer_soc_espressif_esp32s31_ip_cache_block::{
    Discarded, L1Cache, Line, Lines, Work as CacheWork, WriteBack,
};
use oer_soc_espressif_esp32s31_pac::{
    axi_dma::{AxiDmaChannel0, AxiDmaChannel0Claim},
    dictionaries::{ClockGate, Reset},
    hp_sys_clkrst::{HpSysClkrstAxiDma, HpSysClkrstAxiDmaClaim},
    layouts::{AxiDmaDescriptor, AxiDmaDescriptorControl, DMA_WINDOW, DmaRef},
};
use oer_soc_espressif_family_platform_runtime::placed_static;

use crate::misses;

/// The words of a line of the data cache.
const WORDS: usize = 16;
/// The lines of a node's piece: the most whole ones that its length holds.
const PIECE: usize = 63;
const PIECE_OCTETS: u16 = 4_032;
const A_PIECE: u32 = PIECE_OCTETS as u32;
const A_LINE: usize = WORDS * 4;
/// The nodes of a copy, each way.
const NODES: usize = 512;
/// The pieces that lie in the PSRAM, twice the cache, and in the SRAM: a copy goes over them
/// in turn.
const FAR: usize = 32;
const NEAR: usize = 4;

const _: () = {
    if COPIED as usize != NODES * PIECE_OCTETS as usize
        || PIECE_OCTETS as usize != PIECE * WORDS * 4
        || MOST_KEPT as usize > FAR * PIECE_OCTETS as usize
        || HELD as usize > PIECE * WORDS
    {
        panic!("the service's numbers are these pieces'");
    }
};

#[repr(C, align(64))]
struct Held([AtomicU32; WORDS]);

impl Held {
    const fn new() -> Self {
        Self([const { AtomicU32::new(0) }; WORDS])
    }
}

const _: () = {
    if size_of::<Held>() != size_of::<Line>() || align_of::<Held>() != align_of::<Line>() {
        panic!("a line of this memory is a line of the cache");
    }
};

struct Far {
    from: [Held; FAR * PIECE],
    /// It lies between two lines that nobody hands over.
    before: Held,
    to: [Held; FAR * PIECE],
    after: Held,
}

/// In the PSRAM, as every static that names no other place.
static BEHIND: Far = Far {
    from: [const { Held::new() }; FAR * PIECE],
    before: Held::new(),
    to: [const { Held::new() }; FAR * PIECE],
    after: Held::new(),
};

placed_static! {
    static HERE_FROM: [Held; NEAR * PIECE] = [const { Held::new() }; NEAR * PIECE], in critical_data "hart_copies";
    static HERE_TO: [Held; NEAR * PIECE] = [const { Held::new() }; NEAR * PIECE], in critical_data "hart_copies";
}

/// The nodes that the controller reads by, then those that it writes by.
type Nodes = [AxiDmaDescriptor; 2 * NODES];

dma_static! {
    static CHAIN: Nodes = zeroed in block "hart_copies", for crate::image::ForCopies;
}

/// A memory of a copy.
type Memory = &'static [Held];

/// Where both ends of a way lie.
fn ends(way: Way) -> (Memory, Memory) {
    match way {
        Way::SramToPsram => (&HERE_FROM, &BEHIND.to),
        Way::PsramToSram => (&BEHIND.from, &HERE_TO),
        Way::WithinPsram => (&BEHIND.from, &BEHIND.to),
    }
}

fn address(memory: Memory) -> u32 {
    u32::try_from(memory.as_ptr().expose_provenance()).unwrap_or(u32::MAX)
}

fn octets(memory: Memory) -> u32 {
    u32::try_from(size_of_val(memory)).unwrap_or(u32::MAX)
}

fn in_psram(memory: Memory) -> bool {
    let start = u64::from(address(memory));
    map::PSRAM_WINDOW.contains_range(start, start.saturating_add(octets(memory).into()))
}

/// Whether the memories behind the cache lie there.
pub fn lies_behind() -> bool {
    in_psram(&BEHIND.from) && in_psram(&BEHIND.to)
}

fn words(memory: Memory) -> impl Iterator<Item = &'static AtomicU32> {
    memory.iter().flat_map(|line| line.0.iter())
}

/// The word `at` of a memory that `of` filled: no two of one memory are alike, nor two fills.
fn pattern(at: usize, of: u32) -> u32 {
    let at = u32::try_from(at).unwrap_or(u32::MAX);
    at.wrapping_mul(0x9e37_79b1) ^ of
}

fn fill(memory: Memory, of: u32) {
    for (at, word) in words(memory).enumerate() {
        // ORDERING: Relaxed: this hart alone writes it, and the fence before the
        // controller's start orders what it reads.
        word.store(pattern(at, of), Relaxed);
    }
}

/// The controller at one copy or at none, and its clock.
pub struct Controller {
    channel: AxiDmaChannel0,
    clock: HpSysClkrstAxiDma,
    nodes: Sole<Nodes>,
    at: DmaRef<Nodes>,
    /// What the next copy's memories are filled by.
    fills: u32,
}

/// What a copy left.
pub struct Left {
    pub end: CopyEnd,
    pub stale: u32,
    pub wrong: u32,
    pub beside: u32,
}

/// A copy in work.
pub struct Copying<'c> {
    controller: &'c mut Controller,
    way: Way,
    /// The fills of the memory it reads and, before it, of the one it writes.
    filled: (u32, u32),
}

/// The looks at a copy's end before it is given up: far above its milliseconds.
const LOOKS: u32 = 10_000_000;

impl Controller {
    pub fn claim(right: Right<crate::image::ForCopies>) -> Self
    where
        crate::image::ForCopies: Placed,
    {
        #[expect(
            clippy::disallowed_methods,
            reason = "the probe claims the words that the root lets go of"
        )]
        // SAFETY: the words are the root's, which lets go of them: no program transfers by
        // this controller, and the probe claims them once, by the one right of its nodes.
        // The block is volatile accesses at fixed addresses. The memory that the controller
        // writes is this module's, which is read and written by atomic words alone.
        let (channel, clock) = unsafe {
            oer_portable_machine_mmio::assume_owned::<(AxiDmaChannel0Claim, HpSysClkrstAxiDmaClaim)>(
            )
        };
        let (nodes, at) = CHAIN.share(right).into_parts();
        Self {
            channel: AxiDmaChannel0::new(channel),
            clock: HpSysClkrstAxiDma::new(clock),
            nodes,
            at,
            fills: 1,
        }
    }

    /// Fill the memories, lay the chain and start.
    pub fn start<'c>(&'c mut self, way: Way, cache: &mut L1Cache) -> Copying<'c> {
        let (from, to) = ends(way);
        let filled = (self.fills, self.fills.wrapping_add(1));
        self.fills = self.fills.wrapping_add(2);
        fill(from, filled.0);
        fill(to, filled.1);
        for line in [&BEHIND.before, &BEHIND.after] {
            // They stay written and not written back: a drop that took them would show.
            fill(core::slice::from_ref(line), filled.1);
        }
        for memory in [from, to] {
            if in_psram(memory) {
                write_back(cache, memory);
            }
        }
        // These are in the cache when the controller writes the PSRAM under them.
        let _held = words(to).take(HELD as usize).fold(0, |all, word| {
            // ORDERING: Relaxed: this hart wrote them.
            all ^ word.load(Relaxed)
        });
        self.lay(from, to);
        self.up();
        Copying {
            controller: self,
            way,
            filled,
        }
    }

    fn lay(&self, from: Memory, to: Memory) {
        let half = |memory: Memory, first: usize| {
            let pieces = memory.len() / PIECE;
            let base = address(memory);
            for step in 0..NODES {
                let Ok(at) = Index::<{ 2 * NODES }>::new(first.wrapping_add(step)) else {
                    continue;
                };
                let node = at.entry(&self.nodes);
                let last = step.wrapping_add(1) == NODES;
                let piece = u32::try_from(step.checked_rem(pieces).unwrap_or(0)).unwrap_or(0);
                let buffer = base.wrapping_add(piece.wrapping_mul(PIECE_OCTETS.into()));
                // SAFETY: the word is a cell of a node this controller owns, which no
                // reference to its value is ever made of. The PAC's own setter takes an
                // address of the DMA window alone, and this one may lie in the PSRAM, which
                // the controller reaches (ESP_IDF_4D80C1B2_S31_AXI_DMA_LL). What it names is a
                // piece of this module's memory, of atomic words.
                unsafe {
                    core::ptr::from_ref(node.buffer())
                        .cast_mut()
                        .cast::<u32>()
                        .write_volatile(buffer);
                }
                node.next().write(node.next().read().with_address(if last {
                    None
                } else {
                    at.next().map(|next| self.at.element(next))
                }));
                let control = AxiDmaDescriptorControl::default()
                    .with_size_constant::<PIECE_OCTETS>()
                    .with_owner();
                node.control().write(if first == 0 {
                    control
                        .with_length_constant::<PIECE_OCTETS>()
                        .with_suc_eof_assigned(last)
                } else {
                    control
                });
            }
        };
        half(from, 0);
        half(to, NODES);
    }

    /// The controller's clock, its reset, its channel and its start. It reaches the two
    /// memories of a copy and nothing else.
    ///
    /// SOURCE: ESP_IDF_4D80C1B2_S31_AXI_DMA_LL; ESP-IDF b30ad8ba
    /// `components/esp_hal_dma/esp32s31/include/hal/axi_dma_ll.h:31-32,156-161,290-294,401-406,
    /// 563-566`: a channel is one of memory to memory by its bit and by any of the numbers 6 to
    /// 15 in both halves, and a burst of `8 << n` octets by `n`.
    fn up(&mut self) {
        /// A number no peripheral has.
        const NOBODY: U32<6> = U32::constant::<6>();
        /// 64 octets, a line of the data cache.
        const BURST: U32<3> = U32::constant::<3>();
        /// The last octet of each memory.
        const LAST_NEAR: u32 = DMA_WINDOW.end - 1;
        const LAST_FAR: u32 = match map::PSRAM_WINDOW.end().checked_sub(1) {
            Some(last) => last,
            None => panic!("the window holds an octet"),
        };
        self.clock.set_axi_dma_bus_clock(ClockGate::Enabled);
        self.clock.set_axi_dma_module_reset(Reset::Asserted);
        self.clock.set_axi_dma_module_reset(Reset::Released);
        let channel = &mut self.channel;
        channel.modify_misc_conf(|w| {
            w.set_clk_en();
        });
        channel.modify_intr_mem_start_addr(|w| {
            w.set_access_intr_mem_start_addr(DMA_WINDOW.start);
        });
        channel.modify_intr_mem_end_addr(|w| {
            w.set_access_intr_mem_end_addr(LAST_NEAR);
        });
        channel.modify_extr_mem_start_addr(|w| {
            w.set_access_extr_mem_start_addr(map::PSRAM_WINDOW.origin());
        });
        channel.modify_extr_mem_end_addr(|w| {
            w.set_access_extr_mem_end_addr(LAST_FAR);
        });
        channel.modify_in_conf0_ch0(|w| {
            w.set_mem_trans_en_ch0()
                .set_in_burst_size_sel_ch0(BURST)
                .set_indscr_burst_en_ch0();
        });
        channel.modify_out_conf0_ch0(|w| {
            w.set_out_burst_size_sel_ch0(BURST)
                .set_outdscr_burst_en_ch0();
        });
        channel.modify_in_peri_sel_ch0(|w| {
            w.set_peri_in_sel_ch0(NOBODY);
        });
        channel.modify_out_peri_sel_ch0(|w| {
            w.set_peri_out_sel_ch0(NOBODY);
        });
        channel.modify_in_link2_ch0(|w| {
            w.set_inlink_addr_ch0(self.at.element(Index::constant::<NODES>()));
        });
        channel.modify_out_link2_ch0(|w| {
            w.set_outlink_addr_ch0(self.at.element(Index::constant::<0>()));
        });
        channel.order(Fence::MemoryThenDevice);
        channel.trigger_in_link1_ch0_inlink_start_ch0();
        channel.trigger_out_link1_ch0_outlink_start_ch0();
    }

    /// The reset, with its clock on, then no clock.
    fn down(&mut self) {
        self.clock.set_axi_dma_module_reset(Reset::Asserted);
        self.clock.set_axi_dma_module_reset(Reset::Released);
        self.clock.set_axi_dma_bus_clock(ClockGate::Disabled);
        self.channel.order(Fence::All);
    }
}

impl Copying<'_> {
    /// The octets that lie at their end: the controller gives its nodes back in turn, and
    /// `before` of them were back.
    pub fn done(&self, before: u32) -> u32 {
        let known = (before / A_PIECE) as usize;
        let back = self
            .controller
            .nodes
            .iter()
            .skip(NODES.wrapping_add(known))
            .take_while(|node| !node.control().read().owner())
            .count();
        u32::try_from(known.wrapping_add(back))
            .unwrap_or(u32::MAX)
            .saturating_mul(PIECE_OCTETS.into())
    }

    /// Whether the last octet is written.
    pub fn is_over(&self) -> bool {
        self.controller
            .channel
            .read_in_int_raw_ch0()
            .in_suc_eof_ch0_int_raw()
    }

    /// Wait for the end: the cycles from now, or none.
    pub fn wait(&self) -> Option<Ticks<HartCycles, u64>> {
        let began = cycle64();
        (0..LOOKS)
            .any(|_| self.is_over())
            .then(|| cycle64().since(began))
    }

    /// Wait for the end, take the controller down and look at what it left.
    pub fn left(self, cache: &mut L1Cache) -> Left {
        let ended = self.wait();
        let Self {
            controller,
            way,
            filled,
        } = self;
        let read = controller.channel.read_out_int_raw_ch0();
        let wrote = controller.channel.read_in_int_raw_ch0();
        let faulted = read.out_dscr_err_ch0_int_raw()
            || wrote.in_dscr_err_ch0_int_raw()
            || wrote.in_err_eof_ch0_int_raw();
        let end = match ended {
            _ if faulted => CopyEnd::Faulted,
            Some(_cycles) => CopyEnd::Whole,
            None => CopyEnd::Never,
        };
        controller.down();
        let (from, to) = ends(way);
        let mut left = Left {
            end,
            stale: 0,
            wrong: 0,
            beside: 0,
        };
        // ORDERING: Relaxed, here and below: the controller is in its reset, and the fence
        // behind it orders what it wrote before what is read.
        if in_psram(to) {
            left.stale = count(words(to).take(HELD as usize).enumerate(), |at, word| {
                word == pattern(at, filled.1)
            });
            drop_lines(cache, to);
            for line in [&BEHIND.before, &BEHIND.after] {
                let words = words(core::slice::from_ref(line)).enumerate();
                let changed = count(words, |at, word| word != pattern(at, filled.1));
                left.beside = left.beside.saturating_add(changed);
            }
        }
        left.wrong = count(words(to).enumerate(), |at, word| {
            word != pattern(copied_from(at, from.len(), to.len()), filled.0)
        });
        left
    }
}

/// The word of a memory of `from` lines that lies last at the word `at` of one of `to`
/// lines: the chain goes over both in turn, and ends at the end of both.
fn copied_from(at: usize, from: usize, to: usize) -> usize {
    const PIECE_WORDS: usize = PIECE * WORDS;
    let (piece, word) = (at / PIECE_WORDS, at % PIECE_WORDS);
    let node = NODES.wrapping_sub(to / PIECE).wrapping_add(piece);
    let piece = node.checked_rem(from / PIECE).unwrap_or(0);
    piece.wrapping_mul(PIECE_WORDS).wrapping_add(word)
}

const _: () = {
    if !NODES.is_multiple_of(FAR) || !NODES.is_multiple_of(NEAR) {
        panic!("a chain ends at the end of each memory");
    }
};

fn count(
    words: impl Iterator<Item = (usize, &'static AtomicU32)>,
    is: impl Fn(usize, u32) -> bool,
) -> u32 {
    // ORDERING: Relaxed: the controller is in its reset, and the fence behind it orders what
    // it wrote before what is read.
    let found = words
        .filter(|(at, word)| is(*at, word.load(Relaxed)))
        .count();
    u32::try_from(found).unwrap_or(u32::MAX)
}

/// Have the cache do one work, and call `meanwhile` until it ends: the cycles, or none where
/// the engine did not take it or did not end.
fn run<W: CacheWork>(
    cache: &mut L1Cache,
    work: W,
    mut meanwhile: impl FnMut(),
) -> Option<Ticks<HartCycles>> {
    let began = cycle32();
    let idle = cache.sync_engine().idle().ok()?;
    let mut running = idle.over(work).start().ok()?;
    for _ in 0..LOOKS {
        running = match running.ended() {
            Ok(_work) => return Some(cycle32().since(began)),
            Err(running) => running,
        };
        meanwhile();
    }
    None
}

fn write_back(cache: &mut L1Cache, memory: Memory) -> Option<Ticks<HartCycles>> {
    let lines = Lines::cover(address(memory), octets(memory)).ok()?;
    run(cache, WriteBack(lines), || {})
}

/// The lines of `memory` as the cache's owner gives them up.
fn given_up(memory: Memory) -> Option<Discarded> {
    // SAFETY: the memory is this module's, in a static of atomic words, so its bytes may be
    // written behind a shared reference; a `Line` is as large and as aligned as one of its
    // own and any bytes are one. This task alone reaches it, and holds no reference into it
    // but the ones it reads words by, none of which is used before the work's end.
    let lines = unsafe {
        core::slice::from_raw_parts_mut(memory.as_ptr().cast_mut().cast::<Line>(), memory.len())
    };
    Discarded::new(lines).ok()
}

fn drop_lines(cache: &mut L1Cache, memory: Memory) -> Option<Ticks<HartCycles>> {
    run(cache, given_up(memory)?, || {})
}

/// The loads beside the cache's works so far: a run goes on where the one before ended, so
/// that none finds the lines of another's in the cache.
static LOADS: AtomicU32 = AtomicU32::new(0);

/// `done`: the words; `loads.reads`: those that differ; `least_cycles`, `longest_cycles`: the first of
/// them and what it holds; `loads.cycles`: the cycles of the write-back.
#[expect(unsafe_code, reason = "a measure, not merged")]
fn at_the_end(cache: &mut L1Cache, work: Work, number: u32) -> Kept {
    const PIECE: u32 = 16_384;
    let end = oer_soc_espressif_esp32s31_platform_layout::LAYOUT
        .psram
        .end();
    let start = end - 4 * PIECE;
    let mut kept = Kept {
        done: 0,
        least_cycles: 0,
        longest_cycles: 0,
        loads: WalkBy {
            reads: 0,
            longest_cycles: 0,
            cycles: 0,
        },
    };
    let mut at = start;
    while at < end {
        let word: *mut u32 = core::ptr::with_exposed_provenance_mut(at as usize);
        let due = at.wrapping_mul(0x9e37_79b1) ^ number;
        if matches!(work, Work::Compare) {
            // SAFETY: a measure: a mapped word of the PSRAM behind the program.
            let read = unsafe { word.read_volatile() };
            if read != due {
                if kept.loads.reads == 0 {
                    kept.least_cycles = at;
                    kept.longest_cycles = read;
                }
                kept.loads.reads += 1;
            }
        } else {
            // SAFETY: as above; nobody else has it.
            unsafe { word.write_volatile(due) }
        }
        kept.done += 1;
        at += 4;
    }
    if matches!(work, Work::Keep) {
        for piece in 0..4 {
            if let Some(took) = Lines::cover(start + piece * PIECE, PIECE)
                .ok()
                .and_then(|lines| run(cache, WriteBack(lines), || {}))
            {
                kept.loads.cycles += u64::from(took.count());
                kept.loads.longest_cycles += 1;
            }
        }
    }
    kept
}

/// The cache's work over the first `octets` of the memory behind it, [`UPKEEPS`] times, each
/// over lines it holds.
pub fn upkeep(cache: &mut L1Cache, work: Work, asked: u32, hart0: Other) -> Kept {
    if matches!(work, Work::Keep | Work::KeepInTheCache | Work::Compare) {
        return at_the_end(cache, work, asked);
    }
    let lines = asked.min(MOST_KEPT) as usize / A_LINE;
    let memory = BEHIND.to.get(..lines).unwrap_or_default();
    let mut kept = Kept {
        done: 0,
        least_cycles: u32::MAX,
        longest_cycles: 0,
        loads: WalkBy {
            reads: 0,
            longest_cycles: 0,
            cycles: 0,
        },
    };
    for of in 0..UPKEEPS {
        fill(memory, of);
        if !matches!(work, Work::WriteBackWritten) {
            write_back(cache, memory);
        }
        let mut meanwhile = || {
            if matches!(hart0, Other::Walks) {
                // ORDERING: Relaxed: this task alone counts by it.
                let took = misses::load(LOADS.fetch_add(1, Relaxed)).count();
                kept.loads.reads = kept.loads.reads.wrapping_add(1);
                kept.loads.longest_cycles = kept.loads.longest_cycles.max(took);
                kept.loads.cycles = kept.loads.cycles.wrapping_add(took.into());
            }
        };
        let took = match work {
            // As many looks at the engine as a work of that length has, about.
            Work::None => {
                let began = cycle32();
                for _ in 0..lines {
                    let _idle = cache.sync_engine().idle().is_ok();
                    meanwhile();
                }
                Some(cycle32().since(began))
            }
            Work::WriteBackWritten | Work::WriteBackClean => {
                Lines::cover(address(memory), octets(memory))
                    .ok()
                    .and_then(|lines| run(cache, WriteBack(lines), &mut meanwhile))
            }
            Work::Drop => given_up(memory).and_then(|given| run(cache, given, &mut meanwhile)),
            Work::Keep | Work::KeepInTheCache | Work::Compare => None,
        };
        if let Some(took) = took {
            kept.done = kept.done.saturating_add(1);
            kept.least_cycles = kept.least_cycles.min(took.count());
            kept.longest_cycles = kept.longest_cycles.max(took.count());
        }
    }
    kept
}
