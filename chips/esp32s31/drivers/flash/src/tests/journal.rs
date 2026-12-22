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
use std::{boxed::Box, vec, vec::Vec};

use oer_chips_esp32s31_ip_hp_sys_clkrst_block::{BootClocks, ClockGate, FlashClock, Reset};
use oer_chips_esp32s31_ip_spi_mem_c_block::{
    ENTRIES, EntryIndex, FlashController, PAGE_BITS, Page,
};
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
    flash::{FlashStart, FlashTiming, Words},
    mmu::{FlashImage, MmuFailure},
    wait::BootDeadline,
};
use oer_portable_address_space::Offset;
use oer_portable_bounded::bits::U32;
use oer_portable_mmio::{Block, hook::Hooked};
use oer_portable_time_virtual::VirtualClock;
use oer_tools_test_journal::{
    Access as Entry, Answers, Direction, JournalBlock, JournalLog, Read, Region, Width, Write,
    offset,
};

use crate::{
    Flash, InputTiming, Lent, TUNING_PAGE_BYTES, TakeWaits, TuningPage, TuningRegion, TuningWaits,
    WINDOW, read,
};

use super::{FLASH, Ticking, budget, wait};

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
    /// They end after two busy reads until the interface was closed this
    /// many times, and never end after the close that follows.
    NeverAfterCloses(u32),
}

/// They never end.
const NEVER: Transfers = Transfers::NeverAfterCloses(0);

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
    /// The interface's closes so far.
    closes: Cell<u32>,
    /// Core 0's instruction fetch.
    fetch: Cell<Bus>,
    /// Whether the driver runs: the test's own writes are not judged.
    driven: Cell<bool>,
    /// The candidates whose direct reads the flash answers whole; the
    /// others' come back corrupted.
    direct_good: Cell<u16>,
    /// The timings applied since the driver's sweep began.
    applied: Cell<u32>,
    /// The command port's transactions: each one's address and input bits.
    transactions: Cell<Vec<(u32, u32)>>,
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
            closes: Cell::new(0),
            fetch: Cell::new(Bus::Open),
            driven: Cell::new(false),
            direct_good: Cell::new(u16::MAX),
            applied: Cell::new(0),
            transactions: Cell::new(Vec::new()),
        }
    }

    /// Whether `write` is one a running transfer may not meet: the flash
    /// clock and the reset, every word of SPI0 but its interface's and its
    /// MMU's, and SPI1's clock and timing.
    fn needs_rest(write: &Write) -> bool {
        let is = |region, offsets: &[usize]| {
            write.region == region && offsets.contains(&(write.offset.get() as usize))
        };
        is(KEEPER, &[flash_ctrl0::OFFSET])
            || is(
                SPI1,
                &[spi1_words::clock::OFFSET, spi1_words::timing_cali::OFFSET],
            )
            || (write.region == SPI0
                && !is(
                    SPI0,
                    &[
                        spi_mem_cache_fctrl::OFFSET,
                        spi_mem_mmu_item_index::OFFSET,
                        mmu_item_content::OFFSET,
                    ],
                ))
    }

    /// The flash's words from `address`, corrupted at a timing that is not
    /// good for a direct read.
    fn direct(&self, address: u32) -> [u32; DATA_WORDS] {
        let good = match self.applied.get().checked_sub(1) {
            Some(candidate) => self.direct_good.get() >> candidate & 1 != 0,
            None => true,
        };
        let mut input = [0; DATA_WORDS];
        for (word, index) in input.iter_mut().zip(address / 4..) {
            *word = if good {
                flash_word(index)
            } else {
                !flash_word(index)
            };
        }
        input
    }
}

impl Answers for Stand {
    fn written(&self, write: &Write) {
        if self.driven.get() && Self::needs_rest(write) {
            assert_eq!(
                (self.fetch.get(), self.draining.get()),
                (Bus::Shut, Some(0)),
                "written only with fetch suspended, the interface closed and no transfer running: \
                 {write:?}"
            );
        }
        if write.region == SPI0 && write.offset == offset!(spi_mem_din_mode::OFFSET) {
            self.applied.set(self.applied.get() + 1);
        }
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
            let before = self.draining.get();
            let now = match (before, self.transfers.get()) {
                _ if !closes(write.word) => None,
                // Closed already: no transfer began since.
                (Some(left), _) => Some(left),
                (None, Transfers::EndAfterReads(reads)) => Some(reads),
                (None, Transfers::NeverAfterCloses(closes)) if self.closes.get() >= closes => {
                    Some(u32::MAX)
                }
                (None, Transfers::NeverAfterCloses(_)) => Some(2),
            };
            if before.is_none() && now.is_some() {
                self.closes.set(self.closes.get() + 1);
            }
            self.draining.set(now);
        }
        if write.region == SPI0
            && let Some(word) = self.spi0.get(write.offset.get() as usize / 4)
        {
            word.set(None);
        }
        if let Some(started) = self.port.written(write) {
            let mut transactions = self.transactions.take();
            transactions.push((started.address, started.input_bits));
            self.transactions.set(transactions);
            self.port.load(Some(self.direct(started.address)));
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
struct Fetch<'a> {
    stand: &'a Stand,
    frozen: bool,
    suspensions: usize,
    /// The suspensions that succeed; a later one never sees the sync
    /// engine idle.
    admitted: usize,
}

/// The instruction fetch's bus.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Bus {
    Open,
    Shut,
}

impl Fetch<'_> {
    fn bus(&self) -> Bus {
        self.stand.fetch.get()
    }
}

impl FetchSuspendRegisters for Fetch<'_> {
    fn shut_fetch(&mut self, _: Access<'_>, shut: bool) {
        if shut {
            assert_eq!(self.bus(), Bus::Open, "resumed before the next suspension");
            self.suspensions += 1;
        }
        self.stand
            .fetch
            .set(if shut { Bus::Shut } else { Bus::Open });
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
        self.suspensions <= self.admitted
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

const NOT_AT_REST: BootFailure = BootFailure::Wait(WaitFailure::TimedOut("flash-idle"));
const NOT_SUSPENDED: BootFailure = BootFailure::Wait(WaitFailure::TimedOut("cache-sync-idle"));

const INTERFACE: (Region, usize) = (SPI0, spi_mem_cache_fctrl::OFFSET);
const CLOCK: (Region, usize) = (KEEPER, flash_ctrl0::OFFSET);

/// The interface's word as the loader leaves it, open, and closed.
const OPEN: (Region, usize, u32) = (INTERFACE.0, INTERFACE.1, 0x4000_0005);
const CLOSED: (Region, usize, u32) = (INTERFACE.0, INTERFACE.1, 0xc000_0005);

impl Board {
    fn fetch(&self) -> Fetch<'_> {
        Fetch {
            stand: self.log.answers(),
            frozen: false,
            suspensions: 0,
            admitted: usize::MAX,
        }
    }

    /// `operation` of the driver under a deadline, its writes judged.
    fn drive<T>(
        &self,
        operation: impl FnOnce(
            &mut Flash<Placed<'_>, Placed<'_>>,
            &mut BootClocks<Placed<'_>>,
            &BootDeadline<'_, Ticking<'_>>,
        ) -> T,
    ) -> T {
        let virtual_clock = VirtualClock::new();
        let ticking = Ticking(&virtual_clock);
        let deadline = BootDeadline::start(&ticking, budget());
        let stand = self.log.answers();
        stand.driven.set(true);
        let result = operation(&mut self.flash(), &mut self.keeper(), &deadline);
        stand.driven.set(false);
        result
    }

    fn take(&self, fetch: &mut Fetch<'_>) -> Result<FlashStart, BootFailure> {
        self.drive(|flash, keeper, deadline| {
            flash.take(
                Lent {
                    keeper,
                    cache: fetch,
                },
                TAKE,
                deadline,
            )
        })
    }

    /// The input timing the words hold, for the command port's reads and
    /// for the cache's.
    fn timing(&self) -> (InputTiming, U32<3>) {
        let spi0 = self.spi0_view();
        let mode = spi0.read_spi_mem_din_mode();
        let num = spi0.read_spi_mem_din_num();
        let spi1 = Spi1Flash::new(Block::hooked(&self.log, self.spi1).expect("the words"));
        (
            InputTiming {
                din_mode: mode.spi_mem_din0_mode(),
                din_num: num.spi_mem_din0_num(),
                extra_dummy: spi1.read_timing_cali().extra_dummy_cyclelen(),
            },
            spi0.read_spi_mem_timing_cali()
                .spi_mem_extra_dummy_cyclelen(),
        )
    }
}

const KEPT: FlashStart = FlashStart {
    controllers: Words::Equal,
    clock: Words::Equal,
};

#[test]
fn a_take_after_the_vendor_s_loader_keeps_the_controllers_and_writes_the_keeper_s_clock_at_rest() {
    let board = Board::after_the_loader(LOADER_CLOCK);
    let mut fetch = board.fetch();
    let from = board.entries();
    assert_eq!(
        board.take(&mut fetch),
        Ok(FlashStart {
            controllers: Words::Equal,
            clock: Words::Differs,
        })
    );
    assert_eq!(board.writes(from), [INTERFACE, CLOCK, INTERFACE]);
    assert_eq!(board.keeper().flash_clock(), START_CLOCK);
    assert_eq!(board.log.answers().pulses.get(), 0, "no reset");
    assert_eq!((fetch.suspensions, fetch.bus()), (1, Bus::Open));
    board.assert_set_up();
    let from = board.entries();
    assert_eq!(board.take(&mut fetch), Ok(KEPT), "a second take");
    assert_eq!(board.writes(from), []);
    assert_eq!(fetch.suspensions, 1, "a take that keeps suspends nothing");
}

/// The image whose page 7 shows at the window's entry 3.
const IMAGE: FlashImage = FlashImage { offset: 0x4_0000 };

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
        let start = WINDOW.virtual_base() + 0x3_0000;
        assert_eq!(
            board
                .flash()
                .map_image(IMAGE, start, start + 1)
                .map(|mapped| mapped.range().len),
            Ok(0x1_0000),
            "the entry is free"
        );
        let mut fetch = board.fetch();
        let from = board.entries();
        assert_eq!(
            board.take(&mut fetch),
            Ok(FlashStart {
                controllers: Words::Differs,
                clock: Words::Equal,
            }),
            "{name}"
        );
        // The keeper's clock, already the start's, is not written.
        assert_eq!(board.writes(from), SET_UP_WRITES, "{name}");
        the_reset_waits_for_the_controller_at_rest_and_the_open_is_last(&board, from);
        assert_eq!(board.log.answers().pulses.get(), 1, "one pulse");
        assert!(!board.log.answers().asserted.get(), "the resets released");
        assert_eq!((fetch.suspensions, fetch.bus()), (1, Bus::Open));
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
        assert_eq!(board.take(&mut fetch), Ok(KEPT), "a second take");
        assert_eq!(board.writes(from), []);
    }
}

/// [`SET_UP_WRITES`] with the start's clock written before the interface
/// opens.
fn set_up_and_clock() -> Vec<(Region, usize)> {
    let mut writes = SET_UP_WRITES.to_vec();
    writes.insert(writes.len() - 1, CLOCK);
    writes
}

#[test]
fn a_take_that_finds_the_controllers_and_the_clock_otherwise_brings_them_to_rest_once() {
    let board = Board::after_the_loader(LOADER_CLOCK);
    board.tuned();
    let mut fetch = board.fetch();
    let from = board.entries();
    assert_eq!(
        board.take(&mut fetch),
        Ok(FlashStart {
            controllers: Words::Differs,
            clock: Words::Differs,
        })
    );
    assert_eq!(board.writes(from), set_up_and_clock());
    the_reset_waits_for_the_controller_at_rest_and_the_open_is_last(&board, from);
    assert_eq!((fetch.suspensions, fetch.bus()), (1, Bus::Open));
    board.assert_set_up();
    assert_eq!(board.keeper().flash_clock(), START_CLOCK);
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
    board.log.answers().transfers.set(NEVER);
    let found = board.word(board.spi0, spi_mem_ctrl2::OFFSET);
    let mut fetch = board.fetch();
    let from = board.entries();
    assert_eq!(board.take(&mut fetch), Err(NOT_AT_REST));
    assert_eq!(
        board.written(from),
        [CLOSED, OPEN],
        "closed, and opened as it was; nothing else, the clock neither"
    );
    assert_eq!(board.log.answers().pulses.get(), 0, "no reset");
    assert_eq!(board.word(board.spi0, spi_mem_ctrl2::OFFSET), found);
    assert_eq!(board.keeper().flash_clock(), LOADER_CLOCK);
    assert_eq!((fetch.suspensions, fetch.bus()), (1, Bus::Open));
    // Once its transfers end, the same take sets it up.
    board
        .log
        .answers()
        .transfers
        .set(Transfers::EndAfterReads(2));
    assert_eq!(
        board.take(&mut fetch).map(|start| start.controllers),
        Ok(Words::Differs)
    );
    board.assert_set_up();
}

#[test]
fn a_take_whose_fetch_will_not_suspend_writes_nothing_and_fails() {
    let board = Board::after_the_loader(LOADER_CLOCK);
    board.tuned();
    let mut fetch = board.fetch();
    fetch.admitted = 0;
    let from = board.entries();
    assert_eq!(board.take(&mut fetch), Err(NOT_SUSPENDED));
    assert_eq!(board.writes(from), []);
    assert_eq!(fetch.bus(), Bus::Open, "fetch runs again");
    assert_eq!(board.keeper().flash_clock(), LOADER_CLOCK);
}

fn read_words(board: &Board, address: u32, words: usize) -> Result<Vec<u32>, BootFailure> {
    let mut destination = vec![0; words];
    board
        .drive(|flash, _, deadline| {
            read(
                &mut flash.port,
                FLASH,
                address,
                &mut destination,
                wait("flash-command"),
                deadline,
            )
        })
        .map(|()| destination)
}

#[test]
fn a_read_sends_the_boot_s_read_once_per_sixty_four_bytes() {
    let board = Board::after_the_loader(START_CLOCK);
    let expected: Vec<u32> = (0x40..0x40 + 40).map(flash_word).collect();
    assert_eq!(read_words(&board, 0x100, 40), Ok(expected));
    assert_eq!(
        board.log.answers().transactions.take(),
        [(0x100, 512), (0x140, 512), (0x180, 256)]
    );
    // Up to the flash's last word.
    assert_eq!(
        read_words(&board, FLASH.capacity - 4, 1),
        Ok(vec![flash_word(FLASH.capacity / 4 - 1)])
    );
}

#[test]
fn a_read_outside_the_flash_or_misaligned_touches_no_word() {
    let board = Board::after_the_loader(START_CLOCK);
    let from = board.entries();
    for (address, failure) in [
        (2, FlashFailure::Misaligned),
        (FLASH.capacity - 4, FlashFailure::OutsideFlash),
        (u32::MAX - 3, FlashFailure::OutsideFlash),
    ] {
        assert_eq!(
            read_words(&board, address, 2),
            Err(BootFailure::Flash(failure)),
            "{address:#x}"
        );
    }
    assert_eq!(board.entries(), from);
}

const PAGES: usize = 16;

/// The pages no candidate reads: the first ones.
const UNTOUCHED: usize = PAGES - TIMINGS.len();

const REGION_ADDRESS: u32 = 0x2_0000;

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

/// A region's pages, zeroed.
fn region() -> Box<[TuningPage; PAGES]> {
    vec![[0; TUNING_PAGE_BYTES as usize / 4]; PAGES]
        .into_boxed_slice()
        .try_into()
        .expect("the region's pages")
}

/// The region's pages as the cache reads them: each candidate reads a page
/// of its own, so a candidate that `cache_good` does not name reads its
/// page corrupted by its last word.
fn mapped(cache_good: u16) -> Box<[TuningPage; PAGES]> {
    let words = usize::try_from(TUNING_PAGE_BYTES / 4).expect("a page's words");
    let mut pages = region();
    for (page, first) in pages.iter_mut().zip((REGION_ADDRESS / 4..).step_by(words)) {
        for (word, index) in page.iter_mut().zip(first..) {
            *word = flash_word(index);
        }
    }
    for (candidate, page) in pages.iter_mut().skip(UNTOUCHED).enumerate() {
        if cache_good >> candidate & 1 == 0 {
            page[words - 1] ^= 1;
        }
    }
    pages
}

/// A sweep on `board` over the pages as the cache reads them.
fn sweep_on(
    board: &Board,
    fetch: &mut Fetch<'_>,
    mapped: &[TuningPage; PAGES],
) -> Result<FlashTiming, BootFailure> {
    board.log.answers().applied.set(0);
    let mut reference = region();
    board.drive(|flash, keeper, deadline| {
        flash.tune(
            Lent {
                keeper,
                cache: fetch,
            },
            FLASH,
            TuningRegion {
                flash_address: REGION_ADDRESS,
                mapped,
                reference: &mut reference,
            },
            &TIMINGS,
            TuningWaits {
                command: wait("flash-command"),
                take: TAKE,
            },
            deadline,
        )
    })
}

/// The writes from `from` on without the command port's transactions',
/// each of which writes SPI1's words but its clock and its timing.
fn sweep_writes(board: &Board, from: usize) -> Vec<(Region, usize)> {
    board
        .writes(from)
        .into_iter()
        .filter(|(region, offset)| {
            *region != SPI1
                || [spi1_words::clock::OFFSET, spi1_words::timing_cali::OFFSET].contains(offset)
        })
        .collect()
}

/// The writes that move the clock to the sweep's rate, SPI1's dummy input
/// left out ([`sweep_writes`]).
const TO_THE_SWEEP: [(Region, usize); 6] = [
    INTERFACE,
    CLOCK,
    (SPI0, spi_mem_clock::OFFSET),
    (SPI1, spi1_words::clock::OFFSET),
    (SPI0, spi_mem_ctrl::OFFSET),
    INTERFACE,
];

/// The writes of one timing.
const TIMING: [(Region, usize); 8] = [
    INTERFACE,
    (SPI0, spi_mem_din_mode::OFFSET),
    (SPI0, spi_mem_din_num::OFFSET),
    (SPI0, spi_mem_timing_cali::OFFSET),
    (SPI0, spi_mem_timing_cali::OFFSET),
    (SPI1, spi1_words::timing_cali::OFFSET),
    (SPI0, spi_mem_timing_cali::OFFSET),
    INTERFACE,
];

/// The writes of a sweep that applies `timings` timings.
fn swept(timings: usize) -> Vec<(Region, usize)> {
    let mut writes = TO_THE_SWEEP.to_vec();
    for _ in 0..timings {
        writes.extend(TIMING);
    }
    writes
}

/// The sweep's flash clock, by the driver's cited source.
fn assert_tuning_clock(board: &Board) {
    let clock = board.keeper().flash_clock();
    assert_eq!((clock.source.get(), clock.divider), (1, 3), "120 MHz");
}

#[test]
fn the_sweep_applies_the_middle_of_the_candidates_that_pass_both_reads() {
    let board = Board::after_the_loader(START_CLOCK);
    board.log.answers().direct_good.set(0b1_1111_1000); // 3..=8
    let mut fetch = board.fetch();
    let from = board.entries();
    assert_eq!(
        sweep_on(&board, &mut fetch, &mapped(0b11_1111_0000)), // 4..=9
        Ok(FlashTiming {
            index: 6,
            direct_mask: 0b1_1111_1000,
            cache_mask: 0b1_1111_0000,
        })
    );
    // Twelve direct candidates, six of them cached, the chosen one.
    assert_eq!(sweep_writes(&board, from), swept(12 + 6 + 1));
    assert_eq!(
        (fetch.suspensions, fetch.bus()),
        (1 + 6, Bus::Open),
        "fetch runs at each cached read"
    );
    assert_eq!(board.timing(), (TIMINGS[6], TIMINGS[6].extra_dummy));
    assert_tuning_clock(&board);
    assert!(board.spi0_view().read_spi_mem_ctrl().spi_mem_fdummy_rin());
    // The prefix and the region before the clock moves, then the prefix
    // at each candidate.
    let prefix = [(0, 512), (64, 512)];
    let mut expected = prefix.to_vec();
    expected.extend(
        (REGION_ADDRESS..REGION_ADDRESS + 16 * TUNING_PAGE_BYTES)
            .step_by(64)
            .map(|address| (address, 512)),
    );
    for _ in TIMINGS {
        expected.extend(prefix);
    }
    assert_eq!(board.log.answers().transactions.take(), expected);
}

#[test]
fn a_candidate_s_dummy_reaches_the_cache_s_reads_only_when_it_is_tried_through_the_cache() {
    let board = Board::after_the_loader(START_CLOCK);
    let from = board.entries();
    assert!(sweep_on(&board, &mut board.fetch(), &mapped(0xfff)).is_ok());
    let cache_dummies: Vec<u32> = board
        .written(from)
        .windows(2)
        .filter(|pair| (pair[0].0, pair[0].1) == (SPI0, spi_mem_din_num::OFFSET))
        .map(|pair| cache_dummy(pair[1].2))
        .collect();
    let mut expected = vec![0; TIMINGS.len()];
    expected.extend(TIMINGS.iter().map(|timing| timing.extra_dummy.get()));
    expected.push(TIMINGS[6].extra_dummy.get());
    assert_eq!(cache_dummies, expected);
}

#[test]
fn the_sweep_s_clocks_and_dummy_inputs_keep_their_source_s_order() {
    let board = Board::after_the_loader(START_CLOCK);
    let from = board.entries();
    assert!(sweep_on(&board, &mut board.fetch(), &mapped(0xfff)).is_ok());
    let writes = board.writes(from);
    let clock = writes
        .iter()
        .position(|&place| place == CLOCK)
        .expect("the sweep's clock is written");
    assert_eq!(
        writes[clock - 1..clock + 6],
        [
            INTERFACE,
            CLOCK,
            (SPI0, spi_mem_clock::OFFSET),
            (SPI1, spi1_words::clock::OFFSET),
            (SPI0, spi_mem_ctrl::OFFSET),
            (SPI1, spi1_words::ctrl::OFFSET),
            INTERFACE,
        ]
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

/// The way back in the run from `from` on, whose last writes it is: the
/// take's set-up after one reset and the start's clock, with nothing of
/// the sweep left.
fn assert_rolled_back(board: &Board, fetch: &mut Fetch<'_>, from: usize) {
    let writes = board.writes(from);
    let way_back = set_up_and_clock();
    assert!(writes.ends_with(&way_back), "{writes:?}");
    assert_eq!(board.log.answers().pulses.get(), 1, "one pulse");
    assert_eq!(board.keeper().flash_clock(), START_CLOCK);
    assert_eq!(fetch.bus(), Bus::Open, "fetch runs again");
    board.assert_set_up();
    assert_eq!(
        board.take(fetch),
        Ok(KEPT),
        "a take after it finds its set-up"
    );
}

#[test]
fn a_sweep_without_a_stable_window_goes_back_to_the_take_s_set_up_and_clock() {
    for (direct, cached, timings) in [
        // Two candidates pass both reads.
        (0b11, 0b11, 12 + 2),
        // None passes the direct one.
        (0, 0xfff, 12),
        // All pass the direct one, none the cached.
        (0xfff, 0, 12 + 12),
    ] {
        let board = Board::after_the_loader(START_CLOCK);
        board.log.answers().direct_good.set(direct);
        let mut fetch = board.fetch();
        let from = board.entries();
        assert_eq!(
            sweep_on(&board, &mut fetch, &mapped(cached)),
            Err(BootFailure::Flash(FlashFailure::NoStableWindow))
        );
        let mut expected = swept(timings);
        expected.extend(set_up_and_clock());
        assert_eq!(sweep_writes(&board, from), expected);
        assert_rolled_back(&board, &mut fetch, from);
    }
}

#[test]
fn a_page_no_candidate_read_that_reads_back_otherwise_goes_back_too() {
    for page in 0..UNTOUCHED {
        let board = Board::after_the_loader(START_CLOCK);
        let mut fetch = board.fetch();
        let from = board.entries();
        let mut pages = mapped(0xfff);
        pages[page][0] ^= 0x8000_0000;
        assert_eq!(
            sweep_on(&board, &mut fetch, &pages),
            Err(BootFailure::Flash(FlashFailure::CacheMismatch)),
            "page {page}"
        );
        // One suspension more than the sweep's: the way back's own.
        assert_eq!(fetch.suspensions, 1 + 12 + 1);
        assert_rolled_back(&board, &mut fetch, from);
    }
}

#[test]
fn a_way_back_that_cannot_suspend_fetch_again_leaves_the_clock_and_the_controllers_and_fails() {
    let board = Board::after_the_loader(START_CLOCK);
    let mut fetch = board.fetch();
    // The suspension after the first cached read times out, and so does
    // the way back's.
    fetch.admitted = 1;
    let from = board.entries();
    assert_eq!(
        sweep_on(&board, &mut fetch, &mapped(0xfff)),
        Err(BootFailure::Flash(FlashFailure::RollbackUnsuspended))
    );
    assert_eq!(sweep_writes(&board, from), swept(12 + 1));
    assert_eq!(fetch.suspensions, 3, "the way back tried to suspend fetch");
    assert_eq!(fetch.bus(), Bus::Open);
    assert_tuning_clock(&board);
}

#[test]
fn a_sweep_whose_controllers_stop_coming_to_rest_opens_the_interface_and_fails_by_that_wait() {
    // The closes that end: none, the clock's, the direct candidates', and
    // all but the way back's.
    for (closes, applied) in [(0, None), (1, Some(0)), (13, Some(12)), (14, Some(13))] {
        let board = Board::after_the_loader(START_CLOCK);
        board
            .log
            .answers()
            .transfers
            .set(Transfers::NeverAfterCloses(closes));
        let mut fetch = board.fetch();
        let from = board.entries();
        assert_eq!(
            sweep_on(&board, &mut fetch, &mapped(0xfff)),
            Err(NOT_AT_REST),
            "{closes} closes end"
        );
        // Then the failed write's close and the way back's, each opened.
        let mut expected = applied.map(swept).unwrap_or_default();
        expected.extend([INTERFACE; 4]);
        assert_eq!(sweep_writes(&board, from), expected, "{closes} closes end");
        assert_eq!(board.written(from).last(), Some(&OPEN));
        assert_eq!(board.log.answers().pulses.get(), 0, "no reset");
        assert_eq!(fetch.bus(), Bus::Open, "fetch runs again");
        match applied {
            None => assert_eq!(board.keeper().flash_clock(), START_CLOCK),
            Some(_) => assert_tuning_clock(&board),
        }
    }
}

#[test]
fn a_span_s_entry_maps_its_page_and_one_past_the_table_or_the_page_field_is_refused() {
    let board = Board::after_the_loader(START_CLOCK);
    let base = WINDOW.virtual_base();
    let page = WINDOW.page_bytes();
    let from = board.entries();
    let entries = u32::try_from(ENTRIES).expect("the table's entries");
    for (image, start, failure) in [
        (IMAGE, base + entries * page, MmuFailure::OutsideWindow),
        (
            FlashImage {
                offset: page << PAGE_BITS,
            },
            base,
            MmuFailure::PhysicalRange,
        ),
    ] {
        assert_eq!(
            board.flash().map_image(image, start, start + 1),
            Err(BootFailure::Mmu(failure))
        );
    }
    assert_eq!(board.entries(), from, "no word read or written");

    // An invalid entry's word names page 0: it is written all the same.
    let zero = FlashImage { offset: 0 };
    assert!(board.flash().map_image(zero, base, base + 1).is_ok());
    assert!(board.spi0_view().read_mmu_item_content().valid());
    // The one content word of the journal's memory answers for every
    // entry: another page finds it occupied.
    let start = base + 0x3_0000;
    assert_eq!(
        board.flash().map_image(IMAGE, start, start + 1),
        Err(BootFailure::Mmu(MmuFailure::Occupied))
    );

    let board = Board::after_the_loader(START_CLOCK);
    assert!(board.flash().map_image(IMAGE, start, start + 1).is_ok());
    let view = board.spi0_view();
    let content = view.read_mmu_item_content();
    assert!(content.valid() && !content.sensitive());
    assert_eq!(content.paddr().get(), 7);
    assert_eq!(view.read_spi_mem_mmu_item_index().spi_mmu_item_index(), 3);
}
