use core::cell::RefCell;
use std::{rc::Rc, vec, vec::Vec};

use oer_portable_clock::Clock;
use oer_portable_time::{Duration, Instant};
use oer_portable_time_virtual::VirtualClock;

use super::Ticking;
use crate::{
    Access, BootFailure, Busy, PsramFailure, WaitFailure,
    analog::{AnalogBus, FieldBus},
    cache::{CacheGeometry, CacheSyncRegisters, LineRange, SyncCommand},
    clock::ActivePllPower,
    mmu::{MappedRange, MmuEntry, MmuRegisters, MmuTarget, MmuWindow},
    psram::{
        MappedPsram, MemoryClockRegisters, OctalPsramProfile, PsramCommand, PsramCommandRegisters,
        PsramControllerRegisters, PsramError, PsramOwners, PsramWaits, bring_up, density_bytes,
    },
    wait::{BootBudget, BootDeadline, BootWait, BoundedWait},
};

const MIB: u32 = 1024 * 1024;

const WINDOW: MmuWindow = MmuWindow {
    virtual_base: 0x5000_0000,
    page_bytes: 0x1_0000,
    first_entry: 0,
    entries: 1024,
    physical_pages: 1024,
};

const CACHE: CacheGeometry<()> = CacheGeometry {
    line_bytes: 64,
    data: (),
    writeback_passes: 2,
    instruction: Some(()),
};

const WAITS: PsramWaits = PsramWaits {
    supply_settle: const {
        match BootWait::new("psram-supply", Duration::from_micros(1000)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    memory_pll_analog: const {
        match BootWait::new("psram-mpll-analog", Duration::from_micros(1000)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    command: const {
        match BootWait::new("psram-command", Duration::from_micros(50)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    cache_sync: const {
        match BootWait::new("cache-sync", Duration::from_micros(50)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
};

const PROFILE: OctalPsramProfile<u8> = OctalPsramProfile {
    supply: 7,
    divider: 2,
    read_latency: 6,
    write_latency: 3,
    size: 16 * MIB,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Op {
    ControllerClock,
    AssertReset,
    ReleaseReset,
    SelectPll,
    LimitCurrent(bool),
    SupplyLevel(u8),
    Detector,
    PowerSupply { at: Instant },
    BusOn,
    AnalogField(u8),
    BusOff,
    References { at: Instant },
    PowerPll,
    KeepCpuPll,
    KeepMemoryPll,
    FunctionClock,
    Divider(u8),
    Dll,
    Pads,
    ChipSelect,
    OctalMode,
    Configure(PsramCommand),
    Output(u32),
    SelectPsram,
    Start,
    CacheAccess,
    MmuWrite(u16, MmuEntry),
    SyncRange(u32, u32),
    SyncStart(SyncCommand),
}

/// The PSRAM, its controllers and their owners as one model; the mode
/// registers are bytes the commands read and write.
struct Model {
    clock: Rc<VirtualClock>,
    log: Vec<Op>,
    registers: [u8; 16],
    takes: Option<Duration>,
    running_until: Option<Instant>,
    configured: Option<PsramCommand>,
    output: u32,
    input: u32,
    entries: Vec<Option<MmuEntry>>,
    sync_until: Option<Instant>,
    sync_stuck: bool,
    discard_mapping: bool,
    analog_stuck: bool,
}

type Shared = Rc<RefCell<Model>>;

fn model(clock: &Rc<VirtualClock>, density: u8) -> Shared {
    let mut registers = [0xa5_u8; 16];
    registers[2] = 0b1100_0000 | density;
    Rc::new(RefCell::new(Model {
        clock: Rc::clone(clock),
        log: Vec::new(),
        registers,
        takes: Some(Duration::from_micros(2)),
        running_until: None,
        configured: None,
        output: 0,
        input: 0,
        entries: vec![None; 1024],
        sync_until: None,
        sync_stuck: false,
        discard_mapping: false,
        analog_stuck: false,
    }))
}

struct Owner(Shared);

impl Owner {
    fn record(&self, op: Op) {
        self.0.borrow_mut().log.push(op);
    }
    fn now(&self) -> Instant {
        self.0.borrow().clock.now()
    }
}

/// The memory PLL's analog value the model's owner writes.
const MEMORY_PLL_ANALOG: u8 = 3;

/// The analog bus, off; switched on, it logs both ends.
struct Device(Shared);

impl AnalogBus for Device {
    type Value = u8;
    type Fault = WaitFailure;
    type On<'a> = Bus;
    fn on(&mut self) -> Bus {
        self.0.borrow_mut().log.push(Op::BusOn);
        Bus(Rc::clone(&self.0))
    }
}

/// The analog bus, on: a field written once its one poll sees the model's
/// bus end.
struct Bus(Shared);

impl Drop for Bus {
    fn drop(&mut self) {
        self.0.borrow_mut().log.push(Op::BusOff);
    }
}

impl FieldBus for Bus {
    type Value = u8;
    type Fault = WaitFailure;
    fn write_field<C: Clock + ?Sized>(
        &mut self,
        value: u8,
        wait: BoundedWait<'_, '_, C>,
    ) -> Result<(), WaitFailure> {
        let model = &self.0;
        wait.poll(|| {
            let mut model = model.borrow_mut();
            (!model.analog_stuck).then(|| model.log.push(Op::AnalogField(value)))
        })
    }
}

impl MemoryClockRegisters for Owner {
    type SupplyLevel = u8;
    type AnalogValue = u8;
    fn open_controller_clock(&mut self, _: Access<'_>) {
        self.record(Op::ControllerClock);
    }
    fn assert_controller_reset(&mut self, _: Access<'_>) {
        self.record(Op::AssertReset);
    }
    fn release_controller_reset(&mut self, _: Access<'_>) {
        self.record(Op::ReleaseReset);
    }
    fn select_memory_pll(&mut self, _: Access<'_>) {
        self.record(Op::SelectPll);
    }
    fn limit_supply_current(&mut self, _: Access<'_>, limited: bool) {
        self.record(Op::LimitCurrent(limited));
    }
    fn set_supply_level(&mut self, _: Access<'_>, level: u8) {
        self.record(Op::SupplyLevel(level));
    }
    fn enable_supply_detector(&mut self, _: Access<'_>) {
        self.record(Op::Detector);
    }
    fn power_supply(&mut self, _: Access<'_>) {
        let at = self.now();
        self.record(Op::PowerSupply { at });
    }
    fn set_memory_pll_analog<N, C>(
        &mut self,
        _: Access<'_>,
        bus: &mut N,
        wait: BoundedWait<'_, '_, C>,
    ) -> Result<(), N::Fault>
    where
        N: FieldBus<Value = u8>,
        C: Clock + ?Sized,
    {
        bus.write_field(MEMORY_PLL_ANALOG, wait)
    }
    fn set_memory_pll_references(&mut self, _: Access<'_>) {
        let at = self.now();
        self.record(Op::References { at });
    }
    fn power_memory_pll(&mut self, _: Access<'_>) {
        self.record(Op::PowerPll);
    }
    fn open_function_clock(&mut self, _: Access<'_>) {
        self.record(Op::FunctionClock);
    }
}

impl ActivePllPower for Owner {
    fn keep_cpu_pll(&mut self, _: Access<'_>) {
        self.record(Op::KeepCpuPll);
    }
    fn keep_memory_pll(&mut self, _: Access<'_>) {
        self.record(Op::KeepMemoryPll);
    }
}

impl PsramControllerRegisters for Owner {
    fn set_bus_divider(&mut self, _: Access<'_>, divider: u8) {
        self.record(Op::Divider(divider));
    }
    fn enable_dll(&mut self, _: Access<'_>) {
        self.record(Op::Dll);
    }
    fn configure_pads(&mut self, _: Access<'_>) {
        self.record(Op::Pads);
    }
    fn set_chip_select_timing(&mut self, _: Access<'_>) {
        self.record(Op::ChipSelect);
    }
    fn configure_cache_access(&mut self, _: Access<'_>) {
        self.record(Op::CacheAccess);
    }
}

impl PsramCommandRegisters for Owner {
    fn set_octal_ddr_mode(&mut self, _: Access<'_>) {
        self.record(Op::OctalMode);
    }
    fn configure(&mut self, _: Access<'_>, command: PsramCommand) {
        assert!(!self.busy(Access::new()), "phases change only while idle");
        self.record(Op::Configure(command));
        self.0.borrow_mut().configured = Some(command);
    }
    fn set_output(&mut self, _: Access<'_>, word: u32) {
        self.record(Op::Output(word));
        self.0.borrow_mut().output = word;
    }
    fn select_psram(&mut self, _: Access<'_>) {
        self.record(Op::SelectPsram);
    }
    fn start(&mut self, _: Access<'_>) -> Result<(), Busy> {
        if self.busy(Access::new()) {
            return Err(Busy);
        }
        self.record(Op::Start);
        let now = self.now();
        let mut model = self.0.borrow_mut();
        model.running_until = Some(model.takes.map_or(Instant::from_micros(u64::MAX), |takes| {
            now.saturating_add(takes)
        }));
        let command = model.configured.expect("configured before it starts");
        match command {
            PsramCommand::RegisterRead { address } => {
                let at = address as usize;
                model.input = u32::from(u16::from_le_bytes([
                    model.registers[at],
                    model.registers[at + 1],
                ]));
            }
            PsramCommand::RegisterWrite { address } => {
                let at = address as usize;
                let [low, high, ..] = model.output.to_le_bytes();
                model.registers[at] = low;
                model.registers[at + 1] = high;
            }
        }
        Ok(())
    }
    fn busy(&self, _: Access<'_>) -> bool {
        let model = self.0.borrow();
        let now = model.clock.now();
        model.running_until.is_some_and(|until| now < until)
    }
    fn input(&self, _: Access<'_>) -> u32 {
        self.0.borrow().input
    }
}

impl MmuRegisters for Owner {
    fn read_entry(&mut self, _: Access<'_>, index: u16) -> Option<MmuEntry> {
        self.0.borrow().entries[usize::from(index)]
    }
    fn write_entry(&mut self, _: Access<'_>, index: u16, entry: MmuEntry) {
        self.record(Op::MmuWrite(index, entry));
        let mut model = self.0.borrow_mut();
        if !model.discard_mapping {
            model.entries[usize::from(index)] = Some(entry);
        }
    }
}

impl CacheSyncRegisters for Owner {
    type Map = ();
    fn set_range(
        &mut self,
        _: Access<'_>,
        (): (),
        range: LineRange,
    ) -> Result<(), crate::cache::CacheFailure> {
        self.record(Op::SyncRange(range.start(), range.size()));
        Ok(())
    }
    fn start(&mut self, _: Access<'_>, command: SyncCommand) -> Result<(), Busy> {
        self.record(Op::SyncStart(command));
        let at = self.now().saturating_add(Duration::from_micros(3));
        self.0.borrow_mut().sync_until = Some(at);
        Ok(())
    }
    fn done(&self, _: Access<'_>) -> bool {
        let model = self.0.borrow();
        !model.sync_stuck
            && model
                .sync_until
                .is_some_and(|until| model.clock.now() >= until)
    }
}

impl crate::psram::PsramMemory for Owner {
    const WINDOW: MmuWindow = WINDOW;
}

fn mapped_on(model: &Shared) -> Result<MappedPsram<Owner>, PsramError<Owner>> {
    let clock = Rc::clone(&model.borrow().clock);
    let ticking = Ticking::new(&clock);
    let budget =
        BootBudget::below(Duration::from_millis(100), Duration::from_secs(9)).expect("below");
    let deadline = BootDeadline::start(&ticking, budget);
    let mut clock_owner = Owner(Rc::clone(model));
    let mut active = Owner(Rc::clone(model));
    let psram = Owner(Rc::clone(model));
    let mut cache = Owner(Rc::clone(model));
    let mut analog = Device(Rc::clone(model));
    bring_up(
        PsramOwners {
            clock: &mut clock_owner,
            analog: &mut analog,
            active: &mut active,
            psram,
            cache: &mut cache,
        },
        PROFILE,
        CACHE,
        WAITS,
        &deadline,
    )
}

#[test]
fn late_mapping_and_cache_failures_retain_the_controller_without_a_witness() {
    for cache_timeout in [false, true] {
        let clock = Rc::new(VirtualClock::new());
        let model = model(&clock, 0x5);
        model.borrow_mut().sync_stuck = cache_timeout;
        model.borrow_mut().discard_mapping = !cache_timeout;
        let error = mapped_on(&model)
            .err()
            .expect("late failure grants no mapping");
        assert_eq!(
            error.failure(),
            if cache_timeout {
                BootFailure::Wait(WaitFailure::TimedOut("cache-sync"))
            } else {
                BootFailure::Mmu(crate::MmuFailure::Readback)
            }
        );
        let (owner, _) = error.into_parts();
        assert!(Rc::ptr_eq(&owner.0, &model));
        assert!(ops(&model).iter().any(|op| matches!(op, Op::MmuWrite(..))));
    }
}

fn bring_up_on(model: &Shared) -> Result<MappedRange, BootFailure> {
    mapped_on(model)
        .map(|mapped| mapped.mapped())
        .map_err(|error| error.failure())
}

#[test]
fn success_and_every_failure_retain_the_exact_controller_owner() {
    let clock = Rc::new(VirtualClock::new());
    let model = model(&clock, 0x5);
    let mapped = mapped_on(&model).unwrap_or_else(|_| panic!("valid mapping"));
    let observed = mapped.mapped();
    let (owner, range) = mapped.into_parts();
    assert!(Rc::ptr_eq(&owner.0, &model));
    assert_eq!(range, observed);
    for (density, completes) in [(0, true), (3, true), (5, false)] {
        let clock = Rc::new(VirtualClock::new());
        let failed = self::model(&clock, density);
        if !completes {
            failed.borrow_mut().takes = None;
        }
        let error = mapped_on(&failed).err().expect("bring-up fails");
        let failure = error.failure();
        let (owner, retained) = error.into_parts();
        assert!(Rc::ptr_eq(&owner.0, &failed));
        assert_eq!(failure, retained);
        assert!(!ops(&failed).iter().any(|op| matches!(op, Op::MmuWrite(..))));
    }
}

#[test]
fn an_analog_write_that_does_not_end_fails_before_the_memory_pll_is_set_or_powered() {
    let clock = Rc::new(VirtualClock::new());
    let model = model(&clock, 0x5);
    model.borrow_mut().analog_stuck = true;
    let error = mapped_on(&model).err().expect("the bring-up fails");
    assert_eq!(
        error.failure(),
        BootFailure::Wait(WaitFailure::TimedOut("psram-mpll-analog"))
    );
    let (owner, _) = error.into_parts();
    assert!(Rc::ptr_eq(&owner.0, &model));
    let ops = ops(&model);
    assert_eq!(
        ops[ops.len() - 3..],
        [Op::LimitCurrent(false), Op::BusOn, Op::BusOff],
        "the bus switches off after the failed write"
    );
    assert!(!ops.iter().any(|op| matches!(
        op,
        Op::AnalogField(_) | Op::References { .. } | Op::PowerPll | Op::KeepMemoryPll
    )));
}

fn ops(model: &Shared) -> Vec<Op> {
    model.borrow().log.clone()
}

fn read_command(address: u32) -> PsramCommand {
    PsramCommand::RegisterRead { address }
}

fn write_command(address: u32) -> PsramCommand {
    PsramCommand::RegisterWrite { address }
}

#[test]
fn a_cold_psram_is_powered_clocked_configured_and_mapped_in_order() {
    let clock = Rc::new(VirtualClock::new());
    let model = model(&clock, 0x5);
    let ready = bring_up_on(&model).expect("comes up");
    assert_eq!(
        ready,
        MappedRange {
            virtual_start: 0x5000_0000,
            len: 16 * MIB,
        }
    );
    let ops = ops(&model);
    let Some(Op::PowerSupply { at: powered }) = ops.get(7).copied() else {
        panic!("the supply is powered eighth: {ops:?}");
    };
    assert_eq!(
        ops[9..12],
        [Op::BusOn, Op::AnalogField(MEMORY_PLL_ANALOG), Op::BusOff],
        "the bus is on for the memory PLL's analog write alone"
    );
    let Some(Op::References { at: references }) = ops.get(12).copied() else {
        panic!("the references follow the settle: {ops:?}");
    };
    assert!(references.saturating_duration_since(powered) >= WAITS.supply_settle.bound());
    assert_eq!(
        ops[..7],
        [
            Op::ControllerClock,
            Op::AssertReset,
            Op::ReleaseReset,
            Op::SelectPll,
            Op::LimitCurrent(true),
            Op::SupplyLevel(7),
            Op::Detector,
        ]
    );
    assert_eq!(ops[8], Op::LimitCurrent(false));
    assert_eq!(
        ops[13..20],
        [
            Op::PowerPll,
            Op::KeepMemoryPll,
            Op::FunctionClock,
            Op::Divider(2),
            Op::Dll,
            Op::Pads,
            Op::ChipSelect,
        ]
    );
    // Each command: octal mode, phases, (output), chip select, start.
    let commands: Vec<Op> = ops[20..]
        .iter()
        .copied()
        .filter(|op| matches!(op, Op::Configure(_) | Op::Output(_)))
        .collect();
    let registers = model.borrow().registers;
    assert_eq!(
        commands,
        [
            Op::Configure(read_command(0)),
            Op::Configure(write_command(0)),
            Op::Output(u32::from(u16::from_le_bytes([registers[0], 0xa5]))),
            Op::Configure(read_command(4)),
            Op::Configure(write_command(4)),
            Op::Output(u32::from(u16::from_le_bytes([registers[4], 0xa5]))),
            Op::Configure(read_command(8)),
            Op::Configure(write_command(8)),
            Op::Output(u32::from(u16::from_le_bytes([registers[8], 0xa5]))),
            Op::Configure(read_command(2)),
        ]
    );
    // MR0: read latency 6, fixed latency, drive strength 0; MR4: write
    // latency 3; MR8: burst length 3, row-boundary crossing, X16 and burst
    // type clear; every other bit and every neighbour as read.
    assert_eq!(registers[0], (0xa5 & 0b1100_0000) | (6 << 2) | (1 << 5));
    assert_eq!(registers[4], (0xa5 & 0b0001_1111) | (3 << 5));
    assert_eq!(registers[8], (0xa5 & 0b1011_0000) | 0b11 | (1 << 3));
    for neighbour in [1, 5, 9] {
        assert_eq!(registers[neighbour], 0xa5);
    }
    let tail: Vec<Op> = ops
        .iter()
        .copied()
        .skip_while(|op| !matches!(op, Op::CacheAccess))
        .collect();
    assert_eq!(tail[0], Op::CacheAccess);
    assert_eq!(tail.len(), 1 + 256 + 2);
    assert_eq!(
        tail[1],
        Op::MmuWrite(
            0,
            MmuEntry {
                target: MmuTarget::Psram,
                page: 0,
            }
        )
    );
    assert_eq!(
        tail[257..],
        [
            Op::SyncRange(0x5000_0000, 16 * MIB),
            Op::SyncStart(SyncCommand::Invalidate),
        ]
    );
}

#[test]
fn a_density_the_boot_does_not_know_maps_nothing() {
    let clock = Rc::new(VirtualClock::new());
    for code in [0, 2, 4] {
        let model = model(&clock, code);
        assert_eq!(
            bring_up_on(&model),
            Err(BootFailure::Psram(PsramFailure::UnsupportedDensity(code)))
        );
        assert!(
            !ops(&model)
                .iter()
                .any(|op| matches!(op, Op::CacheAccess | Op::MmuWrite(..))),
        );
    }
}

#[test]
fn a_density_other_than_the_boards_maps_nothing() {
    let clock = Rc::new(VirtualClock::new());
    let model = model(&clock, 0x3);
    assert_eq!(
        bring_up_on(&model),
        Err(BootFailure::Psram(PsramFailure::DensityMismatch {
            found: 8 * MIB
        }))
    );
    assert!(!ops(&model).iter().any(|op| matches!(op, Op::MmuWrite(..))));
}

#[test]
fn a_mode_register_command_that_never_completes_stops_the_boot_unmapped() {
    let clock = Rc::new(VirtualClock::new());
    let model = model(&clock, 0x5);
    model.borrow_mut().takes = None;
    assert_eq!(
        bring_up_on(&model),
        Err(BootFailure::Wait(WaitFailure::TimedOut("psram-command")))
    );
    let ops = ops(&model);
    assert_eq!(
        ops.iter().filter(|op| matches!(op, Op::Start)).count(),
        1,
        "the first read's timeout ends the boot: {ops:?}"
    );
    assert!(!ops.iter().any(|op| matches!(op, Op::MmuWrite(..))));
}

#[test]
fn the_density_codes_name_the_ap_octal_sizes() {
    assert_eq!(density_bytes(0x1), Some(4 * MIB));
    assert_eq!(density_bytes(0x3), Some(8 * MIB));
    assert_eq!(density_bytes(0x5), Some(16 * MIB));
    assert_eq!(density_bytes(0x7), Some(32 * MIB));
    assert_eq!(density_bytes(0x6), Some(64 * MIB));
    for code in [0x0, 0x2, 0x4] {
        assert_eq!(density_bytes(code), None);
    }
}
