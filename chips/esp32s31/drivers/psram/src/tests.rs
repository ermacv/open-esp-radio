//! The bring-up over a journal of register accesses, the PSRAM answered by
//! the command port's model and every other word as written; the analog bus
//! and the cache's sync engine are fakes of their family traits. What the
//! hardware saw, what the PSRAM's mode registers hold after it, and who
//! holds the MMU's owner at each end.

use core::cell::RefCell;
use std::vec::Vec;

use oer_chips_esp32s31_ip_hp_alive_sys_block::PllGates;
use oer_chips_esp32s31_ip_hp_sys_clkrst_block::BootClocks;
use oer_chips_esp32s31_ip_i2c_ana_mst_block::{FieldValue, Request, routed_field};
use oer_chips_esp32s31_ip_iomux_mspi_pin_block::PsramPads;
use oer_chips_esp32s31_ip_memspi2_block::{
    Entry as MmuEntry, EntryIndex, PHYSICAL_PAGES, PsramController, PsramMmu,
};
use oer_chips_esp32s31_ip_memspi3_block::PsramCommandPort;
use oer_chips_esp32s31_ip_memspi3_model::Completion;
use oer_chips_esp32s31_ip_pmu_block::{ActivePower, BootPower};
use oer_chips_esp32s31_pac::{
    dictionaries::{ClockGate, MspiClockDivision, Reset},
    hp_alive_sys::HpAliveSysPllClock,
    hp_sys_clkrst::HpSysClkrstBootClock,
    iomux_mspi_pin::IomuxMspiPsramPins,
    pmu::{PmuActiveCkPower, PmuBootClock},
    spi_mem_s::{Memspi2Psram, Memspi2PsramMmu},
    spi1_mem_s::Memspi3Psram,
};
use oer_chips_esp32s31_testing_models::{
    psram::{Psram as Model, Transaction},
    regions,
};
use oer_chips_family_boot::{
    Access, BootFailure, Busy, MmuFailure,
    analog::{AnalogBus, FieldBus},
    cache::{CacheFailure, CacheGeometry, CacheSyncRegisters, LineRange, SyncCommand},
    mmu::{Entry, MappedRange, MmuRegisters, MmuWindow, map},
    wait::{BootBudget, BootDeadline, BootWait, BoundedWait, WaitFailure},
};
use oer_devices_ap_octal_psram_device::registers::mr2;
use oer_devices_ap_octal_psram_model::Command;
use oer_portable_bounded::bits::U32;
use oer_portable_clock::Clock;
use oer_portable_mmio::{Block, hook::Hooked};
use oer_portable_time::{Duration, Instant};
use oer_portable_time_virtual::VirtualCounter;
use oer_tools_test_journal::{
    Answers, Direction, JournalBlock, JournalLog, Read, Region, Write, offset,
};

use crate::sequence::{Mapped, Mmu, WINDOW, start};
use crate::{PsramDevices, PsramProfile, PsramStartFailure, PsramWaits, Size};

const MIB: u32 = 1024 * 1024;

/// The journal's time, moved a microsecond at every read: the journal
/// stamps each write with it.
struct Ticking<'a>(&'a VirtualCounter);

impl Clock for Ticking<'_> {
    fn now(&self) -> Instant {
        self.0.advance(1);
        Instant::from_micros(u64::from(self.0.now()))
    }
}

const fn wait(name: &'static str, bound: Duration) -> BootWait {
    match BootWait::new(name, bound) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
}

const WAITS: PsramWaits = PsramWaits {
    supply_settle: wait("psram-supply", Duration::from_micros(1000)),
    memory_pll_analog: wait("psram-mpll-analog", Duration::from_micros(1000)),
    transaction: wait("psram-transaction", Duration::from_micros(50)),
    cache_sync: wait("cache-sync", Duration::from_micros(50)),
};

/// A field of the memory PLL's analog block, placed: what the profile
/// carries to the bus.
const ANALOG: FieldValue<Request> = const {
    match routed_field(oer_chips_esp32s31_pac::analog_i2c::mpll::ir_cal_ext_cap::IR_CAL_EXT_CAP) {
        Some(field) => match field.place(3) {
            Some(value) => value,
            None => panic!("3 fits the field"),
        },
        None => panic!("a host serves the memory PLL's block"),
    }
};

fn profile(bytes: u32) -> PsramProfile {
    PsramProfile::octal(Size::new(usize::try_from(bytes).unwrap()).unwrap(), ANALOG)
}

const GEOMETRY: CacheGeometry<()> = CacheGeometry {
    line_bytes: 64,
    data: (),
    writeback_passes: 2,
    instruction: Some(()),
};

/// The mode registers a die leaves after its reset, MR2 naming 16 MiB.
const REGISTERS: [u8; 10] = [0xa5, 0x0d, 0xc5, 0xa5, 0xa5, 0xa5, 0xa5, 0xa5, 0xa5, 0xa5];

/// The analog bus, off: switched on, it writes a field to its end, or
/// never ends one, and notes where in the journal and when it wrote.
struct Bus<'a> {
    clock: &'a VirtualCounter,
    accesses: &'a dyn Fn() -> usize,
    stuck: bool,
    seen: RefCell<Vec<Seen>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Seen {
    On,
    Field {
        value: FieldValue<Request>,
        after: usize,
        at: Instant,
    },
    Off,
}

struct BusOn<'b, 'a>(&'b Bus<'a>);

impl Drop for BusOn<'_, '_> {
    fn drop(&mut self) {
        self.0.seen.borrow_mut().push(Seen::Off);
    }
}

impl FieldBus for BusOn<'_, '_> {
    type Value = FieldValue<Request>;
    type Fault = WaitFailure;
    fn write_field<C: Clock + ?Sized>(
        &mut self,
        value: FieldValue<Request>,
        wait: BoundedWait<'_, '_, C>,
    ) -> Result<(), WaitFailure> {
        if self.0.stuck {
            return wait.poll(|| None::<()>);
        }
        self.0.seen.borrow_mut().push(Seen::Field {
            value,
            after: (self.0.accesses)(),
            at: Instant::from_micros(u64::from(self.0.clock.now())),
        });
        Ok(())
    }
}

impl<'a> AnalogBus for Bus<'a> {
    type Value = FieldValue<Request>;
    type Fault = WaitFailure;
    type On<'b>
        = BusOn<'b, 'a>
    where
        Self: 'b;
    fn on(&mut self) -> BusOn<'_, 'a> {
        self.seen.borrow_mut().push(Seen::On);
        BusOn(self)
    }
}

/// The cache's sync engine: it notes each range and command, and ends a
/// command at its first poll, or never.
struct Cache<'a> {
    accesses: &'a dyn Fn() -> usize,
    stuck: bool,
    asked: Asked,
}

/// What the cache's sync engine was asked.
#[derive(Default)]
struct Asked {
    seen: Vec<(u32, u32)>,
    /// The journal's length at each range.
    after: Vec<usize>,
    commands: Vec<SyncCommand>,
}

impl CacheSyncRegisters for Cache<'_> {
    type Map = ();
    fn set_range(&mut self, _: Access<'_>, (): (), range: LineRange) -> Result<(), CacheFailure> {
        self.asked.seen.push((range.start(), range.size()));
        self.asked.after.push((self.accesses)());
        Ok(())
    }
    fn start(&mut self, _: Access<'_>, command: SyncCommand) -> Result<(), Busy> {
        self.asked.commands.push(command);
        Ok(())
    }
    fn done(&self, _: Access<'_>) -> bool {
        !self.stuck
    }
}

/// The PSRAM MMU's content word.
const CONTENT: oer_portable_address_space::Offset =
    offset!(oer_chips_esp32s31_pac::spi_mem_s::mmu_item_content::OFFSET);

/// The command port's model, and the journal time of every write.
struct Timed {
    model: Model,
    /// The PSRAM MMU's content reads as an entry never written.
    forgets_pages: core::cell::Cell<bool>,
    writes: RefCell<Vec<(Region, oer_portable_address_space::Offset, u64)>>,
}

impl Answers for Timed {
    fn written(&self, write: &Write) {
        self.model.written(write);
        self.writes
            .borrow_mut()
            .push((write.region, write.offset, write.now.as_micros()));
    }
    fn answer(&self, read: &Read) -> u32 {
        if self.forgets_pages.get()
            && read.region == regions::memspi2::REGION
            && read.offset == CONTENT
        {
            return 0;
        }
        Answers::answer(&self.model, read)
    }
}

type Log = JournalLog<Timed>;

/// The journal's memories, one a block the bring-up writes.
struct Memories {
    clkrst: JournalBlock,
    pmu: JournalBlock,
    alive: JournalBlock,
    memspi2: JournalBlock,
    memspi3: JournalBlock,
    pins: JournalBlock,
}

fn journal(registers: [u8; 10], completion: Completion) -> (Log, Memories) {
    let mut log = JournalLog::new(Timed {
        model: Model::new(registers, completion),
        forgets_pages: core::cell::Cell::new(false),
        writes: RefCell::new(Vec::new()),
    });
    let memories = Memories {
        clkrst: log.block(regions::hp_sys_clkrst::REGION, 0),
        pmu: log.block(regions::pmu::REGION, 0),
        alive: log.block(regions::hp_alive_sys::REGION, 0),
        memspi2: log.block(regions::memspi2::REGION, 0),
        memspi3: log.block(regions::memspi3::REGION, 0),
        pins: log.block(regions::iomux_mspi_pin::REGION, 0),
    };
    (log, memories)
}

fn mmu<'a>(log: &'a Log, memories: &Memories) -> PsramMmu<Hooked<'a, Log>> {
    PsramMmu::new(Memspi2PsramMmu::new(
        Block::hooked(log, memories.memspi2).unwrap(),
    ))
}

/// What one bring-up answered and what the fakes saw.
struct Run {
    answered: Result<MappedRange, PsramStartFailure<WaitFailure>>,
    /// The owner given back (with the mapping or the failure) wrote its
    /// entry to the PSRAM MMU's words: it is the owner over them.
    owner_returned: bool,
    bus: Vec<Seen>,
    cache: Asked,
}

/// Bring the PSRAM up over `log`, the analog bus stuck or not, the cache's
/// engine stuck or not.
fn run(log: &Log, memories: &Memories, profile: PsramProfile, stuck: (bool, bool)) -> Run {
    let ticking = Ticking(log.time());
    let budget = BootBudget::below(Duration::from_millis(100), Duration::from_secs(9)).unwrap();
    let deadline = BootDeadline::start(&ticking, budget);
    let accesses = || log.accesses().len();
    let mut bus = Bus {
        clock: log.time(),
        accesses: &accesses,
        stuck: stuck.0,
        seen: RefCell::new(Vec::new()),
    };
    let mut cache = Cache {
        accesses: &accesses,
        stuck: stuck.1,
        asked: Asked::default(),
    };
    let mut clocks = BootClocks::new(HpSysClkrstBootClock::new(
        Block::hooked(log, memories.clkrst).unwrap(),
    ));
    let mut power = BootPower::new(PmuBootClock::new(Block::hooked(log, memories.pmu).unwrap()));
    let mut active = ActivePower::new(PmuActiveCkPower::new(
        Block::hooked(log, memories.pmu).unwrap(),
    ));
    let mut gates = PllGates::new(HpAliveSysPllClock::new(
        Block::hooked(log, memories.alive).unwrap(),
    ));
    let mut controller = PsramController::new(Memspi2Psram::new(
        Block::hooked(log, memories.memspi2).unwrap(),
    ));
    let mut port = PsramCommandPort::new(Memspi3Psram::new(
        Block::hooked(log, memories.memspi3).unwrap(),
    ));
    let mut pads = PsramPads::new(IomuxMspiPsramPins::new(
        Block::hooked(log, memories.pins).unwrap(),
    ));
    let result = start(
        PsramDevices {
            clocks: &mut clocks,
            power: &mut power,
            gates: &mut gates,
            active: &mut active,
            analog: &mut bus,
            controller: &mut controller,
            port: &mut port,
            pads: &mut pads,
        },
        mmu(log, memories),
        &mut cache,
        GEOMETRY,
        profile,
        WAITS,
        &deadline,
    );
    let (answered, mut owner) = match result {
        Ok(Mapped { mmu, range }) => (Ok(range), mmu),
        Err(not_mapped) => {
            let failure = not_mapped.failure();
            let (owner, _) = not_mapped.into_parts();
            (Err(failure), owner)
        }
    };
    let before = log.accesses().len();
    owner.write_entry(EntryIndex::new(1023).unwrap(), None);
    let owner_returned = log.accesses()[before..].iter().any(|access| {
        access.region == regions::memspi2::REGION && access.direction == Direction::Write
    });
    Run {
        answered,
        owner_returned,
        bus: bus.seen.take(),
        cache: cache.asked,
    }
}

/// The journal's index and value of the bring-up's writes to `region` at
/// `offset`.
fn writes_at(
    log: &Log,
    region: oer_tools_test_journal::Region,
    at: oer_portable_address_space::Offset,
) -> Vec<(usize, u32)> {
    log.accesses()
        .iter()
        .enumerate()
        .filter(|(_, access)| {
            access.direction == Direction::Write && access.region == region && access.offset == at
        })
        .map(|(index, access)| (index, access.value))
        .collect()
}

fn read(address: u8) -> Transaction {
    Transaction {
        command: Some(Command::ModeRegisterRead),
        address: u32::from(address),
        output: 0,
        dummy_cycles: 16,
    }
}

#[test]
fn a_cold_psram_comes_up_and_maps_its_size_from_the_window_s_first_page() {
    let (log, memories) = journal(REGISTERS, Completion::AfterBusyReads(2));
    let run = run(&log, &memories, profile(16 * MIB), (false, false));
    assert_eq!(
        run.answered,
        Ok(MappedRange {
            virtual_start: oer_chips_esp32s31_ip_memspi2_block::WINDOW_BASE,
            len: 16 * MIB,
        })
    );
    assert!(run.owner_returned, "the mapping holds the MMU's owner");

    // The mode registers: MR0 read latency 6, fixed, drive strength 0;
    // MR4 write latency 3; MR8 burst length 3, row-boundary crossing,
    // burst type and x16 clear; every other bit and every neighbour as
    // read.
    let registers = log.answers().model.registers();
    assert_eq!(registers[0], (0xa5 & 0b1100_0000) | (6 << 2) | (1 << 5));
    assert_eq!(registers[4], (0xa5 & 0b0001_1111) | (3 << 5));
    assert_eq!(registers[8], (0xa5 & 0b1011_0000) | 0b11 | (1 << 3));
    assert_eq!(
        [registers[1], registers[5], registers[9]],
        [0x0d, 0xa5, 0xa5]
    );
    assert_eq!(registers[2], 0xc5, "MR2 is read, never written");
    let transactions = log.answers().model.transactions();
    let write = |address: u8, pair: [u8; 2]| Transaction {
        command: Some(Command::ModeRegisterWrite),
        address: u32::from(address),
        output: u32::from(u16::from_le_bytes(pair)),
        dummy_cycles: 0,
    };
    let commands: Vec<_> = transactions
        .iter()
        .map(|transaction| (transaction.command, transaction.address))
        .collect();
    assert_eq!(
        commands,
        [
            (read(0).command, 0),
            (write(0, [0, 0]).command, 0),
            (read(4).command, 4),
            (write(4, [0, 0]).command, 4),
            (read(8).command, 8),
            (write(8, [0, 0]).command, 8),
            (read(2).command, 2),
        ]
    );
    // A mode register read waits the die's read latency at 250 MHz, 16
    // cycles (esp_psram_impl_ap_oct.c:31-33); a write waits none.
    let dummies: Vec<_> = transactions
        .iter()
        .map(|transaction| (transaction.command, transaction.dummy_cycles))
        .collect();
    assert_eq!(
        dummies,
        [
            (read(0).command, read(0).dummy_cycles),
            (write(0, [0, 0]).command, write(0, [0, 0]).dummy_cycles),
            (read(4).command, 16),
            (write(4, [0, 0]).command, 0),
            (read(8).command, 16),
            (write(8, [0, 0]).command, 0),
            (read(2).command, 16),
        ]
    );
    // The input word is read once a mode register read, never after a
    // write.
    let input_reads = log
        .accesses()
        .iter()
        .filter(|access| {
            access.region == regions::memspi3::REGION
                && access.direction == Direction::Read
                && access.offset == offset!(oer_chips_esp32s31_pac::spi1_mem_s::w::OFFSET)
        })
        .count();
    assert_eq!(input_reads, 4);
    assert_eq!(transactions[1], write(0, [registers[0], 0x0d]));
    assert_eq!(transactions[3], write(4, [registers[4], 0xa5]));
    assert_eq!(transactions[5], write(8, [registers[8], 0xa5]));

    // The family's map selects the size's entries from the first twice (each
    // found free, then each written and read back, which its `Ok` says
    // matched), then the run's own write of entry 1023.
    let mut selected: Vec<u32> = writes_at(
        &log,
        regions::memspi2::REGION,
        offset!(oer_chips_esp32s31_pac::spi_mem_s::mmu_item_index::OFFSET),
    )
    .into_iter()
    .map(|(_, index)| index)
    .collect();
    selected.dedup();
    assert_eq!(
        selected,
        (0..256).chain(0..256).chain([1023]).collect::<Vec<_>>()
    );
    assert_eq!(
        run.cache.seen,
        [(oer_chips_esp32s31_ip_memspi2_block::WINDOW_BASE, 16 * MIB)]
    );
    assert_eq!(run.cache.commands, [SyncCommand::Invalidate]);
    // The lines are dropped after the last entry's write: past it the
    // journal holds the run's own write alone.
    let contents = writes_at(&log, regions::memspi2::REGION, CONTENT);
    let after = run.cache.after[0];
    assert_eq!(contents.iter().filter(|(at, _)| *at < after).count(), 256);
    assert_eq!(contents.len(), 257);
}

#[test]
fn the_controller_is_powered_clocked_and_configured_before_its_mode_registers() {
    let (log, memories) = journal(REGISTERS, Completion::AfterBusyReads(0));
    let run = run(&log, &memories, profile(16 * MIB), (false, false));
    assert!(run.answered.is_ok());
    let clkrst = HpSysClkrstBootClock::new(Block::hooked(&log, memories.clkrst).unwrap());
    let ctrl = clkrst.read_psram_ctrl0();
    assert_eq!(
        (
            ctrl.reg_psram_sys_clk_en(),
            ctrl.reg_psram_pll_clk_en(),
            ctrl.reg_psram_core_clk_en()
        ),
        (ClockGate::Enabled, ClockGate::Enabled, ClockGate::Enabled)
    );
    assert_eq!(
        (ctrl.reg_psram_axi_rst_en(), ctrl.reg_psram_apb_rst_en()),
        (Reset::Released, Reset::Released)
    );
    assert_eq!(ctrl.reg_psram_clk_src_sel().get(), 1, "the memory PLL");
    assert_eq!(clkrst.read_ref_25m_ctrl0().reg_ref_25m_clk_div_num(), 19);
    assert_eq!(clkrst.read_ref_50m_ctrl0().reg_ref_50m_clk_div_num(), 9);
    let pmu = PmuBootClock::new(Block::hooked(&log, memories.pmu).unwrap());
    let ldo = pmu.read_ext_ldo_ctrl();
    assert!(!ldo.ext_cur_lim(), "the current limit ends");
    assert!(ldo.ext_ldo_en_vdet());
    assert_eq!((ldo.ext_ldo_dref().get(), ldo.ext_ldo_mul().get()), (6, 5));
    assert!(pmu.read_psram_cfg().psram_xpd());
    let alive = HpAliveSysPllClock::new(Block::hooked(&log, memories.alive).unwrap());
    assert!(alive.read_hp_clk_ctrl().hp_mpll_500m_clk_en());

    let spi2 = Memspi2Psram::new(Block::hooked(&log, memories.memspi2).unwrap());
    let clock = spi2.read_sram_clk();
    assert_eq!(clock.sclk_equ_sysclk(), MspiClockDivision::Divided);
    assert_eq!(
        (clock.sclkcnt_n(), clock.sclkcnt_h(), clock.sclkcnt_l()),
        (1, 0, 1),
        "500 MHz halved"
    );
    assert!(spi2.read_timing_cali().dll_timing_cali());
    assert!(
        spi2.read_cache_fctrl().axi_req_en(),
        "the cache's access is on"
    );
    let spi3 = Memspi3Psram::new(Block::hooked(&log, memories.memspi3).unwrap());
    let clock = spi3.read_clock();
    assert_eq!(
        (clock.clkcnt_n(), clock.clkcnt_h(), clock.clkcnt_l()),
        (1, 0, 1)
    );
    let pins = IomuxMspiPsramPins::new(Block::hooked(&log, memories.pins).unwrap());
    assert_eq!(pins.read_psram_d_pin0().reg_psram_d_drv().get(), 2);

    // The cache's access is set after MR2's read, the first mode register
    // transaction after the chip select's timing.
    let first_start = writes_at(
        &log,
        regions::memspi3::REGION,
        offset!(oer_chips_esp32s31_pac::spi1_mem_s::cmd::OFFSET),
    )[0]
    .0;
    let chip_select = writes_at(
        &log,
        regions::memspi2::REGION,
        offset!(oer_chips_esp32s31_pac::spi_mem_s::smem_ac::OFFSET),
    );
    assert!(chip_select.last().unwrap().0 < first_start);
    let cache_access = writes_at(
        &log,
        regions::memspi2::REGION,
        offset!(oer_chips_esp32s31_pac::spi_mem_s::cache_fctrl::OFFSET),
    );
    let last_start = writes_at(
        &log,
        regions::memspi3::REGION,
        offset!(oer_chips_esp32s31_pac::spi1_mem_s::cmd::OFFSET),
    )
    .last()
    .unwrap()
    .0;
    assert!(cache_access.iter().all(|(index, _)| *index > last_start));
}

#[test]
fn the_memory_pll_s_analog_setting_is_written_on_a_settled_supply_with_the_bus_on_for_it_alone() {
    let (log, memories) = journal(REGISTERS, Completion::AfterBusyReads(0));
    let run = run(&log, &memories, profile(16 * MIB), (false, false));
    assert!(run.answered.is_ok());
    let [Seen::On, Seen::Field { value, after, .. }, Seen::Off] = run.bus[..] else {
        panic!("the bus is on for one field: {:?}", run.bus);
    };
    assert_eq!(value, ANALOG, "the profile's value");
    let powered = writes_at(
        &log,
        regions::pmu::REGION,
        offset!(oer_chips_esp32s31_pac::pmu::psram_cfg::OFFSET),
    );
    let references = writes_at(
        &log,
        regions::hp_sys_clkrst::REGION,
        offset!(oer_chips_esp32s31_pac::hp_sys_clkrst::ref_25m_ctrl0::OFFSET),
    );
    let gate = writes_at(
        &log,
        regions::hp_alive_sys::REGION,
        offset!(oer_chips_esp32s31_pac::hp_alive_sys::hp_clk_ctrl::OFFSET),
    );
    assert!(
        powered.iter().all(|(index, _)| *index < after),
        "supply first"
    );
    assert!(references.iter().all(|(index, _)| *index >= after));
    assert!(gate.iter().all(|(index, _)| *index >= after));
}

#[test]
fn the_analog_write_waits_the_supply_s_settle_after_the_supply_is_powered() {
    let (log, memories) = journal(REGISTERS, Completion::AfterBusyReads(0));
    let run = run(&log, &memories, profile(16 * MIB), (false, false));
    let Some(Seen::Field { at, .. }) = run.bus.get(1).copied() else {
        panic!("the field is written: {:?}", run.bus);
    };
    // The supply's last write (its current limit lifted) and the memory
    // PLL's analog write, on the journal's one time: the settle lies
    // between them, and no other wait of the run does.
    let supply = offset!(oer_chips_esp32s31_pac::pmu::ext_ldo_ctrl::OFFSET);
    let lifted = log
        .answers()
        .writes
        .borrow()
        .iter()
        .rev()
        .find(|(region, offset, _)| *region == regions::pmu::REGION && *offset == supply)
        .map(|(_, _, now)| *now)
        .unwrap();
    let settled = at.as_micros().checked_sub(lifted).unwrap();
    let bound = WAITS.supply_settle.bound().as_micros();
    assert!(settled >= bound, "{settled} µs after the supply");
    assert!(settled < bound + 50, "{settled} µs: only the settle");
}

#[test]
fn an_analog_write_that_does_not_end_keeps_the_owner_before_the_memory_pll_is_set() {
    let (log, memories) = journal(REGISTERS, Completion::AfterBusyReads(0));
    let run = run(&log, &memories, profile(16 * MIB), (true, false));
    assert_eq!(
        run.answered,
        Err(PsramStartFailure::Analog(WaitFailure::TimedOut(
            "psram-mpll-analog"
        )))
    );
    assert!(run.owner_returned, "the failure gives the owner back");
    assert_eq!(run.bus, [Seen::On, Seen::Off], "the bus is off after it");
    assert!(
        writes_at(
            &log,
            regions::hp_sys_clkrst::REGION,
            offset!(oer_chips_esp32s31_pac::hp_sys_clkrst::ref_25m_ctrl0::OFFSET),
        )
        .is_empty(),
        "no reference set"
    );
    assert!(log.answers().model.transactions().is_empty());
}

#[test]
fn a_density_the_model_does_not_name_maps_nothing_and_keeps_the_owner() {
    for code in [0, 2, 4] {
        let mut registers = REGISTERS;
        registers[2] = mr2::DENSITY.insert_truncated(registers[2], code);
        let (log, memories) = journal(registers, Completion::AfterBusyReads(0));
        let run = run(&log, &memories, profile(16 * MIB), (false, false));
        assert_eq!(
            run.answered,
            Err(PsramStartFailure::UnsupportedDensity(code))
        );
        assert!(run.owner_returned, "the failure gives the owner back");
        assert!(run.cache.seen.is_empty());
        let spi2 = Memspi2Psram::new(Block::hooked(&log, memories.memspi2).unwrap());
        assert!(!spi2.read_cache_fctrl().axi_req_en(), "no cache access");
        assert!(
            !Memspi2PsramMmu::new(Block::hooked(&log, memories.memspi2).unwrap())
                .read_mmu_item_content()
                .valid(),
            "nothing mapped"
        );
    }
}

#[test]
fn a_density_other_than_the_profile_s_maps_nothing() {
    let mut registers = REGISTERS;
    registers[2] = mr2::DENSITY
        .place(mr2::Density::Mib8.code())
        .apply(REGISTERS[2]);
    let (log, memories) = journal(registers, Completion::AfterBusyReads(0));
    let run = run(&log, &memories, profile(16 * MIB), (false, false));
    assert_eq!(
        run.answered,
        Err(PsramStartFailure::DensityMismatch { found: 8 * MIB })
    );
    assert!(run.owner_returned, "the failure gives the owner back");
    assert!(run.cache.seen.is_empty());
}

#[test]
fn every_density_the_model_names_is_its_size() {
    for (density, mib) in [
        (mr2::Density::Mib4, 4),
        (mr2::Density::Mib8, 8),
        (mr2::Density::Mib16, 16),
        (mr2::Density::Mib32, 32),
        (mr2::Density::Mib64, 64),
    ] {
        let mut registers = REGISTERS;
        registers[2] = mr2::DENSITY.place(density.code()).apply(REGISTERS[2]);
        let (log, memories) = journal(registers, Completion::AfterBusyReads(0));
        let run = run(&log, &memories, profile(mib * MIB), (false, false));
        assert_eq!(run.answered.map(|range| range.len), Ok(mib * MIB));
    }
}

#[test]
fn a_mode_register_transaction_that_never_ends_stops_the_bring_up_unmapped() {
    let (log, memories) = journal(REGISTERS, Completion::Never);
    let run = run(&log, &memories, profile(16 * MIB), (false, false));
    assert_eq!(
        run.answered,
        Err(PsramStartFailure::Wait(WaitFailure::TimedOut(
            "psram-transaction"
        )))
    );
    assert!(run.owner_returned, "the failure gives the owner back");
    assert_eq!(log.answers().model.transactions(), [read(0)], "one start");
    assert!(run.cache.seen.is_empty());
}

#[test]
fn a_mapping_whose_lines_are_not_dropped_keeps_the_owner_and_lends_nothing() {
    let (log, memories) = journal(REGISTERS, Completion::AfterBusyReads(0));
    let run = run(&log, &memories, profile(16 * MIB), (false, true));
    assert_eq!(
        run.answered,
        Err(PsramStartFailure::Mapping(BootFailure::Wait(
            WaitFailure::TimedOut("cache-sync")
        )))
    );
    assert!(run.owner_returned, "the failure gives the owner back");
}

#[test]
fn a_page_that_does_not_read_back_keeps_the_owner_and_drops_no_line() {
    let (log, memories) = journal(REGISTERS, Completion::AfterBusyReads(0));
    log.answers().forgets_pages.set(true);
    let run = run(&log, &memories, profile(16 * MIB), (false, false));
    assert_eq!(
        run.answered,
        Err(PsramStartFailure::Mapping(BootFailure::Mmu(
            MmuFailure::Readback
        )))
    );
    assert!(run.owner_returned, "the failure gives the owner back");
    assert!(run.cache.seen.is_empty());
}

#[test]
fn a_valid_entry_without_the_psram_s_flag_stops_the_mapping_unwritten() {
    let (log, memories) = journal(REGISTERS, Completion::AfterBusyReads(0));
    // Valid, naming page 0, which the mapping's first entry is to name.
    Memspi2PsramMmu::new(Block::hooked(&log, memories.memspi2).unwrap()).modify_mmu_item_content(
        |w| {
            w.set_valid();
        },
    );
    let left = log.accesses().len();
    let run = run(&log, &memories, profile(16 * MIB), (false, false));
    assert_eq!(
        run.answered,
        Err(PsramStartFailure::Mapping(BootFailure::Mmu(
            MmuFailure::Occupied
        )))
    );
    assert!(run.owner_returned, "the failure gives the owner back");
    assert!(run.cache.seen.is_empty());
    let contents: Vec<_> = writes_at(&log, regions::memspi2::REGION, CONTENT)
        .into_iter()
        .filter(|(at, _)| *at >= left)
        .collect();
    assert_eq!(contents.len(), 1, "the run's own write alone");
}

/// The driver's table behind a window an entry longer and of twice its
/// pages: what no caller of the family's mapping can name of the
/// driver's own. `BLIND` finds every entry free without asking.
struct Wide<'a, 'b, const BLIND: bool>(Mmu<'b, Hooked<'a, Log>>);

impl<const BLIND: bool> MmuRegisters for Wide<'_, '_, BLIND> {
    const WINDOW: MmuWindow = match MmuWindow::new(
        WINDOW.virtual_base(),
        WINDOW.page_bytes(),
        WINDOW.entries() + 1,
        2 * PHYSICAL_PAGES,
    ) {
        Some(window) => window,
        None => panic!("the test's window"),
    };
    fn read_entry(&mut self, access: Access<'_>, index: u16) -> Entry {
        if BLIND {
            return Entry::Free;
        }
        self.0.read_entry(access, index)
    }
    fn write_entry(&mut self, access: Access<'_>, index: u16, page: u32) {
        self.0.write_entry(access, index, page);
    }
}

#[test]
fn a_page_past_the_field_maps_nothing_and_an_index_past_the_table_touches_no_word() {
    let base = WINDOW.virtual_base();
    let page = WINDOW.page_bytes();
    let (log, memories) = journal(REGISTERS, Completion::Never);
    let mut owner = mmu(&log, &memories);
    assert_eq!(
        map(
            &mut Wide::<false>(Mmu(&mut owner)),
            base,
            PHYSICAL_PAGES * page,
            page
        ),
        Err(BootFailure::Mmu(MmuFailure::Readback)),
        "a page past the page field is written invalid"
    );
    let content = Memspi2PsramMmu::new(Block::hooked(&log, memories.memspi2).unwrap())
        .read_mmu_item_content();
    assert!(!content.valid());

    let past = base + u32::from(WINDOW.entries()) * page;
    let before = log.accesses().len();
    assert_eq!(
        map(&mut Wide::<false>(Mmu(&mut owner)), past, 0, page),
        Err(BootFailure::Mmu(MmuFailure::Occupied))
    );
    assert_eq!(
        map(&mut Wide::<true>(Mmu(&mut owner)), past, 0, page),
        Err(BootFailure::Mmu(MmuFailure::Readback))
    );
    assert_eq!(log.accesses().len(), before, "no word read or written");

    let last = u32::from(WINDOW.entries() - 1) * page;
    assert_eq!(
        map(&mut Mmu(&mut owner), base + last, 7 * page, page).map(|mapped| mapped.len),
        Ok(page)
    );
    assert_eq!(
        owner.read_entry(EntryIndex::new(usize::from(WINDOW.entries() - 1)).unwrap()),
        MmuEntry::Page(U32::constant::<7>())
    );
}

#[test]
fn the_profile_s_supply_is_the_ldo_codes_that_give_exactly_1800_mv() {
    let level = crate::sequence::SUPPLY;
    assert_eq!((level.dref.get(), level.mul.get()), (6, 5));
    // vref 16 (10 + 6) with mul 5: the formula gives 1800 mV exactly.
    assert_eq!((10 + 6) * (4 + 5) * 1000 * 1000, 1800 * 80_000);
}

#[test]
fn the_psram_s_clock_is_the_500_mhz_memory_pll_halved() {
    assert_eq!(
        crate::sequence::CONTROLLER_CLOCK,
        oer_chips_esp32s31_ip_memspi2_block::ClockDivider::Divided { n: 1, h: 0 }
    );
    assert_eq!(
        crate::sequence::PORT_CLOCK,
        oer_chips_esp32s31_ip_memspi3_block::ClockDivider::Divided { n: 1, h: 0 }
    );
}

/// A block's words as its writes at `region` left them, from zero, after
/// each write.
fn replay(log: &Log, region: oer_tools_test_journal::Region, words: usize) -> Vec<Vec<u32>> {
    let mut memory = std::vec![0; words];
    let mut states = Vec::new();
    for access in log.accesses() {
        if access.region != region || access.direction != Direction::Write {
            continue;
        }
        memory[usize::try_from(access.offset.get() / 4).unwrap()] = access.value;
        states.push(memory.clone());
    }
    states
}

#[test]
fn the_controller_s_two_resets_are_asserted_together_then_released_together() {
    let (log, memories) = journal(REGISTERS, Completion::AfterBusyReads(0));
    let run = run(&log, &memories, profile(16 * MIB), (false, false));
    assert!(run.answered.is_ok());
    let mut resets: Vec<(Reset, Reset)> = Vec::new();
    for mut words in replay(
        &log,
        regions::hp_sys_clkrst::REGION,
        oer_chips_esp32s31_pac::instances::hp_sys_clkrst::SIZE / 4,
    ) {
        let ctrl = HpSysClkrstBootClock::host(&mut words)
            .unwrap()
            .read_psram_ctrl0();
        let pair = (ctrl.reg_psram_axi_rst_en(), ctrl.reg_psram_apb_rst_en());
        if resets.last() != Some(&pair) {
            resets.push(pair);
        }
    }
    assert_eq!(
        resets.last_chunk::<2>(),
        Some(&[
            (Reset::Asserted, Reset::Asserted),
            (Reset::Released, Reset::Released)
        ])
    );
}

#[test]
fn only_the_memory_pll_s_active_state_power_changes() {
    let (log, memories) = journal(REGISTERS, Completion::AfterBusyReads(0));
    let run = run(&log, &memories, profile(16 * MIB), (false, false));
    assert!(run.answered.is_ok());
    let words = oer_chips_esp32s31_pac::instances::pmu::SIZE / 4;
    let mut expected = std::vec![0; words];
    PmuActiveCkPower::host(&mut expected)
        .unwrap()
        .modify_hp_active_hp_ck_power(|w| {
            w.set_hp_active_xpd_mpll().set_hp_active_xpd_mpll_i2c();
        });
    let active = offset!(oer_chips_esp32s31_pac::pmu::hp_active_hp_ck_power::OFFSET);
    let index = usize::try_from(active.get() / 4).unwrap();
    let last = replay(&log, regions::pmu::REGION, words)
        .last()
        .map(|memory| memory[index]);
    assert_eq!(last, Some(expected[index]));
}

#[test]
fn a_transaction_s_wait_covers_the_longest_transaction_at_the_port_s_clock() {
    let longest = oer_portable_command_port::OctalDdr.longest_cycles();
    let bound = crate::TRANSACTION_WAIT.bound().as_micros();
    let cycles = bound * u64::from(crate::PSRAM_CLOCK.get()) / 1_000_000;
    assert!(
        cycles >= u64::from(longest),
        "{cycles} cycles cover {longest}"
    );
    assert!(
        (bound - 1) * u64::from(crate::PSRAM_CLOCK.get()) / 1_000_000 < u64::from(longest),
        "rounded up to the next whole microsecond, no further"
    );
    assert_eq!(crate::TRANSACTION_WAIT.name(), "psram-transaction");
}

/// The command word read busy, idle, idle with another command's bit,
/// idle, running, then idle: in turn the port busy, a start not taken, a start,
/// a transaction still running and its end.
struct EveryStepRefusedOnce {
    reads: core::cell::Cell<usize>,
}

impl Answers for EveryStepRefusedOnce {
    fn written(&self, _: &Write) {}

    fn answer(&self, read: &Read) -> u32 {
        if read.offset != offset!(oer_chips_esp32s31_pac::spi1_mem_s::cmd::OFFSET) {
            return read.written();
        }
        let reads = self.reads.get();
        self.reads.set(reads + 1);
        const USR: u32 = 1 << 18;
        // Bit 17 is another command's, which a start waits out.
        [USR, 0, 1 << 17, 0, USR].get(reads).copied().unwrap_or(0)
    }
}

#[test]
fn a_transaction_s_polls_ask_each_refused_step_again_and_set_it_up_once() {
    let mut log = JournalLog::new(EveryStepRefusedOnce {
        reads: core::cell::Cell::new(0),
    });
    let memory = log.block(regions::memspi3::REGION, 0);
    let mut port = PsramCommandPort::new(Memspi3Psram::new(Block::hooked(&log, memory).unwrap()));
    let counter = VirtualCounter::new(0, 0);
    let clock = Ticking(&counter);
    let deadline = BootDeadline::start(
        &clock,
        BootBudget::below(Duration::from_millis(100), Duration::from_secs(1)).unwrap(),
    );
    let mut port = crate::sequence::Port {
        port: &mut port,
        deadline: &deadline,
    };
    let pair = oer_devices_ap_octal_psram_device::write_pair(
        &mut port,
        mr2::ADDRESS,
        [1, 2],
        WAITS.transaction,
    );
    assert_eq!(pair, Ok(()));
    assert_eq!(log.answers().reads.get(), 6, "each step asked again once");
    let user2_writes = log
        .accesses()
        .iter()
        .filter(|access| {
            access.direction == Direction::Write
                && access.offset == offset!(oer_chips_esp32s31_pac::spi1_mem_s::user2::OFFSET)
        })
        .count();
    assert_eq!(user2_writes, 1, "the transaction is set up once");
}

/// The command word read busy three times before the port is idle, idle
/// at the start, then busy three times before the end.
struct BusyBeforeAndAfter {
    reads: core::cell::Cell<usize>,
}

impl Answers for BusyBeforeAndAfter {
    fn written(&self, _: &Write) {}

    fn answer(&self, read: &Read) -> u32 {
        if read.offset != offset!(oer_chips_esp32s31_pac::spi1_mem_s::cmd::OFFSET) {
            return read.written();
        }
        let reads = self.reads.get();
        self.reads.set(reads + 1);
        const USR: u32 = 1 << 18;
        [USR, USR, USR, 0, 0, USR, USR, USR]
            .get(reads)
            .copied()
            .unwrap_or(0)
    }
}

#[test]
fn the_idle_and_the_end_are_each_polled_from_their_own_start() {
    // Four attempts fit the bound on a clock that ticks once a read: the
    // idle's four and the end's four would not fit one wait.
    let wait = wait("psram-transaction", Duration::from_micros(4));
    let mut log = JournalLog::new(BusyBeforeAndAfter {
        reads: core::cell::Cell::new(0),
    });
    let memory = log.block(regions::memspi3::REGION, 0);
    let mut port = PsramCommandPort::new(Memspi3Psram::new(Block::hooked(&log, memory).unwrap()));
    let counter = VirtualCounter::new(0, 0);
    let clock = Ticking(&counter);
    let deadline = BootDeadline::start(
        &clock,
        BootBudget::below(Duration::from_millis(100), Duration::from_secs(1)).unwrap(),
    );
    let mut port = crate::sequence::Port {
        port: &mut port,
        deadline: &deadline,
    };
    let pair = oer_devices_ap_octal_psram_device::write_pair(&mut port, mr2::ADDRESS, [1, 2], wait);
    assert_eq!(pair, Ok(()));
    assert_eq!(log.answers().reads.get(), 9);
}
