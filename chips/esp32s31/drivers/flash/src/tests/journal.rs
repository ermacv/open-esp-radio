//! The driver over the journal of register accesses: both controllers
//! and the keeper's word placed in it, the command port's model behind
//! `SPI1`, and the controllers' reset as the stand showed it. The words
//! a test starts from and expects are the stand's.
//!
//! SOURCE(esp32s31): stand run
//! `research/711-spi0-reset-run-2026-12-21.md` §10 (board s31-c): the
//! words the vendor's loader leaves, the words after the flash
//! controller's reset, and the flash MMU kept across it; the record of
//! tasks/711, Q-E1 (the same board): `CACHE_FCTRL` and the MMU's page
//! before and after the reset; and tasks/709, PR 6 (three boards): the
//! timing words at the bootstrap's entry.

use core::cell::Cell;
use std::{vec, vec::Vec};

use oer_chips_esp32s31_ip_hp_sys_clkrst_block::{BootClocks, ClockGate, FlashClock, Reset};
use oer_chips_esp32s31_ip_spi_mem_c_block::{EntryIndex, FlashController, PHYSICAL_PAGES, Page};
use oer_chips_esp32s31_ip_spi1_mem_c_block::FlashCommandPort;
use oer_chips_esp32s31_ip_spi1_mem_c_model::{CommandPort as PortModel, Completion, DATA_WORDS};
use oer_chips_esp32s31_pac::{
    hp_sys_clkrst::{HpSysClkrstBootClock, flash_ctrl0},
    instances,
    spi_mem_c::{
        Spi0Flash, mmu_item_content, spi_mem_cache_fctrl, spi_mem_clock, spi_mem_ctrl,
        spi_mem_ctrl2, spi_mem_din_mode, spi_mem_din_num, spi_mem_mmu_item_index,
        spi_mem_mmu_power_ctrl, spi_mem_rd_status, spi_mem_timing_cali, spi_mem_user,
        spi_mem_user1, spi_mem_user2, spi_smem_axi_addr_ctrl,
    },
    spi1_mem_c::{self as spi1_words, Spi1Flash},
};
use oer_chips_esp32s31_testing_models::regions;
use oer_chips_family_boot::{
    Access, BootFailure, FlashFailure, WaitFailure,
    cache::{FetchSuspendRegisters, SuspendWaits},
    flash::{
        FlashGeometry, FlashStart, FlashTiming, StartOwners, TUNING_PAGE_BYTES,
        TUNING_SCRATCH_WORDS, TakeWaits, TuningOwners, TuningRegion, TuningWaits, Words, XipWindow,
        take, tune,
    },
    mmu::{self, MmuFailure, MmuRegisters, MmuWindow},
    wait::{BootDeadline, BootWait},
};
use oer_portable_address_space::Offset;
use oer_portable_bounded::bits::U32;
use oer_portable_mmio::{Block, hook::Hooked};
use oer_portable_time::Duration;
use oer_portable_time_virtual::VirtualClock;
use oer_tools_test_journal::{
    Access as Entry, Answers, Direction, JournalBlock, JournalLog, Read, Region, Width, Write,
    offset,
};

use crate::{BootReader, Flash, InputTiming, WINDOW};

use super::Ticking;

const SPI0: Region = regions::spi0::REGION;
const SPI1: Region = regions::spi1::REGION;
const KEEPER: Region = regions::hp_sys_clkrst::REGION;

/// The flash's words: each its own index, scrambled.
fn flash_word(index: u32) -> u32 {
    index.wrapping_mul(0x9e37_79b9) ^ 0x5a5a_5a5a
}

/// SPI0's words after the controller's reset, by byte offset; every
/// other word of the controller reads 0, and the MMU's two words are
/// kept.
fn spi0_reset() -> Vec<Option<u32>> {
    let mut words = vec![0_u32; instances::spi0::SIZE / 4];
    words[spi_mem_ctrl::OFFSET / 4] = 0x802c_200c;
    words[spi_mem_user1::OFFSET / 4] = 0x5c00_0047;
    words[spi_mem_user2::OFFSET / 4] = 0x7000_0000;
    words[spi_mem_clock::OFFSET / 4] = 0x0003_0103;
    words[spi_mem_ctrl2::OFFSET / 4] = 0x2c00;
    words[spi_mem_cache_fctrl::OFFSET / 4] = 0xc000_0000;
    words[spi_mem_mmu_power_ctrl::OFFSET / 4] = 0x1320_0000;
    let mut view = Spi0Flash::host(&mut words).expect("host memory holds it");
    view.modify_spi_mem_ctrl2(|w| {
        w.set_spi_mem_cs_setup_time(U32::constant::<1>())
            .set_spi_mem_cs_hold_time(U32::constant::<1>());
    });
    view.modify_spi_mem_timing_cali(|w| {
        w.set_spi_mem_timing_clk_ena();
    });
    let mut reset: Vec<Option<u32>> = words.into_iter().map(Some).collect();
    for kept in [mmu_item_content::OFFSET, spi_mem_mmu_item_index::OFFSET] {
        reset[kept / 4] = None;
    }
    reset
}

/// Whether `word`, the keeper's flash word, holds both of the flash
/// controller's resets asserted.
fn asserted(word: u32) -> bool {
    let mut words = vec![0_u32; instances::hp_sys_clkrst::SIZE / 4];
    words[flash_ctrl0::OFFSET / 4] = word;
    let resets = BootClocks::new(HpSysClkrstBootClock::host(&mut words).expect("host memory"))
        .flash_controller_resets();
    resets.axi.state == Reset::Asserted && resets.apb.state == Reset::Asserted
}

/// Whether `word`, SPI0's `CACHE_FCTRL`, closes the interface.
fn closes(word: u32) -> bool {
    let mut words = vec![0_u32; instances::spi0::SIZE / 4];
    words[spi_mem_cache_fctrl::OFFSET / 4] = word;
    Spi0Flash::host(&mut words)
        .expect("host memory")
        .read_spi_mem_cache_fctrl()
        .spi_close_axi_inf_en()
}

/// How SPI0's transfers end once its interface is closed; while it is
/// open one always runs.
#[derive(Clone, Copy)]
enum Transfers {
    /// The idle flag reads set from the read after so many busy ones.
    EndAfterReads(u32),
    /// They never end.
    Never,
}

/// The flash's two controllers, the keeper's reset of them and the flash
/// behind the command port.
struct Stand {
    /// How SPI0's transfers end.
    transfers: Cell<Transfers>,
    /// The idle flag's busy reads left, `None` while the interface is
    /// open.
    draining: Cell<Option<u32>>,
    port: PortModel,
    /// SPI0's words the reset gave and nothing wrote since.
    spi0: Vec<Cell<Option<u32>>>,
    /// Whether the keeper's word holds the resets asserted.
    asserted: Cell<bool>,
    /// The resets pulsed so far.
    pulses: Cell<u32>,
}

impl Stand {
    fn new() -> Self {
        Self {
            transfers: Cell::new(Transfers::EndAfterReads(2)),
            draining: Cell::new(None),
            port: PortModel::new(SPI1, Completion::AfterBusyReads(1)),
            spi0: (0..instances::spi0::SIZE / 4)
                .map(|_| Cell::new(None))
                .collect(),
            asserted: Cell::new(false),
            pulses: Cell::new(0),
        }
    }
}

impl Answers for Stand {
    fn written(&self, write: &Write) {
        if write.region == KEEPER && write.offset == offset!(flash_ctrl0::OFFSET) {
            let now = asserted(write.word);
            if self.asserted.get() && !now {
                // The release: both controllers hold their reset values,
                // SPI0's interface closed among them.
                self.draining.set(Some(0));
                self.port.reset();
                for (word, reset) in self.spi0.iter().zip(spi0_reset()) {
                    if reset.is_some() {
                        word.set(reset);
                    }
                }
                self.pulses.set(self.pulses.get() + 1);
            }
            self.asserted.set(now);
        }
        if write.region == SPI0 && write.offset == offset!(spi_mem_cache_fctrl::OFFSET) {
            self.draining.set(match self.transfers.get() {
                _ if !closes(write.word) => None,
                Transfers::EndAfterReads(reads) => Some(reads),
                Transfers::Never => Some(u32::MAX),
            });
        }
        if write.region == SPI0
            && let Some(word) = self.spi0.get(write.offset.get() as usize / 4)
        {
            word.set(None);
        }
        if let Some(started) = self.port.written(write) {
            let mut input = [0; DATA_WORDS];
            for (word, index) in input.iter_mut().zip(started.address / 4..) {
                *word = flash_word(index);
            }
            self.port.load(Some(input));
        }
    }

    fn answer(&self, read: &Read) -> u32 {
        if let Some(word) = self.port.answer(read) {
            return word;
        }
        if read.region == SPI0 && read.offset == offset!(spi_smem_axi_addr_ctrl::OFFSET) {
            let idle = 1_u32 << spi_smem_axi_addr_ctrl::SPI_ALL_AXI_TRANS_AFIFO_EMPTY_START;
            return match self.draining.get() {
                Some(0) => idle,
                Some(u32::MAX) | None => 0,
                Some(left) => {
                    self.draining.set(Some(left - 1));
                    0
                }
            };
        }
        if read.region == SPI0
            && let Some(word) = self
                .spi0
                .get(read.offset.get() as usize / 4)
                .and_then(Cell::get)
        {
            return word;
        }
        read.written()
    }
}

/// The journal with its three blocks placed.
struct Board {
    log: JournalLog<Stand>,
    spi0: JournalBlock,
    spi1: JournalBlock,
    keeper: JournalBlock,
}

type Placed<'a> = Hooked<'a, JournalLog<Stand>>;

/// The flash clock the vendor's loader leaves: the CPU PLL divided by
/// four.
const LOADER_CLOCK: FlashClock = FlashClock {
    system: ClockGate::Enabled,
    pll: ClockGate::Enabled,
    core: ClockGate::Enabled,
    source: U32::constant::<2>(),
    divider: 3,
};

/// The flash clock the ROM leaves, the take's: the crystal undivided.
const START_CLOCK: FlashClock = FlashClock {
    source: U32::constant::<0>(),
    divider: 0,
    ..LOADER_CLOCK
};

/// The writes of the driver's one set-up, in their order: the close, the
/// pulse, SPI0's words, SPI1's, the one latch and the open.
const SET_UP_WRITES: [(Region, usize); 18] = [
    (SPI0, spi_mem_cache_fctrl::OFFSET),
    (KEEPER, flash_ctrl0::OFFSET),
    (KEEPER, flash_ctrl0::OFFSET),
    (SPI0, spi_mem_ctrl::OFFSET),
    (SPI0, spi_mem_user::OFFSET),
    (SPI0, spi_mem_user1::OFFSET),
    (SPI0, spi_mem_user2::OFFSET),
    (SPI0, spi_mem_clock::OFFSET),
    (SPI0, spi_mem_ctrl2::OFFSET),
    (SPI0, spi_mem_mmu_power_ctrl::OFFSET),
    (SPI0, spi_mem_din_mode::OFFSET),
    (SPI0, spi_mem_din_num::OFFSET),
    (SPI0, spi_mem_timing_cali::OFFSET),
    (SPI0, spi_mem_cache_fctrl::OFFSET),
    (SPI1, spi1_words::clock::OFFSET),
    (SPI1, spi1_words::timing_cali::OFFSET),
    (SPI0, spi_mem_timing_cali::OFFSET),
    (SPI0, spi_mem_cache_fctrl::OFFSET),
];

/// SPI0's set-up words as the loader leaves them, which the driver's
/// set-up writes.
const SET_UP_WORDS: [(usize, u32); 11] = [
    (spi_mem_cache_fctrl::OFFSET, 0x4000_0005),
    (spi_mem_mmu_power_ctrl::OFFSET, 0x1320_0010),
    (spi_mem_din_mode::OFFSET, 0),
    (spi_mem_din_num::OFFSET, 0),
    (spi_mem_ctrl::OFFSET, 0x00ac_200c),
    (spi_mem_user::OFFSET, 0x2000_00c0),
    (spi_mem_user1::OFFSET, 0x6c00_0041),
    (spi_mem_user2::OFFSET, 0x7000_00bb),
    (spi_mem_rd_status::OFFSET, 0),
    (spi_mem_clock::OFFSET, 0x8000_0000),
    (spi_mem_ctrl2::OFFSET, 0x2c00),
];

impl Board {
    /// The words as the vendor's loader leaves them, with `clock` the
    /// flash clock.
    fn after_the_loader(clock: FlashClock) -> Self {
        let mut log = JournalLog::new(Stand::new());
        let spi0 = log.block(SPI0, 0);
        let spi1 = log.block(SPI1, 0);
        let keeper = log.block(KEEPER, 0);
        let board = Self {
            log,
            spi0,
            spi1,
            keeper,
        };
        for (offset, word) in SET_UP_WORDS {
            board.write(board.spi0, offset, word);
        }
        board.spi0_view().modify_spi_mem_timing_cali(|w| {
            w.set_spi_mem_timing_clk_ena();
        });
        for (offset, word) in [
            (spi1_words::ctrl::OFFSET, 0x00ac_200c),
            (spi1_words::clock::OFFSET, 0x8000_0000),
            (spi1_words::user::OFFSET, 0x8000_0000),
            (spi1_words::user1::OFFSET, 0x5c00_0007),
            (spi1_words::user2::OFFSET, 0x7000_0000),
            (spi1_words::timing_cali::OFFSET, 0),
        ] {
            board.write(board.spi1, offset, word);
        }
        board.keeper().set_flash_clock(clock);
        board
    }

    /// The words a tuning leaves, as the probe's record of this board
    /// reads them after the bootstrap's.
    fn tuned(&self) {
        self.write(self.spi0, spi_mem_din_mode::OFFSET, 0x0249_2492);
        self.write(self.spi0, spi_mem_din_num::OFFSET, 0x0001_5555);
        self.spi0_view().modify_spi_mem_timing_cali(|w| {
            w.set_spi_mem_timing_cali()
                .set_spi_mem_extra_dummy_cyclelen(U32::constant::<2>());
        });
        self.write(self.spi1, spi1_words::timing_cali::OFFSET, 0x0000_000a);
    }

    fn write(&self, memory: JournalBlock, offset: usize, word: u32) {
        let offset = Offset::of_usize(offset).expect("a block's offset");
        self.log.write_at(memory, offset, Width::Word, word);
    }

    /// The word at `offset` of `memory` as a read finds it now, unrecorded.
    fn word(&self, memory: JournalBlock, offset: usize) -> u32 {
        let offset = Offset::of_usize(offset).expect("a block's offset");
        self.log.sample(memory, offset, Width::Word)
    }

    fn spi0_view(&self) -> Spi0Flash<Placed<'_>> {
        Spi0Flash::new(Block::hooked(&self.log, self.spi0).expect("the words"))
    }

    fn flash(&self) -> Flash<Placed<'_>, Placed<'_>> {
        Flash::new(
            FlashController::new(self.spi0_view()),
            FlashCommandPort::new(Spi1Flash::new(
                Block::hooked(&self.log, self.spi1).expect("the words"),
            )),
        )
    }

    fn keeper(&self) -> BootClocks<Placed<'_>> {
        BootClocks::new(HpSysClkrstBootClock::new(
            Block::hooked(&self.log, self.keeper).expect("the words"),
        ))
    }

    /// The writes made from the journal's entry `from` on: each one's
    /// region and byte offset.
    fn writes(&self, from: usize) -> Vec<(Region, usize)> {
        self.written(from)
            .into_iter()
            .map(|(region, offset, _)| (region, offset))
            .collect()
    }

    /// The writes made from the journal's entry `from` on: each one's
    /// region, byte offset and word.
    fn written(&self, from: usize) -> Vec<(Region, usize, u32)> {
        self.log
            .accesses()
            .iter()
            .skip(from)
            .filter(|access| access.direction == Direction::Write)
            .map(|access: &Entry| (access.region, access.offset.get() as usize, access.value))
            .collect()
    }

    fn entries(&self) -> usize {
        self.log.accesses().len()
    }

    /// SPI0's set-up words read as the loader leaves them.
    fn assert_set_up(&self) {
        for (offset, word) in SET_UP_WORDS {
            assert_eq!(
                self.word(self.spi0, offset),
                word,
                "SPI0's word at {offset:#x}"
            );
        }
        assert_eq!(
            self.word(self.spi1, spi1_words::clock::OFFSET),
            0x8000_0000,
            "SPI1's clock"
        );
        let timing = self.spi0_view().read_spi_mem_timing_cali();
        assert!(timing.spi_mem_timing_clk_ena() && !timing.spi_mem_timing_cali());
        assert_eq!(timing.spi_mem_extra_dummy_cyclelen().get(), 0);
        assert_eq!(
            self.word(self.spi1, spi1_words::timing_cali::OFFSET),
            0,
            "SPI1's timing"
        );
    }
}

/// The cache's fetch, whose suspension ends at once: every idle flag reads
/// idle and the freeze's done flag follows the freeze.
#[derive(Default)]
struct Fetch {
    bus: Bus,
    frozen: bool,
    suspensions: usize,
}

/// The instruction fetch's bus.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Bus {
    #[default]
    Open,
    Shut,
}

impl FetchSuspendRegisters for Fetch {
    fn shut_fetch(&mut self, _: Access<'_>, shut: bool) {
        self.bus = if shut { Bus::Shut } else { Bus::Open };
        if shut {
            self.suspensions += 1;
        }
    }
    fn autoload_enabled(&self, _: Access<'_>) -> bool {
        false
    }
    fn set_autoload(&mut self, _: Access<'_>, _: bool) {}
    fn autoload_done(&self, _: Access<'_>) -> bool {
        true
    }
    fn preload_done(&self, _: Access<'_>) -> bool {
        true
    }
    fn sync_done(&self, _: Access<'_>) -> bool {
        true
    }
    fn lock_done(&self, _: Access<'_>) -> bool {
        true
    }
    fn select_freeze_mode_zero(&mut self, _: Access<'_>) {}
    fn set_freeze(&mut self, _: Access<'_>, frozen: bool) {
        self.frozen = frozen;
    }
    fn freeze_done(&self, _: Access<'_>) -> bool {
        self.frozen
    }
}

const fn wait(name: &'static str) -> BootWait {
    match BootWait::new(name, Duration::from_micros(50)) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
}

const SUSPEND: SuspendWaits = SuspendWaits {
    autoload: wait("icache-autoload"),
    preload: wait("icache-preload"),
    sync: wait("cache-sync-idle"),
    lock: wait("cache-lock-idle"),
    freeze: wait("icache-freeze"),
    thaw: wait("icache-thaw"),
};

const TAKE: TakeWaits = TakeWaits {
    suspend: SUSPEND,
    idle: wait("flash-idle"),
};

fn budget() -> oer_chips_family_boot::wait::BootBudget {
    oer_chips_family_boot::wait::BootBudget::below(
        Duration::from_millis(500),
        Duration::from_secs(9),
    )
    .expect("below")
}

fn take_on(board: &Board, fetch: &mut Fetch) -> FlashStart {
    try_take_on(board, fetch).expect("the fetch suspends and the controllers rest")
}

fn try_take_on(board: &Board, fetch: &mut Fetch) -> Result<FlashStart, BootFailure> {
    let virtual_clock = VirtualClock::new();
    let ticking = Ticking(&virtual_clock);
    let deadline = BootDeadline::start(&ticking, budget());
    take(
        StartOwners {
            flash: &mut board.flash(),
            keeper: &mut board.keeper(),
            cache: fetch,
        },
        TAKE,
        &deadline,
    )
}

#[test]
fn a_take_after_the_vendor_s_loader_keeps_the_controllers_and_writes_the_keeper_s_clock_alone() {
    let board = Board::after_the_loader(LOADER_CLOCK);
    let mut fetch = Fetch::default();
    let from = board.entries();
    assert_eq!(
        take_on(&board, &mut fetch),
        FlashStart {
            controllers: Words::Equal,
            clock: Words::Differs,
        }
    );
    assert_eq!(
        board.writes(from),
        [(KEEPER, flash_ctrl0::OFFSET)],
        "one write, the keeper's flash clock"
    );
    assert_eq!(board.keeper().flash_clock(), START_CLOCK);
    assert_eq!(board.log.answers().pulses.get(), 0, "no reset");
    assert_eq!((fetch.suspensions, fetch.bus), (1, Bus::Open));
    let from = board.entries();
    assert_eq!(
        take_on(&board, &mut fetch),
        FlashStart {
            controllers: Words::Equal,
            clock: Words::Equal,
        },
        "a second take"
    );
    assert_eq!(board.writes(from), []);
    assert_eq!(fetch.suspensions, 1, "a take that keeps suspends nothing");
}

#[test]
fn a_take_that_finds_either_controller_otherwise_resets_both_and_sets_both_up() {
    for (name, leave) in [
        (
            "the ROM's chip-select times on SPI0",
            (|board| {
                // The ROM: setup 1 and hold 2.
                board.spi0_view().modify_spi_mem_ctrl2(|w| {
                    w.set_spi_mem_cs_setup_time(U32::constant::<1>())
                        .set_spi_mem_cs_hold_time(U32::constant::<2>());
                });
            }) as fn(&Board),
        ),
        ("a divided clock on SPI1", |board| {
            board.write(board.spi1, spi1_words::clock::OFFSET, 0x0003_0103);
        }),
        ("the timing of a tuning before", Board::tuned),
        ("an input's delay on SPI0 alone", |board| {
            board.write(board.spi0, spi_mem_din_mode::OFFSET, 0x0249_2492);
        }),
        ("the extra dummy on SPI1 alone", |board| {
            board.write(board.spi1, spi1_words::timing_cali::OFFSET, 0x0000_000a);
        }),
        ("the MMU's pages of the reset", |board| {
            board.write(board.spi0, spi_mem_mmu_power_ctrl::OFFSET, 0x1320_0000);
        }),
        ("the interface closed", |board| {
            board.write(board.spi0, spi_mem_cache_fctrl::OFFSET, 0xc000_0005);
        }),
    ] {
        let board = Board::after_the_loader(START_CLOCK);
        leave(&board);
        // An entry of the flash MMU, which the reset keeps.
        {
            let mut flash = board.flash();
            assert_eq!(
                mmu::map(
                    &mut flash,
                    WINDOW.virtual_base() + 0x3_0000,
                    0x7_0000,
                    0x1_0000,
                )
                .map(|mapped| mapped.len),
                Ok(0x1_0000),
                "the entry is free"
            );
        }
        let mut fetch = Fetch::default();
        let from = board.entries();
        assert_eq!(
            take_on(&board, &mut fetch),
            FlashStart {
                controllers: Words::Differs,
                clock: Words::Equal,
            },
            "{name}"
        );
        // The keeper's clock, already the start's, is not written.
        assert_eq!(board.writes(from), SET_UP_WRITES, "{name}");
        the_reset_waits_for_the_controller_at_rest_and_the_open_is_last(&board, from);
        assert_eq!(board.log.answers().pulses.get(), 1, "one pulse");
        assert!(!board.log.answers().asserted.get(), "the resets released");
        assert_eq!((fetch.suspensions, fetch.bus), (1, Bus::Open));
        board.assert_set_up();
        // The MMU's entry is as it was mapped.
        assert_eq!(
            board
                .flash()
                .controller
                .read_entry(EntryIndex::constant::<3>())
                .map(Page::get),
            Some(7),
            "{name}"
        );

        let from = board.entries();
        assert_eq!(
            take_on(&board, &mut fetch),
            FlashStart {
                controllers: Words::Equal,
                clock: Words::Equal,
            },
            "a second take"
        );
        assert_eq!(board.writes(from), []);
    }
}

/// In the journal from `from` on: the interface closed, then the idle flag
/// read until it is set, then the pulse; no word written between the close
/// and the pulse, the flag not read again after it, and the interface open
/// by the last write to a controller alone.
fn the_reset_waits_for_the_controller_at_rest_and_the_open_is_last(board: &Board, from: usize) {
    let flag = (SPI0, spi_smem_axi_addr_ctrl::OFFSET);
    let interface = (SPI0, spi_mem_cache_fctrl::OFFSET);
    let entries: Vec<Entry> = board.log.accesses().into_iter().skip(from).collect();
    let place = |entry: &Entry| (entry.region, entry.offset.get() as usize);
    let steps: Vec<(Direction, (Region, usize), u32)> = entries
        .iter()
        .filter(|entry| entry.direction == Direction::Write || place(entry) == flag)
        .map(|entry| (entry.direction, place(entry), entry.value))
        .collect();
    let close = steps
        .iter()
        .position(|&(direction, place, word)| {
            direction == Direction::Write && place == interface && closes(word)
        })
        .expect("the interface is closed");
    let idle = 1_u32 << spi_smem_axi_addr_ctrl::SPI_ALL_AXI_TRANS_AFIFO_EMPTY_START;
    assert_eq!(
        steps[close + 1..close + 5],
        [
            (Direction::Read, flag, 0),
            (Direction::Read, flag, 0),
            (Direction::Read, flag, idle),
            (
                Direction::Write,
                (KEEPER, flash_ctrl0::OFFSET),
                steps[close + 4].2
            ),
        ],
        "two busy reads, the idle one, then the pulse"
    );
    assert!(asserted(steps[close + 4].2), "the pulse's first write");
    assert!(
        !steps[close + 5..]
            .iter()
            .any(|&(_, place, _)| place == flag),
        "no wait after the pulse"
    );
    let opens: Vec<usize> = steps
        .iter()
        .enumerate()
        .skip(close)
        .filter(|&(_, &(_, place, word))| place == interface && !closes(word))
        .map(|(index, _)| index)
        .collect();
    let last = steps
        .iter()
        .rposition(|&(direction, (region, _), _)| direction == Direction::Write && region != KEEPER)
        .expect("a controller is written");
    assert_eq!(opens, [last], "opened once, by the last write");
}

#[test]
fn a_controller_that_never_comes_to_rest_is_not_reset_and_its_interface_is_open_again() {
    // The take: it finds the ROM's chip-select times and another clock.
    let board = Board::after_the_loader(LOADER_CLOCK);
    board.spi0_view().modify_spi_mem_ctrl2(|w| {
        w.set_spi_mem_cs_setup_time(U32::constant::<1>());
    });
    board.log.answers().transfers.set(Transfers::Never);
    let found = board.word(board.spi0, spi_mem_ctrl2::OFFSET);
    let mut fetch = Fetch::default();
    let from = board.entries();
    assert_eq!(
        try_take_on(&board, &mut fetch),
        Err(BootFailure::Wait(WaitFailure::TimedOut("flash-idle")))
    );
    let interface = (SPI0, spi_mem_cache_fctrl::OFFSET);
    assert_eq!(
        board.written(from),
        [
            (interface.0, interface.1, 0xc000_0005),
            (interface.0, interface.1, 0x4000_0005),
        ],
        "closed, and opened as it was; nothing else, the clock neither"
    );
    assert_eq!(board.log.answers().pulses.get(), 0, "no reset");
    assert_eq!(board.word(board.spi0, spi_mem_ctrl2::OFFSET), found);
    assert_eq!(board.keeper().flash_clock(), LOADER_CLOCK);
    assert_eq!((fetch.suspensions, fetch.bus), (1, Bus::Open));
    // Once its transfers end, the same take sets it up.
    board
        .log
        .answers()
        .transfers
        .set(Transfers::EndAfterReads(2));
    assert_eq!(take_on(&board, &mut fetch).controllers, Words::Differs);
    board.assert_set_up();

    // The sweep's way back.
    let board = Board::after_the_loader(START_CLOCK);
    board.log.answers().transfers.set(Transfers::Never);
    let mut fetch = Fetch::default();
    let from = board.entries();
    assert_eq!(
        sweep_on(&board, &mut fetch),
        Err(BootFailure::Wait(WaitFailure::TimedOut("flash-idle")))
    );
    let writes = board.written(from);
    assert_eq!(
        writes[writes.len() - 2..],
        [
            (interface.0, interface.1, 0xc000_0005),
            (interface.0, interface.1, 0x4000_0005),
        ]
    );
    assert_eq!(board.log.answers().pulses.get(), 0, "no reset");
    assert_ne!(
        board.keeper().flash_clock(),
        START_CLOCK,
        "the clock stays at the sweep's"
    );
    assert_eq!(fetch.bus, Bus::Open, "fetch runs again");
}

/// An XIP window that reads every word otherwise than the flash holds it.
struct Corrupted;

impl XipWindow for Corrupted {
    fn word(&self, index: usize) -> Result<u32, FlashFailure> {
        // A word past 32 bits reads as the region's last: no such index
        // is asked.
        let index = u32::try_from(index).unwrap_or(u32::MAX);
        Ok(!flash_word((REGION.physical_start / 4).wrapping_add(index)))
    }
}

const REGION: TuningRegion = TuningRegion {
    physical_start: 0x2_0000,
    virtual_start: 0x4202_0000,
    bytes: 16 * TUNING_PAGE_BYTES,
};

const fn candidate<const MODE: u32, const NUM: u32, const DUMMY: u32>() -> InputTiming {
    InputTiming {
        din_mode: U32::constant::<MODE>(),
        din_num: U32::constant::<NUM>(),
        extra_dummy: U32::constant::<DUMMY>(),
    }
}

const TIMINGS: [InputTiming; 12] = [
    candidate::<2, 0, 1>(),
    candidate::<0, 0, 0>(),
    candidate::<2, 2, 2>(),
    candidate::<2, 1, 2>(),
    candidate::<2, 0, 2>(),
    candidate::<0, 0, 1>(),
    candidate::<2, 2, 3>(),
    candidate::<2, 1, 3>(),
    candidate::<2, 0, 3>(),
    candidate::<0, 0, 2>(),
    candidate::<2, 2, 4>(),
    candidate::<2, 1, 4>(),
];

/// A sweep on `board` in which every candidate reads the flash's prefix
/// through the command port, and none reads its page through the cache.
fn sweep_on(board: &Board, fetch: &mut Fetch) -> Result<FlashTiming, BootFailure> {
    let virtual_clock = VirtualClock::new();
    let ticking = Ticking(&virtual_clock);
    let deadline = BootDeadline::start(&ticking, budget());
    let mut scratch = vec![0; TUNING_SCRATCH_WORDS];
    tune::<BootReader<Placed<'_>>, _, _, _, _, _>(
        TuningOwners {
            flash: &mut board.flash(),
            keeper: &mut board.keeper(),
            cache: fetch,
            xip: &Corrupted,
        },
        FlashGeometry {
            capacity: 16 * 1024 * 1024,
        },
        REGION,
        &TIMINGS,
        &mut scratch,
        TuningWaits {
            command: wait("flash-command"),
            take: TAKE,
        },
        &deadline,
    )
}

#[test]
fn a_sweep_that_fails_resets_the_controllers_sets_both_up_and_writes_the_start_s_clock() {
    let board = Board::after_the_loader(START_CLOCK);
    let mut fetch = Fetch::default();
    let from = board.entries();
    assert_eq!(
        sweep_on(&board, &mut fetch),
        Err(BootFailure::Flash(FlashFailure::NoStableWindow))
    );
    assert_eq!(fetch.bus, Bus::Open, "fetch runs again");
    sweep_steps_keep_their_source_s_order(&board.written(from));
    // The way back is the take's set-up after one reset, then the
    // start's clock: the last writes of the run.
    let writes = board.writes(from);
    let (clock, before) = writes.split_last().expect("the run writes");
    assert_eq!(*clock, (KEEPER, flash_ctrl0::OFFSET));
    assert!(before.ends_with(&SET_UP_WRITES), "{before:?}");
    the_reset_waits_for_the_controller_at_rest_and_the_open_is_last(&board, from);
    assert_eq!(board.log.answers().pulses.get(), 1, "one pulse");
    assert_eq!(board.keeper().flash_clock(), START_CLOCK);
    // The set-up's words, with nothing of the sweep left.
    board.assert_set_up();
    assert_eq!(
        take_on(&board, &mut fetch),
        FlashStart {
            controllers: Words::Equal,
            clock: Words::Equal,
        },
        "a take after it finds its set-up"
    );
}

/// The cache's extra dummy cycles in `word`, SPI0's timing word.
fn cache_dummy(word: u32) -> u32 {
    let mut words = vec![0_u32; instances::spi0::SIZE / 4];
    words[spi_mem_timing_cali::OFFSET / 4] = word;
    Spi0Flash::host(&mut words)
        .expect("host memory holds it")
        .read_spi_mem_timing_cali()
        .spi_mem_extra_dummy_cyclelen()
        .get()
}

/// The sweep's steps in `writes`, a run in which every candidate passed
/// the direct read and was then tried through the cache: the clocks and
/// the dummy inputs once, in their source's order, then each candidate's
/// six writes, the cache's extra dummy none until a candidate is applied
/// to the cache's reads too. The way back's one write of no delay follows.
fn sweep_steps_keep_their_source_s_order(writes: &[(Region, usize, u32)]) {
    let places: Vec<(Region, usize)> = writes
        .iter()
        .map(|&(region, offset, _)| (region, offset))
        .collect();
    let clock = places
        .iter()
        .position(|&place| place == (KEEPER, flash_ctrl0::OFFSET))
        .expect("the sweep's clock is written");
    assert_eq!(
        &places[clock..clock + 5],
        [
            (KEEPER, flash_ctrl0::OFFSET),
            (SPI0, spi_mem_clock::OFFSET),
            (SPI1, spi1_words::clock::OFFSET),
            (SPI0, spi_mem_ctrl::OFFSET),
            (SPI1, spi1_words::ctrl::OFFSET),
        ]
    );
    let applied: Vec<usize> = places
        .iter()
        .enumerate()
        .filter(|&(_, &place)| place == (SPI0, spi_mem_din_mode::OFFSET))
        .map(|(index, _)| index)
        .collect();
    let mut cache_dummies = Vec::new();
    let (_, applied) = applied.split_last().expect("the way back's write");
    for &first in applied {
        assert_eq!(
            &places[first..first + 6],
            [
                (SPI0, spi_mem_din_mode::OFFSET),
                (SPI0, spi_mem_din_num::OFFSET),
                (SPI0, spi_mem_timing_cali::OFFSET),
                (SPI0, spi_mem_timing_cali::OFFSET),
                (SPI1, spi1_words::timing_cali::OFFSET),
                (SPI0, spi_mem_timing_cali::OFFSET),
            ]
        );
        cache_dummies.push(cache_dummy(writes[first + 2].2));
    }
    let mut expected = vec![0; TIMINGS.len()];
    expected.extend(TIMINGS.iter().map(|timing| timing.extra_dummy.get()));
    assert_eq!(cache_dummies, expected);
}

/// The driver's table behind a window an entry longer and of twice its
/// pages: what no caller of the family's mapping can name of the
/// driver's own. `BLIND` finds every entry free without asking.
struct Wide<'a, const BLIND: bool>(Flash<Placed<'a>, Placed<'a>>);

impl<const BLIND: bool> MmuRegisters for Wide<'_, BLIND> {
    const WINDOW: MmuWindow = match MmuWindow::new(
        WINDOW.virtual_base(),
        WINDOW.page_bytes(),
        WINDOW.entries() + 1,
        2 * PHYSICAL_PAGES,
    ) {
        Some(window) => window,
        None => panic!("the test's window"),
    };
    fn read_entry(&mut self, access: Access<'_>, index: u16) -> mmu::Entry {
        if BLIND {
            return mmu::Entry::Free;
        }
        self.0.read_entry(access, index)
    }
    fn write_entry(&mut self, access: Access<'_>, index: u16, page: u32) {
        self.0.write_entry(access, index, page);
    }
}

#[test]
fn a_flash_entry_maps_its_page_and_an_invalid_one_is_free_for_page_zero() {
    let board = Board::after_the_loader(START_CLOCK);
    let mut flash = board.flash();
    let base = WINDOW.virtual_base();
    // An invalid entry's word names page 0: it is written all the same.
    assert!(mmu::map(&mut flash, base, 0, 0x1_0000).is_ok());
    assert!(board.spi0_view().read_mmu_item_content().valid());

    let board = Board::after_the_loader(START_CLOCK);
    let mut flash = board.flash();
    assert_eq!(
        mmu::map(&mut flash, base + 0x3_0000, 0x7_0000, 0x1_0000).map(|mapped| mapped.len),
        Ok(0x1_0000)
    );
    let view = board.spi0_view();
    let content = view.read_mmu_item_content();
    assert!(content.valid() && !content.sensitive());
    assert_eq!(content.paddr().get(), 7);
    assert_eq!(view.read_spi_mem_mmu_item_index().spi_mmu_item_index(), 3);
}

#[test]
fn a_page_past_the_field_maps_nothing_and_an_index_past_the_table_touches_no_word() {
    let base = WINDOW.virtual_base();
    let page = WINDOW.page_bytes();
    let board = Board::after_the_loader(START_CLOCK);
    assert_eq!(
        mmu::map(
            &mut Wide::<false>(board.flash()),
            base,
            PHYSICAL_PAGES * page,
            page
        ),
        Err(BootFailure::Mmu(MmuFailure::Readback)),
        "a page past the page field is written invalid"
    );
    assert!(!board.spi0_view().read_mmu_item_content().valid());

    let past = base + u32::from(WINDOW.entries()) * page;
    let from = board.entries();
    assert_eq!(
        mmu::map(&mut Wide::<false>(board.flash()), past, 0, page),
        Err(BootFailure::Mmu(MmuFailure::Occupied)),
    );
    assert_eq!(
        mmu::map(&mut Wide::<true>(board.flash()), past, 0, page),
        Err(BootFailure::Mmu(MmuFailure::Readback)),
    );
    assert_eq!(board.entries(), from, "no word read or written");
}
