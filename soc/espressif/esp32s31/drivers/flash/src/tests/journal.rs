//! The driver over the journal of register accesses: both controllers
//! and the keeper's word placed in it, the command port's model behind
//! `SPI1`, and the controllers' reset as the stand showed it. The words
//! a test starts from and expects are the stand's.
//!
//! SOURCE(esp32s31): HW_S31_FLASH_RESET_WORDS_20261221: the words the
//! vendor's loader leaves, the words after the flash controller's reset,
//! and the flash MMU kept across it; HW_S31_FLASH_RECORD_WORDS_20261221:
//! `CACHE_FCTRL` and the MMU's page before and after the
//! reset; and HW_S31_FLASH_WORDS_AT_BOOT_20261220: the timing words at the
//! bootstrap's entry.

use core::cell::Cell;
use std::{boxed::Box, vec, vec::Vec};

use oer_ip_espressif_spi_mem_c_block::registers::{
    Controller as Spi0Words, mmu_item_content, spi_mem_cache_fctrl, spi_mem_clock, spi_mem_ctrl,
    spi_mem_ctrl2, spi_mem_din_mode, spi_mem_din_num, spi_mem_mmu_item_index,
    spi_mem_mmu_power_ctrl, spi_mem_rd_status, spi_mem_timing_cali, spi_mem_user, spi_mem_user1,
    spi_mem_user2, spi_smem_axi_addr_ctrl,
};
use oer_ip_espressif_spi_mem_c_block::{ENTRIES, EntryIndex, FlashController, PAGE_BITS, Page};
use oer_ip_espressif_spi1_mem_c_block::{
    FlashCommandPort,
    registers::{self as spi1_words, CommandPort as Spi1Words},
};
use oer_ip_espressif_spi1_mem_c_model::{CommandPort as PortModel, DATA_WORDS};
use oer_portable_machine_mmio::{
    Block, Host, Instance,
    hook::{Hook, Hooked},
};
use oer_portable_machine_model::{
    Access as Entry, Answers, BlockWords, Direction, JournalLog, Place, Probe, Read, ReadTime,
    Region, RunInstant, Width, Write, host_idle::HostIdle, offset,
};
use oer_portable_time_values::Duration;
use oer_portable_values_address_space::{Address, Image, Offset};
use oer_portable_values_bounded::{Index, bits::U32};
use oer_soc_espressif_esp32s31_ip_cache_block::{CORE_0, L1Cache, Suspended};
use oer_soc_espressif_esp32s31_ip_cache_model::{Caches, Core, Fetch};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{
    ClockGate, FlashClock, FlashControllerClock, Reset,
};
use oer_soc_espressif_esp32s31_pac::{
    cache::{CacheBoot, dictionaries::IbusAccess},
    hp_sys_clkrst::{HpSysClkrstFlashClock, flash_ctrl0},
    instances,
};
use oer_soc_espressif_esp32s31_testing_models::regions;
use oer_soc_espressif_family_boot::{
    BootFailure, FlashFailure, WaitFailure,
    flash::{Candidate, Candidates, FlashStart, FlashTiming, Words},
    mmu::{FlashImage, MmuFailure},
    wait::{BootDeadline, BootWait},
};

use crate::{
    Flash, Found, InputTiming, TUNING_PAGE_BYTES, TuningPage, TuningProfile, TuningRegion,
    TuningWaits, WINDOW, read,
};

use super::{FLASH, budget, wait};

const SPI0: Region = regions::spi0::REGION;
const SPI1: Region = regions::spi1::REGION;
const CACHE: Region = regions::cache::REGION;
const KEEPER: Region = regions::hp_sys_clkrst::REGION;

/// The flash's words: each its own index, scrambled.
fn flash_word(index: u32) -> u32 {
    index.wrapping_mul(0x9e37_79b9) ^ 0x5a5a_5a5a
}

/// Whether `word`, the keeper's flash word, holds both of the flash
/// controller's resets asserted.
fn asserted(word: u32) -> bool {
    let mut words = vec![0_u32; instances::hp_sys_clkrst::SIZE / 4];
    words[flash_ctrl0::OFFSET / 4] = word;
    let resets =
        FlashControllerClock::new(HpSysClkrstFlashClock::host(&mut words).expect("host memory"))
            .resets();
    resets.axi.state == Reset::Asserted && resets.apb.state == Reset::Asserted
}

/// Whether `word`, SPI0's `CACHE_FCTRL`, closes the interface.
fn closes(word: u32) -> bool {
    let mut words = vec![0_u32; instances::spi0::SIZE / 4];
    words[spi_mem_cache_fctrl::OFFSET / 4] = word;
    Spi0Words::host(&mut words)
        .expect("host memory")
        .read_spi_mem_cache_fctrl()
        .spi_close_axi_inf_en()
}

/// How SPI0's transfers end once its interface is closed; while it is
/// open one always runs.
#[derive(Clone, Copy)]
enum Transfers {
    /// [`LAST_TRANSFER`] behind the close.
    End,
    /// The same until the interface was closed this many times, and never
    /// after the close that follows.
    NeverAfterCloses(u32),
}

/// The last transfer behind a close, the longest seen on one board, rounded up: the interface closed inside a preload of
/// eight lines, the flash at the ROM's clock.
///
/// SOURCE: HW_S31_SPI0_BEHIND_A_CLOSE_20261230.
const LAST_TRANSFER: Duration = Duration::from_micros(23);

/// SPI0's transfers as its interface leaves them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Interface {
    /// Open: one always runs.
    Open,
    /// Closed at this instant, the last transfer ending behind it.
    Closed(RunInstant),
    /// Closed over one that never ends.
    Stuck,
    /// Behind the controller's reset, which leaves it closed and at rest.
    AtRest,
}

impl Interface {
    fn is_at_rest(self, now: RunInstant) -> bool {
        match self {
            Self::Open | Self::Stuck => false,
            Self::Closed(at) => HostIdle::AfterEachCommand(LAST_TRANSFER).idle(now, Some(at)),
            Self::AtRest => true,
        }
    }
}

/// They never end.
const NEVER: Transfers = Transfers::NeverAfterCloses(0);

/// The flash's two controllers, the keeper's reset of them and the flash
/// behind the command port.
struct Stand {
    /// How SPI0's transfers end.
    transfers: Cell<Transfers>,
    interface: Cell<Interface>,
    port: PortModel,
    /// The resets pulsed so far.
    pulses: Cell<u32>,
    /// The interface's closes so far.
    closes: Cell<u32>,
    /// The caches, core 0's instruction fetch among them.
    caches: Caches,
    /// The candidates whose direct reads the flash answers whole; the
    /// others' come back corrupted.
    direct_good: Cell<u16>,
    /// The timings applied since the driver's sweep began.
    applied: Cell<u32>,
    /// The command port's transactions: each one's address and the last bit of its input.
    transactions: Cell<Vec<(u32, Option<Index<1024>>)>>,
}

impl Stand {
    fn new() -> Self {
        Self {
            transfers: Cell::new(Transfers::End),
            interface: Cell::new(Interface::Open),
            port: PortModel::new(SPI1, HostIdle::AfterEachCommand(Duration::from_micros(1))),
            pulses: Cell::new(0),
            closes: Cell::new(0),
            caches: Caches::new(CACHE, HostIdle::NeverAfterCommand),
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
    fn facts(
        &self,
        region: oer_portable_machine_model::Region,
    ) -> Option<&'static oer_portable_machine_model::BlockFacts> {
        oer_soc_espressif_esp32s31_testing_models::facts::of(region)
    }

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        let command = self.caches.written(block, write);
        assert_eq!(command, None, "the flash's driver syncs no cache");
        if Self::needs_rest(write) {
            assert_eq!(
                (
                    self.caches.fetch(Core::Zero),
                    self.interface.get().is_at_rest(write.now)
                ),
                (Fetch::Suspended, true),
                "written only with fetch suspended, the interface closed and no transfer running: \
                 {write:?}"
            );
        }
        if write.region == SPI0 && write.offset == offset!(spi_mem_din_mode::OFFSET) {
            self.applied.set(self.applied.get() + 1);
        }
        if write.region == SPI0 && write.offset == offset!(spi_mem_cache_fctrl::OFFSET) {
            let closed = |transfers| match transfers {
                Transfers::NeverAfterCloses(closes) if self.closes.get() >= closes => {
                    Interface::Stuck
                }
                Transfers::End | Transfers::NeverAfterCloses(_) => Interface::Closed(write.now),
            };
            self.interface.set(match self.interface.get() {
                _ if !closes(write.word) => Interface::Open,
                Interface::Open => {
                    let now = closed(self.transfers.get());
                    self.closes.set(self.closes.get() + 1);
                    now
                }
                // Closed already: no transfer began since.
                shut => shut,
            });
        }
        if let Some(started) = self.port.written(block, write) {
            let mut transactions = self.transactions.take();
            transactions.push((started.address, started.input));
            self.transactions.set(transactions);
            self.port.load(Some(self.direct(started.address)));
        }
    }

    /// Both controllers go through their reset with the two lines together: SPI0 is told of once a reset, its
    /// interface closed among what it leaves.
    fn reset(&self, region: Region, _: &mut BlockWords<'_>) {
        if region == SPI1 {
            self.port.reset();
        } else {
            self.interface.set(Interface::AtRest);
            self.pulses.set(self.pulses.get() + 1);
        }
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        self.port.read(block, read);
        self.caches.read(block, read);
        if read.region == SPI0 && read.offset == offset!(spi_smem_axi_addr_ctrl::OFFSET) {
            let idle = 1_u32 << spi_smem_axi_addr_ctrl::SPI_ALL_AXI_TRANS_AFIFO_EMPTY_START;
            let word = match self.interface.get().is_at_rest(read.now) {
                true => idle,
                false => 0,
            };
            block.set(read.offset, word);
        }
    }
}

/// The journal with its four blocks placed.
struct Board {
    log: JournalLog<Stand>,
}

type Placed<'a, I> = Hooked<'a, JournalLog<Stand>, I>;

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
const SET_UP_WRITES: [Place; 18] = [
    Place::at(SPI0, offset!(spi_mem_cache_fctrl::OFFSET)),
    Place::at(KEEPER, offset!(flash_ctrl0::OFFSET)),
    Place::at(KEEPER, offset!(flash_ctrl0::OFFSET)),
    Place::at(SPI0, offset!(spi_mem_ctrl::OFFSET)),
    Place::at(SPI0, offset!(spi_mem_user::OFFSET)),
    Place::at(SPI0, offset!(spi_mem_user1::OFFSET)),
    Place::at(SPI0, offset!(spi_mem_user2::OFFSET)),
    Place::at(SPI0, offset!(spi_mem_clock::OFFSET)),
    Place::at(SPI0, offset!(spi_mem_ctrl2::OFFSET)),
    Place::at(SPI0, offset!(spi_mem_mmu_power_ctrl::OFFSET)),
    Place::at(SPI0, offset!(spi_mem_din_mode::OFFSET)),
    Place::at(SPI0, offset!(spi_mem_din_num::OFFSET)),
    Place::at(SPI0, offset!(spi_mem_timing_cali::OFFSET)),
    Place::at(SPI0, offset!(spi_mem_cache_fctrl::OFFSET)),
    Place::at(SPI1, offset!(spi1_words::clock::OFFSET)),
    Place::at(SPI1, offset!(spi1_words::timing_cali::OFFSET)),
    Place::at(SPI0, offset!(spi_mem_timing_cali::OFFSET)),
    Place::at(SPI0, offset!(spi_mem_cache_fctrl::OFFSET)),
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
        let log = JournalLog::new(Stand::new());
        let board = Self { log };
        for (offset, word) in SET_UP_WORDS {
            board.left(instances::Spi0, offset, word);
        }
        board.left_spi0(|spi0| {
            spi0.modify_spi_mem_timing_cali(|w| {
                w.set_spi_mem_timing_clk_ena();
            });
        });
        for (offset, word) in [
            (spi1_words::ctrl::OFFSET, 0x00ac_200c),
            (spi1_words::clock::OFFSET, 0x8000_0000),
            (spi1_words::user::OFFSET, 0x8000_0000),
            (spi1_words::user1::OFFSET, 0x5c00_0007),
            (spi1_words::user2::OFFSET, 0x7000_0000),
            (spi1_words::timing_cali::OFFSET, 0),
        ] {
            board.left(instances::Spi1, offset, word);
        }
        board.changed(instances::HpSysClkrst, |words| {
            let words = HpSysClkrstFlashClock::host(words).expect("host memory holds it");
            FlashControllerClock::new(words).set(clock);
        });
        board
    }

    /// The words a tuning leaves, as the probe's record of this board
    /// reads them after the bootstrap's.
    fn tuned(&self) {
        self.left(instances::Spi0, spi_mem_din_mode::OFFSET, 0x0249_2492);
        self.left(instances::Spi0, spi_mem_din_num::OFFSET, 0x0001_5555);
        self.left_spi0(|spi0| {
            spi0.modify_spi_mem_timing_cali(|w| {
                w.set_spi_mem_timing_cali()
                    .set_spi_mem_extra_dummy_cyclelen(U32::constant::<2>());
            });
        });
        self.left(
            instances::Spi1,
            spi1_words::timing_cali::OFFSET,
            0x0000_000a,
        );
    }

    /// An earlier stage left `word` at `offset`.
    fn left<I: Instance>(&self, instance: I, offset: usize, word: u32) {
        let offset = Offset::of_usize(offset).expect("a block's offset");
        self.log.lend(instance, |block| block.set(offset, word));
    }

    /// An earlier stage made `change` of the block of `instance`, over a copy of its words.
    fn changed<I: Instance>(&self, instance: I, change: impl FnOnce(&mut [u32])) {
        self.log.lend(instance, |block| {
            let mut image = block.image();
            change(&mut image);
            block.replace(&image);
        });
    }

    /// An earlier stage made `change` of SPI0's words.
    fn left_spi0(&self, change: impl FnOnce(&mut Spi0Words<Host<'_>>)) {
        self.changed(instances::Spi0, |words| {
            change(&mut Spi0Words::host(words).expect("host memory holds it"));
        });
    }

    /// The word at `offset` of `memory` as a read finds it now, unrecorded.
    fn word<I: Instance>(&self, offset: usize) -> u32 {
        let offset = Offset::of_usize(offset).expect("a block's offset");
        self.log
            .sample_at(self.log.memory::<I>(), offset, Width::Word)
    }

    fn spi0_view(&self) -> Spi0Words<Placed<'_, instances::Spi0>> {
        Spi0Words::new(Block::hooked_at(&self.log, instances::Spi0))
    }

    fn flash(
        &self,
    ) -> Flash<
        Placed<'_, instances::Spi0>,
        Placed<'_, instances::Spi1>,
        Placed<'_, instances::HpSysClkrst>,
    > {
        Flash::new(
            FlashController::new(self.spi0_view()),
            FlashCommandPort::new(Spi1Words::new(Block::hooked_at(&self.log, instances::Spi1))),
            self.clock(),
        )
    }

    fn clock(&self) -> FlashControllerClock<Placed<'_, instances::HpSysClkrst>> {
        FlashControllerClock::new(HpSysClkrstFlashClock::new(Block::hooked_at(
            &self.log,
            instances::HpSysClkrst,
        )))
    }

    /// The places written from the journal's entry `from` on.
    fn writes(&self, from: usize) -> Vec<Place> {
        self.written(from).iter().map(Entry::place).collect()
    }

    /// How often core 0's instruction bus was shut from the journal's entry
    /// `from` on, where it was open at that entry.
    fn shuts(&self, from: usize) -> usize {
        let mut before = IbusAccess::Enabled;
        self.log
            .accesses()
            .iter()
            .skip(from)
            .filter(|access| access.direction == Direction::Write)
            .filter_map(|access| {
                access.by(|at| {
                    CacheBoot::<Hooked<'_, Probe, instances::Cache>>::new(Block::hooked(at))
                        .read_l1_icache_ctrl()
                        .l1_icache_shut_ibus0()
                })
            })
            .filter(|now| {
                let shut = before == IbusAccess::Enabled && *now == IbusAccess::Disabled;
                before = *now;
                shut
            })
            .count()
    }

    /// The writes made from the journal's entry `from` on, the cache's left
    /// out.
    fn written(&self, from: usize) -> Vec<Entry> {
        self.log
            .accesses()
            .iter()
            .skip(from)
            .filter(|access| access.direction == Direction::Write && access.region != CACHE)
            .copied()
            .collect()
    }

    fn entries(&self) -> usize {
        self.log.accesses().len()
    }

    /// SPI0's set-up words read as the loader leaves them.
    fn assert_set_up(&self) {
        for (offset, word) in SET_UP_WORDS {
            assert_eq!(
                self.word::<instances::Spi0>(offset),
                word,
                "SPI0's word at {offset:#x}"
            );
        }
        assert_eq!(
            self.word::<instances::Spi1>(spi1_words::clock::OFFSET),
            0x8000_0000,
            "SPI1's clock"
        );
        let timing = self.spi0_view().read_spi_mem_timing_cali();
        assert!(timing.spi_mem_timing_clk_ena() && !timing.spi_mem_timing_cali());
        assert_eq!(timing.spi_mem_extra_dummy_cyclelen().get(), 0);
        assert_eq!(
            self.word::<instances::Spi1>(spi1_words::timing_cali::OFFSET),
            0,
            "SPI1's timing"
        );
    }
}

const IDLE: BootWait = wait("flash-idle");
const NOT_AT_REST: WaitFailure = WaitFailure::TimedOut("flash-idle");

const INTERFACE: Place = Place::at(SPI0, offset!(spi_mem_cache_fctrl::OFFSET));
const CLOCK: Place = Place::at(KEEPER, offset!(flash_ctrl0::OFFSET));

/// The interface's word as the loader leaves it, open, and closed.
const OPEN: Entry = INTERFACE.stores(0x4000_0005);
const CLOSED: Entry = INTERFACE.stores(0xc000_0005);

impl Board {
    fn cache(&self) -> L1Cache<Placed<'_, instances::Cache>> {
        L1Cache::new(CacheBoot::new(Block::hooked_at(
            &self.log,
            instances::Cache,
        )))
    }

    /// Core 0's instruction fetch now.
    fn fetch(&self) -> Fetch {
        self.log.answers().caches.fetch(Core::Zero)
    }

    /// `operation` of the driver under a deadline.
    fn drive<T>(
        &self,
        operation: impl FnOnce(
            &mut Flash<
                Placed<'_, instances::Spi0>,
                Placed<'_, instances::Spi1>,
                Placed<'_, instances::HpSysClkrst>,
            >,
            &BootDeadline<'_, ReadTime<'_, Stand>>,
        ) -> T,
    ) -> T {
        let ticking = self.log.read_time();
        let deadline =
            BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&ticking, budget());
        operation(&mut self.flash(), &deadline)
    }

    /// The take as the bootstrap composes it: fetch suspended for a
    /// difference alone.
    fn take(&self) -> Result<FlashStart, WaitFailure> {
        self.drive(|flash, deadline| match flash.compare() {
            Found::AsWanted(start) => Ok(start),
            Found::Differs(difference) => {
                let mut cache = self.cache();
                difference.set_up(&suspend(&mut cache), IDLE, deadline)
            }
        })
    }

    /// The input timing the words hold, for the command port's reads and
    /// for the cache's.
    fn timing(&self) -> (InputTiming, U32<3>) {
        let spi0 = self.spi0_view();
        let mode = spi0.read_spi_mem_din_mode();
        let num = spi0.read_spi_mem_din_num();
        let spi1 = Spi1Words::new(Block::hooked_at(&self.log, instances::Spi1));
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

/// Core 0's fetch suspended over a cache whose every flag comes.
fn suspend<'a, 'b>(
    cache: &'a mut L1Cache<Placed<'b, instances::Cache>>,
) -> Suspended<'a, CORE_0, Placed<'b, instances::Cache>> {
    cache
        .instruction_cache::<CORE_0>()
        .shut()
        .autoload_ended()
        .ok()
        .and_then(|shut| shut.preload_ended().ok())
        .and_then(|shut| shut.sync_idle().ok())
        .and_then(|shut| shut.lock_idle().ok())
        .and_then(|quiet| {
            quiet
                .freeze(|freezing| freezing.frozen().map_err(drop))
                .ok()
        })
        .and_then(|thawing| thawing.thawed().ok())
        .expect("every flag comes")
}

const KEPT: FlashStart = FlashStart {
    controllers: Words::Equal,
    clock: Words::Equal,
};

#[test]
fn a_take_after_the_vendor_s_loader_keeps_the_controllers_and_writes_the_keeper_s_clock_at_rest() {
    let board = Board::after_the_loader(LOADER_CLOCK);
    let from = board.entries();
    assert_eq!(
        board.take(),
        Ok(FlashStart {
            controllers: Words::Equal,
            clock: Words::Differs,
        })
    );
    assert_eq!(board.writes(from), [INTERFACE, CLOCK, INTERFACE]);
    assert_eq!(board.clock().read(), START_CLOCK);
    assert_eq!(board.log.answers().pulses.get(), 0, "no reset");
    assert_eq!((board.shuts(from), board.fetch()), (1, Fetch::Open));
    board.assert_set_up();
    let from = board.entries();
    assert_eq!(board.take(), Ok(KEPT), "a second take");
    assert_eq!(board.writes(from), []);
    assert_eq!(board.shuts(from), 0, "a take that keeps suspends nothing");
}

/// One byte of the window, `distance` bytes behind its base: where it lies and
/// where it ends.
fn span(distance: u32) -> (Address<Image>, Address<Image>) {
    let start = WINDOW
        .virtual_base()
        .checked_add(Offset::new(distance))
        .expect("the window's address");
    (start, Address::new(start.get() + 1))
}

/// The image whose page 7 shows at the window's entry 3.
const IMAGE: FlashImage = FlashImage {
    start: Address::new(0x4_0000),
};

#[test]
fn a_take_that_finds_either_controller_otherwise_resets_both_and_sets_both_up() {
    for (name, leave) in [
        (
            "the ROM's chip-select times on SPI0",
            (|board| {
                // The ROM: setup 1 and hold 2.
                board.left_spi0(|spi0| {
                    spi0.modify_spi_mem_ctrl2(|w| {
                        w.set_spi_mem_cs_setup_time(U32::constant::<1>())
                            .set_spi_mem_cs_hold_time(U32::constant::<2>());
                    });
                });
            }) as fn(&Board),
        ),
        ("a divided clock on SPI1", |board| {
            board.left(instances::Spi1, spi1_words::clock::OFFSET, 0x0003_0103);
        }),
        ("the timing of a tuning before", Board::tuned),
        ("an input's delay on SPI0 alone", |board| {
            board.left(instances::Spi0, spi_mem_din_mode::OFFSET, 0x0249_2492);
        }),
        ("the extra dummy on SPI1 alone", |board| {
            board.left(
                instances::Spi1,
                spi1_words::timing_cali::OFFSET,
                0x0000_000a,
            );
        }),
        ("the MMU's pages of the reset", |board| {
            board.left(instances::Spi0, spi_mem_mmu_power_ctrl::OFFSET, 0x1320_0000);
        }),
        ("the interface closed", |board| {
            board.left(instances::Spi0, spi_mem_cache_fctrl::OFFSET, 0xc000_0005);
        }),
    ] {
        let board = Board::after_the_loader(START_CLOCK);
        leave(&board);
        // An entry of the flash MMU, which the reset keeps.
        let (start, end) = span(0x3_0000);
        assert_eq!(
            board
                .flash()
                .map_image(IMAGE, start, end)
                .map(|mapped| mapped.range().len),
            Ok(WINDOW.page_bytes()),
            "the entry is free"
        );
        let from = board.entries();
        assert_eq!(
            board.take(),
            Ok(FlashStart {
                controllers: Words::Differs,
                clock: Words::Equal,
            }),
            "{name}"
        );
        // The keeper's clock, already the start's, is not written.
        assert_eq!(board.writes(from), SET_UP_WRITES, "{name}");
        // The pulse reaches both controllers: a word of SPI1's that the set-up does not write is
        // the reset's.
        assert_eq!(
            board.word::<instances::Spi1>(spi1_words::ctrl::OFFSET),
            0x002c_a00c,
            "{name}"
        );
        the_reset_waits_for_the_controller_at_rest_and_the_open_is_last(&board, from);
        assert_eq!(board.log.answers().pulses.get(), 1, "one pulse");
        assert!(
            !asserted(
                board
                    .log
                    .word(KEEPER, offset!(flash_ctrl0::OFFSET))
                    .unwrap()
            ),
            "the resets released"
        );
        assert_eq!((board.shuts(from), board.fetch()), (1, Fetch::Open));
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
        assert_eq!(board.take(), Ok(KEPT), "a second take");
        assert_eq!(board.writes(from), []);
    }
}

/// [`SET_UP_WRITES`] with the start's clock written before the interface
/// opens.
fn set_up_and_clock() -> Vec<Place> {
    let mut writes = SET_UP_WRITES.to_vec();
    writes.insert(writes.len() - 1, CLOCK);
    writes
}

#[test]
fn a_take_that_finds_the_controllers_and_the_clock_otherwise_brings_them_to_rest_once() {
    let board = Board::after_the_loader(LOADER_CLOCK);
    board.tuned();
    let from = board.entries();
    assert_eq!(
        board.take(),
        Ok(FlashStart {
            controllers: Words::Differs,
            clock: Words::Differs,
        })
    );
    assert_eq!(board.writes(from), set_up_and_clock());
    the_reset_waits_for_the_controller_at_rest_and_the_open_is_last(&board, from);
    assert_eq!((board.shuts(from), board.fetch()), (1, Fetch::Open));
    board.assert_set_up();
    assert_eq!(board.clock().read(), START_CLOCK);
}

/// In the journal from `from` on: the interface closed, then the idle flag
/// read until it is set, then the pulse; no word written between the close
/// and the pulse, the flag not read again after it, and the interface open
/// by the last write to a controller alone.
fn the_reset_waits_for_the_controller_at_rest_and_the_open_is_last(board: &Board, from: usize) {
    let flag = Place::at(SPI0, offset!(spi_smem_axi_addr_ctrl::OFFSET));
    let entries: Vec<Entry> = board.log.accesses().into_iter().skip(from).collect();
    /// Whether the interface's word closes it.
    fn is_closing(at: &Probe) -> bool {
        Spi0Words::<Hooked<'_, Probe, instances::Spi0>>::new(Block::hooked(at))
            .read_spi_mem_cache_fctrl()
            .spi_close_axi_inf_en()
    }
    let steps: Vec<Entry> = entries
        .into_iter()
        .filter(|entry| entry.direction == Direction::Write || entry.place() == flag)
        .collect();
    let close = steps
        .iter()
        .position(|step| step.direction == Direction::Write && step.by(is_closing) == Some(true))
        .expect("the interface is closed");
    let idle = |step: &Entry| {
        assert_eq!((step.direction, step.place()), (Direction::Read, flag));
        step.by(|at| {
            Spi0Words::<Hooked<'_, Probe, instances::Spi0>>::new(Block::hooked(at))
                .read_spi_smem_axi_addr_ctrl()
                .spi_all_axi_trans_afifo_empty()
        })
    };
    let (looks, writes) = steps[close + 1..].split_at(
        steps[close + 1..]
            .iter()
            .position(|step| step.direction == Direction::Write)
            .expect("the pulse"),
    );
    let looks: Vec<_> = looks.iter().map(idle).collect();
    let [busy @ .., at_rest] = &looks[..] else {
        panic!("a look at the flag before the pulse")
    };
    assert!(
        !busy.is_empty() && busy.iter().all(|look| *look == Some(false)),
        "the last transfer still ran: {looks:?}"
    );
    assert_eq!(*at_rest, Some(true), "then the pulse, at once");
    let pulse = &writes[0];
    assert_eq!(pulse.direction, Direction::Write);
    let resets = pulse.by(|at| {
        let word = HpSysClkrstFlashClock::<Hooked<'_, Probe, instances::HpSysClkrst>>::new(
            Block::hooked(at),
        )
        .read_flash_ctrl0();
        [word.reg_flash_axi_rst_en(), word.reg_flash_apb_rst_en()]
    });
    assert_eq!(
        resets,
        Some([Reset::Asserted; 2]),
        "the pulse's first write"
    );
    assert!(
        !writes[1..].iter().any(|step| step.place() == flag),
        "no wait after the pulse"
    );
    let opens: Vec<usize> = steps
        .iter()
        .enumerate()
        .skip(close)
        .filter(|(_, step)| step.by(is_closing) == Some(false))
        .map(|(index, _)| index)
        .collect();
    let last = steps
        .iter()
        .rposition(|step| {
            step.direction == Direction::Write && step.region != KEEPER && step.region != CACHE
        })
        .expect("a controller is written");
    assert_eq!(opens, [last], "opened once, by the last write");
}

#[test]
fn a_controller_that_never_comes_to_rest_is_not_reset_and_its_interface_is_open_again() {
    // The take: it finds the ROM's chip-select times and another clock.
    let board = Board::after_the_loader(LOADER_CLOCK);
    board.left_spi0(|spi0| {
        spi0.modify_spi_mem_ctrl2(|w| {
            w.set_spi_mem_cs_setup_time(U32::constant::<1>());
        });
    });
    board.log.answers().transfers.set(NEVER);
    let found = board.word::<instances::Spi0>(spi_mem_ctrl2::OFFSET);
    let from = board.entries();
    assert_eq!(board.take(), Err(NOT_AT_REST));
    assert_eq!(
        board.written(from),
        [CLOSED, OPEN],
        "closed, and opened as it was; nothing else, the clock neither"
    );
    assert_eq!(board.log.answers().pulses.get(), 0, "no reset");
    assert_eq!(board.word::<instances::Spi0>(spi_mem_ctrl2::OFFSET), found);
    assert_eq!(board.clock().read(), LOADER_CLOCK);
    assert_eq!((board.shuts(from), board.fetch()), (1, Fetch::Open));
    // Once its transfers end, the same take sets it up.
    board.log.answers().transfers.set(Transfers::End);
    assert_eq!(
        board.take().map(|start| start.controllers),
        Ok(Words::Differs)
    );
    board.assert_set_up();
}

fn read_words(board: &Board, address: u32, words: usize) -> Result<Vec<u32>, BootFailure> {
    let mut destination = vec![0; words];
    board
        .drive(|flash, deadline| {
            read(
                &mut flash.port,
                FLASH,
                Address::new(address),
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
        [
            (0x100, Some(Index::constant::<511>())),
            (0x140, Some(Index::constant::<511>())),
            (0x180, Some(Index::constant::<255>()))
        ]
    );
    // Up to the flash's last word.
    assert_eq!(
        read_words(&board, FLASH.capacity.get() - 4, 1),
        Ok(vec![flash_word(FLASH.capacity.get() / 4 - 1)])
    );
}

#[test]
fn a_read_outside_the_flash_or_misaligned_touches_no_word() {
    let board = Board::after_the_loader(START_CLOCK);
    let from = board.entries();
    for (address, failure) in [
        (2, FlashFailure::Misaligned),
        (FLASH.capacity.get() - 4, FlashFailure::OutsideFlash),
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
    vec![[0; TUNING_PAGE_BYTES.get() as usize / 4]; PAGES]
        .into_boxed_slice()
        .try_into()
        .expect("the region's pages")
}

/// The region's pages as the cache reads them: each candidate reads a page
/// of its own, so a candidate that `cache_good` does not name reads its
/// page corrupted by its last word.
fn mapped(cache_good: u16) -> Box<[TuningPage; PAGES]> {
    let words = usize::try_from(TUNING_PAGE_BYTES.get() / 4).expect("a page's words");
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

/// The set of these candidates.
fn candidates(of: core::ops::RangeInclusive<usize>) -> Candidates {
    of.map(|at| Candidate::new(at).expect("a candidate"))
        .fold(Candidates::NONE, Candidates::with)
}

/// A sweep on `board` over the pages as the cache reads them.
fn sweep_on(board: &Board, mapped: &[TuningPage; PAGES]) -> Result<FlashTiming, BootFailure> {
    board.log.answers().applied.set(0);
    // What lies in the reference before the sweep reads it is nobody's.
    let mut reference = region();
    reference.as_flattened_mut().fill(u32::MAX);
    board.drive(|flash, deadline| {
        let mut cache = board.cache();
        flash.tune(
            &suspend(&mut cache),
            TuningRegion {
                flash_address: Address::new(REGION_ADDRESS),
                mapped,
                reference: &mut reference,
            },
            TuningProfile {
                flash: FLASH,
                timings: &TIMINGS,
                waits: TuningWaits {
                    command: wait("flash-command"),
                    idle: IDLE,
                },
            },
            deadline,
        )
    })
}

/// The writes from `from` on without the command port's transactions',
/// each of which writes SPI1's words but its clock and its timing.
fn sweep_writes(board: &Board, from: usize) -> Vec<Place> {
    board
        .writes(from)
        .into_iter()
        .filter(|place| {
            place.region() != SPI1
                || [
                    Place::at(SPI1, offset!(spi1_words::clock::OFFSET)),
                    Place::at(SPI1, offset!(spi1_words::timing_cali::OFFSET)),
                ]
                .contains(place)
        })
        .collect()
}

/// The writes that move the clock to the sweep's rate, SPI1's dummy input
/// left out ([`sweep_writes`]).
const TO_THE_SWEEP: [Place; 6] = [
    INTERFACE,
    CLOCK,
    Place::at(SPI0, offset!(spi_mem_clock::OFFSET)),
    Place::at(SPI1, offset!(spi1_words::clock::OFFSET)),
    Place::at(SPI0, offset!(spi_mem_ctrl::OFFSET)),
    INTERFACE,
];

/// The writes of one timing.
const TIMING: [Place; 8] = [
    INTERFACE,
    Place::at(SPI0, offset!(spi_mem_din_mode::OFFSET)),
    Place::at(SPI0, offset!(spi_mem_din_num::OFFSET)),
    Place::at(SPI0, offset!(spi_mem_timing_cali::OFFSET)),
    Place::at(SPI0, offset!(spi_mem_timing_cali::OFFSET)),
    Place::at(SPI1, offset!(spi1_words::timing_cali::OFFSET)),
    Place::at(SPI0, offset!(spi_mem_timing_cali::OFFSET)),
    INTERFACE,
];

/// The writes of a sweep that applies `timings` timings.
fn swept(timings: usize) -> Vec<Place> {
    let mut writes = TO_THE_SWEEP.to_vec();
    for _ in 0..timings {
        writes.extend(TIMING);
    }
    writes
}

/// The sweep's flash clock, by the driver's cited source.
fn assert_tuning_clock(board: &Board) {
    let clock = board.clock().read();
    assert_eq!((clock.source.get(), clock.divider), (1, 3), "120 MHz");
}

#[test]
fn the_sweep_applies_the_middle_of_the_candidates_that_pass_both_reads() {
    let board = Board::after_the_loader(START_CLOCK);
    board.log.answers().direct_good.set(0b1_1111_1000); // 3..=8
    let from = board.entries();
    assert_eq!(
        sweep_on(&board, &mapped(0b11_1111_0000)), // 4..=9
        Ok(FlashTiming {
            chosen: Candidate::constant::<6>(),
            direct: candidates(3..=8),
            cached: candidates(4..=8),
        })
    );
    // Twelve direct candidates, six of them cached, the chosen one.
    assert_eq!(sweep_writes(&board, from), swept(12 + 6 + 1));
    assert_eq!(
        (board.shuts(from), board.fetch()),
        (1, Fetch::Open),
        "one suspension holds the whole sweep"
    );
    assert_eq!(board.timing(), (TIMINGS[6], TIMINGS[6].extra_dummy));
    assert_tuning_clock(&board);
    assert!(board.spi0_view().read_spi_mem_ctrl().spi_mem_fdummy_rin());
    // The prefix and the region before the clock moves, then the prefix
    // at each candidate.
    let read = Some(Index::constant::<511>());
    let prefix = [(0, read), (64, read)];
    let mut expected = prefix.to_vec();
    expected.extend(
        (REGION_ADDRESS..REGION_ADDRESS + 16 * TUNING_PAGE_BYTES.get())
            .step_by(64)
            .map(|address| (address, read)),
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
    assert!(sweep_on(&board, &mapped(0xfff)).is_ok());
    let cache_dummies: Vec<u32> = board
        .written(from)
        .windows(2)
        .filter(|pair| pair[0].place() == Place::at(SPI0, offset!(spi_mem_din_num::OFFSET)))
        .map(|pair| pair[1].by(cache_dummy).expect("SPI0's timing word"))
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
    assert!(sweep_on(&board, &mapped(0xfff)).is_ok());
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
            Place::at(SPI0, offset!(spi_mem_clock::OFFSET)),
            Place::at(SPI1, offset!(spi1_words::clock::OFFSET)),
            Place::at(SPI0, offset!(spi_mem_ctrl::OFFSET)),
            Place::at(SPI1, offset!(spi1_words::ctrl::OFFSET)),
            INTERFACE,
        ]
    );
}

/// The cache's extra dummy cycles in SPI0's timing word.
fn cache_dummy(at: &Probe) -> u32 {
    Spi0Words::<Hooked<'_, Probe, instances::Spi0>>::new(Block::hooked(at))
        .read_spi_mem_timing_cali()
        .spi_mem_extra_dummy_cyclelen()
        .get()
}

/// The way back in the run from `from` on, whose last writes it is: the
/// take's set-up after one reset and the start's clock, with nothing of
/// the sweep left.
fn assert_rolled_back(board: &Board, from: usize) {
    let writes = board.writes(from);
    let way_back = set_up_and_clock();
    assert!(writes.ends_with(&way_back), "{writes:?}");
    assert_eq!(board.log.answers().pulses.get(), 1, "one pulse");
    assert_eq!(board.clock().read(), START_CLOCK);
    assert_eq!(board.fetch(), Fetch::Open, "fetch runs again");
    board.assert_set_up();
    assert_eq!(board.take(), Ok(KEPT), "a take after it finds its set-up");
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
        let from = board.entries();
        assert_eq!(
            sweep_on(&board, &mapped(cached)),
            Err(BootFailure::Flash(FlashFailure::NoStableWindow))
        );
        let mut expected = swept(timings);
        expected.extend(set_up_and_clock());
        assert_eq!(sweep_writes(&board, from), expected);
        assert_rolled_back(&board, from);
    }
}

#[test]
fn a_page_no_candidate_read_that_reads_back_otherwise_goes_back_too() {
    for page in 0..UNTOUCHED {
        let board = Board::after_the_loader(START_CLOCK);
        let from = board.entries();
        let mut pages = mapped(0xfff);
        pages[page][0] ^= 0x8000_0000;
        assert_eq!(
            sweep_on(&board, &pages),
            Err(BootFailure::Flash(FlashFailure::CacheMismatch)),
            "page {page}"
        );
        // The way back runs under the sweep's own suspension.
        assert_eq!(board.shuts(from), 1);
        assert_rolled_back(&board, from);
    }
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
        let from = board.entries();
        assert_eq!(
            sweep_on(&board, &mapped(0xfff)),
            Err(NOT_AT_REST.into()),
            "{closes} closes end"
        );
        // Then the failed write's close and the way back's, each opened.
        let mut expected = applied.map(swept).unwrap_or_default();
        expected.extend([INTERFACE; 4]);
        assert_eq!(sweep_writes(&board, from), expected, "{closes} closes end");
        assert_eq!(board.written(from).last(), Some(&OPEN));
        assert_eq!(board.log.answers().pulses.get(), 0, "no reset");
        assert_eq!(board.fetch(), Fetch::Open, "fetch runs again");
        match applied {
            None => assert_eq!(board.clock().read(), START_CLOCK),
            Some(_) => assert_tuning_clock(&board),
        }
    }
}

#[test]
fn a_span_s_entry_maps_its_page_and_one_past_the_table_or_the_page_field_is_refused() {
    let board = Board::after_the_loader(START_CLOCK);
    let page = WINDOW.page_bytes().get();
    let from = board.entries();
    let entries = u32::try_from(ENTRIES).expect("the table's entries");
    for (image, distance, failure) in [
        (IMAGE, entries * page, MmuFailure::OutsideWindow),
        (
            FlashImage {
                start: Address::new(page << PAGE_BITS),
            },
            0,
            MmuFailure::PhysicalRange,
        ),
    ] {
        let (start, end) = span(distance);
        assert_eq!(
            board.flash().map_image(image, start, end),
            Err(BootFailure::Mmu(failure))
        );
    }
    assert_eq!(board.entries(), from, "no word read or written");

    // An invalid entry's word names page 0: it is written all the same.
    let zero = FlashImage {
        start: Address::new(0),
    };
    let (start, end) = span(0);
    assert!(board.flash().map_image(zero, start, end).is_ok());
    assert!(board.spi0_view().read_mmu_item_content().valid());
    // The one content word of the journal's memory answers for every
    // entry: another page finds it occupied.
    let (start, end) = span(0x3_0000);
    assert_eq!(
        board.flash().map_image(IMAGE, start, end),
        Err(BootFailure::Mmu(MmuFailure::Occupied))
    );

    let board = Board::after_the_loader(START_CLOCK);
    assert!(board.flash().map_image(IMAGE, start, end).is_ok());
    let view = board.spi0_view();
    let content = view.read_mmu_item_content();
    assert!(content.valid() && !content.sensitive());
    assert_eq!(content.paddr().get(), 7);
    assert_eq!(view.read_spi_mem_mmu_item_index().spi_mmu_item_index(), 3);
}
