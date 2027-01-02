//! The bring-up over a journal of register accesses, the PSRAM answered by
//! the command port's model, the analog bus by its master's and the cache's
//! sync engine by the caches', every other word as written. What the
//! hardware saw, what the PSRAM's mode registers hold after it, and who
//! holds the MMU's owner at each end.

use core::cell::RefCell;
use oer_ip_espressif_cache_block::registers::{
    Control,
    dictionaries::{L1Cache as Cache, L1CacheMap},
    sync_ctrl,
};
use oer_ip_espressif_i2c_ana_mst_block::{
    Master,
    registers::{Transport, dictionaries::ReadWrite},
};
use oer_portable_values_address_space::{Address as At, Offset};
use oer_soc_espressif_esp32s31_pac::instances;
use std::vec::Vec;

use oer_ip_ap_memory_octal_psram_block::{density_bytes, registers::mr2};
use oer_ip_ap_memory_octal_psram_model::Command;
use oer_ip_espressif_cache_block::{L1Cache, Line, SyncEngine};
use oer_ip_espressif_cache_model::{self as cache, Caches};
use oer_ip_espressif_i2c_ana_mst_block::{Fault, FieldValue, space::Request};
use oer_ip_espressif_i2c_ana_mst_model::{
    AnalogAsWritten, Command as AnalogCommand, HostScript, OnTheBus,
};
use oer_ip_espressif_spi_mem_s_block::registers::{
    Controller, Mmu as Entries, dictionaries::MspiClockDivision,
};
use oer_ip_espressif_spi_mem_s_block::{
    ENTRIES, Entry as MmuEntry, EntryIndex, PAGE_BITS, PsramController, PsramMmu,
};
use oer_ip_espressif_spi1_mem_c_model::{Begins, Foreign};
use oer_ip_espressif_spi1_mem_s_block::{PsramCommandPort, registers::CommandPort};
use oer_portable_bus_contracts_command_port::Dummy;
use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::{
    Access, Answers, BlockWords, Direction, Entry, JournalLog, Place, Probe, Read, Region,
    RunDuration, Write, offset,
};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_ip_hp_alive_sys_block::PllGates;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{BootClocks, PsramControllerClock};
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_mem_block::routed_field;
use oer_soc_espressif_esp32s31_ip_iomux_mspi_pin_block::PsramPads;
use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::MemoryPllDivider;
use oer_soc_espressif_esp32s31_ip_pmu_block::{ActivePower, BootPower, Plls, PsramSupplyLevel};
use oer_soc_espressif_esp32s31_pac::{
    analog_i2c::Address,
    dictionaries::{ClockGate, Reset},
    hp_alive_sys::HpAliveSysPllClock,
    hp_sys_clkrst::{HpSysClkrstBootClock, HpSysClkrstPsramClock, ana_pll_ctrl0},
    iomux_mspi_pin::{IomuxMspiPsramPins, psram_dqs_0_pin0::RegPsramDqs0Phase},
    lp_aonclkrst::{LpAonClkrstMemoryPll, mspi_div},
    pmu::{PmuActiveCkPower, PmuBootClock},
};
use oer_soc_espressif_esp32s31_testing_models::analog::{AnalogMaster, bus_view};
use oer_soc_espressif_esp32s31_testing_models::pll::{MEMORY_PLL_CALIBRATED, Pll, PllCalibration};
use oer_soc_espressif_esp32s31_testing_models::{
    psram::Psram as Model, psram::Transaction, regions,
};
use oer_soc_espressif_family_boot::{
    BootFailure, MmuFailure,
    mmu::{MappedRange, map},
    wait::{BootBudget, BootDeadline, BootWait, TICK, WaitFailure},
};

use crate::read_point::{ReadPointTaken, ReadSearch};
use crate::sequence::{Mmu, WINDOW, start, whole_lines};
use crate::{MemoryPllAnalog, PsramDevices, PsramProfile, PsramStartFailure, PsramWaits, Size};

/// `body` under a boot's deadline over `log`'s time.
macro_rules! within {
    ($log:expr, $deadline:ident, $body:expr) => {{
        let ticking = $log.read_time();
        let budget = BootBudget::below(Duration::from_millis(100), Duration::from_secs(9)).unwrap();
        let $deadline =
            BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&ticking, budget);
        $body
    }};
}

mod rest;
mod unclocked;

const MIB: u32 = 1024 * 1024;

const fn wait(name: &'static str, bound: Duration) -> BootWait {
    match BootWait::new(name, bound) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
}

const WAITS: PsramWaits = PsramWaits {
    supply_settle: wait("psram-supply", Duration::from_micros(1000)),
    memory_pll_calibration: wait("psram-mpll-calibration", Duration::from_micros(100)),
    memory_pll_rate: wait("psram-mpll-rate", Duration::from_micros(20)),
    memory_pll_transaction: wait("psram-mpll-analog", Duration::from_micros(1000)),
    transaction: wait("psram-transaction", Duration::from_micros(50)),
    cache_sync: wait("cache-sync", Duration::from_micros(50)),
    half_sleep_pulse: wait("psram-wake", Duration::from_micros(3)),
    half_sleep_exit: wait("psram-awake", Duration::from_micros(150)),
};

/// A field of the memory PLL's analog block, placed: what the profile
/// carries to the bus.
macro_rules! analog {
    ($register:ident :: $field:ident = $value:literal) => {
        const {
            match routed_field(oer_soc_espressif_esp32s31_pac::analog_i2c::mpll::$register::$field)
            {
                Some(field) => match field.place($value) {
                    Some(value) => value,
                    None => panic!("the value fits the field"),
                },
                None => panic!("a host serves the memory PLL's block"),
            }
        }
    };
}

const ANALOG: MemoryPllAnalog = MemoryPllAnalog {
    capacitor: analog!(ir_cal_ext_cap::IR_CAL_EXT_CAP = 3),
    enable: analog!(ir_cal_ext_cap::IR_CAL_ENX_CAP = 1),
    reference: analog!(dhref::DHREF = 3),
    disable: analog!(ir_cal_ext_cap::IR_CAL_ENX_CAP = 0),
};

/// The values in the order they go over the bus, each with its byte.
const IN_ORDER: [(Address, FieldValue<Request>); 4] = [
    (Address::new(0x0b, 1), ANALOG.capacitor),
    (Address::new(0x0b, 1), ANALOG.enable),
    (Address::new(0x0b, 3), ANALOG.reference),
    (Address::new(0x0b, 1), ANALOG.disable),
];

fn profile(bytes: u32) -> PsramProfile {
    profile_with(bytes, ReadSearch::new(9, 2).unwrap())
}

fn profile_with(bytes: u32, search: ReadSearch) -> PsramProfile {
    PsramProfile::octal(
        Size::new(usize::try_from(bytes).unwrap()).unwrap(),
        ANALOG,
        search,
    )
    .unwrap()
}

/// What every word of the pads holds before the start.
const PADS_BEFORE: u32 = 0x0000_00f6;

/// The points that read right on a board (HW_S31_PSRAM_READ_WINDOW_20261225).
const SEEN: core::ops::RangeInclusive<u32> = 7..=22;

/// The byte an analog read is answered with before any write.
const ANSWERED: u8 = 0b1010_0101;

/// The mode registers a die leaves after its reset, MR2 naming 16 MiB.
const REGISTERS: [u8; 10] = [0xa5, 0x0d, 0xc5, 0xa5, 0xa5, 0xa5, 0xa5, 0xa5, 0xa5, 0xa5];

/// What of the stand never ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stuck {
    /// Nothing.
    Nothing,
    /// The memory PLL's calibration.
    Calibration,
    /// The memory PLL's calibration until it has the vendor's values.
    FirstCalibration,
    /// The analog bus's hosts.
    AnalogHosts,
    /// The cache's sync command.
    CacheSync,
    /// The PSRAM controller's transfers.
    Transfers,
}

/// The word of the PLLs' calibrations.
const CALIBRATIONS: Offset = offset!(ana_pll_ctrl0::OFFSET);

/// The PSRAM MMU's content word.
const CONTENT: Offset =
    offset!(oer_ip_espressif_spi_mem_s_block::registers::mmu_item_content::OFFSET);

/// The models, and the journal time of every write.
struct Timed {
    /// The command port and the PSRAM behind it.
    model: Model,
    /// What of the stand never ends, or not at first.
    stuck: Stuck,
    /// The memory PLL's calibration.
    pll: PllCalibration,
    analog: AnalogMaster<AnalogAsWritten>,
    caches: Caches,
    /// The sync engine's commands.
    synced: RefCell<Vec<cache::Started>>,
    /// How the pads stand, and the points at which the port hears the die.
    pads: core::cell::Cell<Pads>,
    heard: Vec<u32>,
    /// The strobe's delay was changed since the port's last transaction: its next reads wrong
    /// (HW_S31_PSRAM_READ_BEHIND_A_CHANGE_20261227).
    changed: core::cell::Cell<bool>,
    /// The PSRAM MMU's content reads as an entry never written.
    forgets_pages: core::cell::Cell<bool>,
    /// The memory PLL tells no calibration before this time, in microseconds.
    pll_from: core::cell::Cell<u64>,
    /// The command port says that a transaction runs, whatever ran.
    port_runs: core::cell::Cell<bool>,
    writes: RefCell<Vec<(Region, Offset, u64)>>,
    /// What the writes changed of how the PSRAM stands.
    moved: RefCell<Vec<(rest::Moved, u64)>>,
}

/// What the pads' words say of the port's timing.
#[derive(Clone, Copy)]
struct Pads {
    /// The strobe's delay, in steps.
    strobe: u32,
    /// The point of the walk that the pads stand at; none where the delays name none.
    point: Option<u32>,
}

impl Pads {
    /// As the block's `words` say.
    fn of(mut words: Vec<u32>) -> Self {
        let pads = IomuxMspiPsramPins::host(&mut words).unwrap();
        let strobe = pads.read_psram_dqs_0_pin0();
        let data = [
            pads.read_psram_d_pin0().reg_psram_d_dlc(),
            pads.read_psram_q_pin0().reg_psram_q_dlc(),
            pads.read_psram_wp_pin0().reg_psram_wp_dlc(),
            pads.read_psram_hold_pin0().reg_psram_hold_dlc(),
            pads.read_psram_dq4_pin0().reg_psram_dq4_dlc(),
            pads.read_psram_dq5_pin0().reg_psram_dq5_dlc(),
            pads.read_psram_dq6_pin0().reg_psram_dq6_dlc(),
            pads.read_psram_dq7_pin0().reg_psram_dq7_dlc(),
            pads.read_psram_ck_pin0().reg_psram_ck_dlc(),
            pads.read_psram_cs_pin0().reg_psram_cs_dlc(),
        ]
        .map(U32::get);
        let delay = strobe.reg_psram_dqs_0_delay_90().get();
        let alike = strobe.reg_psram_dqs_0_phase() == RegPsramDqs0Phase::Deg67
            && strobe.reg_psram_dqs_0_delay_270().get() == delay
            && data.iter().all(|one| *one == data[0]);
        Self {
            strobe: delay,
            point: (alike && (delay == 0 || data[0] == 0)).then(|| 15 + data[0] - delay),
        }
    }
}

impl Timed {
    /// Whether `write` makes the memory PLL calibrate: its power, as it comes; or, of one that does not do
    /// it from the cold, its divider's second write, behind the vendor's values.
    fn calibrates(&self, write: &Write) -> bool {
        use oer_soc_espressif_esp32s31_pac::pmu::imm_hp_ck_power_1::{
            OFFSET, TIE_HIGH_XPD_MPLL_MASK,
        };
        let is = |region, offset| (write.region, write.offset) == (region, offset);
        match self.stuck {
            Stuck::FirstCalibration => {
                let divider = (regions::lp_aon_clkrst::REGION, offset!(mspi_div::OFFSET));
                let writes = self.writes.borrow();
                let earlier = writes
                    .iter()
                    .filter(|(region, at, _)| (*region, *at) == divider);
                is(divider.0, divider.1) && earlier.count() == 1
            }
            Stuck::Nothing
            | Stuck::Calibration
            | Stuck::AnalogHosts
            | Stuck::CacheSync
            | Stuck::Transfers => {
                is(regions::pmu::REGION, offset!(OFFSET))
                    && write.value & TIE_HIGH_XPD_MPLL_MASK != 0
            }
        }
    }
}

impl Answers for Timed {
    fn facts(
        &self,
        region: oer_portable_machine_model::Region,
    ) -> Option<&'static oer_portable_machine_model::BlockFacts> {
        oer_soc_espressif_esp32s31_testing_models::facts::of(region)
    }

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        if write.region == regions::iomux_mspi_pin::REGION {
            let before = self.pads.replace(Pads::of(block.image()));
            if self.pads.get().strobe != before.strobe {
                self.changed.set(true);
            }
        }
        let heard = self
            .pads
            .get()
            .point
            .is_some_and(|point| self.heard.contains(&point));
        self.model.read_wrong(!heard || self.changed.get());
        let started = self.model.transactions().len();
        self.model.written(block, write);
        if self.model.transactions().len() != started {
            self.changed.set(false);
        }
        if self.calibrates(write) {
            self.pll.begins(write.now);
        }
        self.analog.written(write);
        self.synced
            .borrow_mut()
            .extend(self.caches.written(block, write));
        let mut moved = self.moved.borrow_mut();
        for now in rest::stands(block, write, self.model.is_asleep()) {
            let before = moved
                .iter()
                .rev()
                .find(|(one, _)| core::mem::discriminant(one) == core::mem::discriminant(&now));
            if before.is_none_or(|(one, _)| *one != now) {
                moved.push((now, write.now.as_micros()));
            }
        }
        self.writes
            .borrow_mut()
            .push((write.region, write.offset, write.now.as_micros()));
    }
    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        if self.forgets_pages.get()
            && read.region == regions::memspi2::REGION
            && read.offset == CONTENT
        {
            return block.set(read.offset, 0);
        }
        if read.region == regions::memspi2::REGION && read.offset == rest::QUEUES {
            // Every queue empty, or none.
            let empty = self.stuck != Stuck::Transfers;
            return block.set(read.offset, if empty { u32::MAX } else { 0 });
        }
        self.pll.read(block, read);
        if read.now.as_micros() < self.pll_from.get()
            && read.region == regions::hp_sys_clkrst::REGION
            && read.offset == offset!(ana_pll_ctrl0::OFFSET)
        {
            block.put(read.offset, ana_pll_ctrl0::REG_MSPI_CAL_END_MASK, 0);
        }
        self.analog.read(block, read);
        self.caches.read(block, read);
        self.model.read(block, read);
        if self.port_runs.get()
            && read.region == regions::memspi3::REGION
            && read.offset == offset!(oer_ip_espressif_spi1_mem_s_block::registers::cmd::OFFSET)
        {
            block.set(read.offset, u32::MAX);
        }
    }
}

type Log = JournalLog<Timed>;

fn journal(registers: [u8; 10], ends: HostIdle) -> Log {
    journal_with(registers, ends, Stuck::Nothing)
}

fn journal_with(registers: [u8; 10], ends: HostIdle, stuck: Stuck) -> Log {
    journal_heard(registers, ends, stuck, SEEN.collect())
}

/// [`journal_with`] where the port hears the die at the points `heard` alone. The pads
/// stand at another point before the start, as one before it may have left them.
fn journal_heard(registers: [u8; 10], ends: HostIdle, stuck: Stuck, heard: Vec<u32>) -> Log {
    let log = JournalLog::new(Timed {
        model: Model::new(registers, ends),
        stuck,
        pll: PllCalibration::new(
            Pll::Memory,
            if stuck == Stuck::Calibration {
                HostIdle::NeverAfterCommand
            } else {
                HostIdle::AfterEachCommand(MEMORY_PLL_CALIBRATED)
            },
        ),
        analog: AnalogMaster::new(
            HostScript::Idle(if stuck == Stuck::AnalogHosts {
                HostIdle::Never
            } else {
                HostIdle::AtFirstRead
            }),
            AnalogAsWritten::new(ANSWERED),
        ),
        caches: Caches::new(
            regions::cache::REGION,
            if stuck == Stuck::CacheSync {
                HostIdle::NeverAfterCommand
            } else {
                HostIdle::AfterEachCommand(cache::ONE_LINE_WRITTEN_BACK)
            },
        ),
        synced: RefCell::new(Vec::new()),
        pads: core::cell::Cell::new(Pads::of(
            std::vec![PADS_BEFORE; regions::iomux_mspi_pin::REGION.words().count()],
        )),
        heard,
        changed: core::cell::Cell::new(false),
        forgets_pages: core::cell::Cell::new(false),
        port_runs: core::cell::Cell::new(false),
        pll_from: core::cell::Cell::new(0),
        writes: RefCell::new(Vec::new()),
        moved: RefCell::new(Vec::new()),
    });
    // The pads as the chip's start leaves them; every other word is zero.
    let pads = log.block(regions::iomux_mspi_pin::REGION, PADS_BEFORE);
    assert!(pads.is_some());
    log
}

fn mmu<'a>(log: &'a Log) -> PsramMmu<Hooked<'a, Log, instances::Memspi2>> {
    PsramMmu::new(Entries::new(Block::hooked_at(log, instances::Memspi2)))
}

/// What one bring-up answered.
struct Run {
    /// The memory given out: its first byte's address and its bytes.
    answered: Result<(usize, usize), PsramStartFailure>,
    /// The read point that a start took.
    taken: Option<ReadPointTaken>,
    /// The range the memory was made of, once it was asked for.
    mapped: Option<MappedRange>,
    /// The owner given back with the failure wrote its
    /// entry to the PSRAM MMU's words: it is the owner over them.
    owner_returned: bool,
}

/// The analog bus's commands of `log`, in order, each with its place in the
/// journal.
fn on_the_bus(log: &Log) -> Vec<(usize, AnalogCommand)> {
    bus_view(&log.entries())
        .into_iter()
        .filter_map(|(at, entry)| match entry {
            Entry::Mark(OnTheBus::Command(command)) => Some((at.get(), command)),
            _ => None,
        })
        .collect()
}

/// The sync engine's commands of `log`.
fn synced(log: &Log) -> Vec<cache::Started> {
    log.answers().synced.borrow().clone()
}

/// Memory of `range`'s lines for good, zeroed and never touched, so that the
/// host gives it no pages.
fn lent(range: MappedRange) -> &'static mut [Line] {
    let lines = whole_lines(range);
    let bytes = std::vec![0_u8; (lines + 1) * size_of::<Line>()].leak();
    let (_, aligned, _) = bytemuck::pod_align_to_mut::<u8, Line>(bytes);
    &mut aligned[..lines]
}

type On<'a, I> = Hooked<'a, Log, I>;

/// The chip's devices over `log`.
struct Bench<'a> {
    cache: L1Cache<On<'a, instances::Cache>>,
    clock: PsramControllerClock<On<'a, instances::HpSysClkrst>>,
    clocks: BootClocks<On<'a, instances::HpSysClkrst>>,
    divider: MemoryPllDivider<On<'a, instances::LpAonClkrst>>,
    bus: Transport<On<'a, instances::I2cAnaMst>>,
    power: BootPower<On<'a, instances::Pmu>>,
    active: ActivePower<Plls, On<'a, instances::Pmu>>,
    gates: PllGates<On<'a, instances::HpAliveSys>>,
    controller: PsramController<On<'a, instances::Memspi2>>,
    port: PsramCommandPort<On<'a, instances::Memspi3>>,
    pads: PsramPads<On<'a, instances::IomuxMspiPin>>,
}

/// The devices of a [`Bench`], lent, and its cache's engine.
type Lent<'b, 'a> = (
    PsramDevices<
        'b,
        On<'a, instances::HpSysClkrst>,
        On<'a, instances::Pmu>,
        On<'a, instances::HpAliveSys>,
        On<'a, instances::Pmu>,
        On<'a, instances::Memspi2>,
        On<'a, instances::Memspi3>,
        On<'a, instances::IomuxMspiPin>,
        On<'a, instances::I2cAnaMst>,
        On<'a, instances::LpAonClkrst>,
    >,
    SyncEngine<'b, On<'a, instances::Cache>>,
);

impl<'a> Bench<'a> {
    fn new(log: &'a Log) -> Self {
        Self {
            cache: L1Cache::new(Control::new(Block::hooked_at(log, instances::Cache))),
            clock: PsramControllerClock::new(HpSysClkrstPsramClock::new(Block::hooked_at(
                log,
                instances::HpSysClkrst,
            ))),
            clocks: BootClocks::new(HpSysClkrstBootClock::new(Block::hooked_at(
                log,
                instances::HpSysClkrst,
            ))),
            divider: MemoryPllDivider::new(LpAonClkrstMemoryPll::new(Block::hooked_at(
                log,
                instances::LpAonClkrst,
            ))),
            bus: Transport::new(Block::hooked_at(log, instances::I2cAnaMst)),
            power: BootPower::new(PmuBootClock::new(Block::hooked_at(log, instances::Pmu))),
            active: ActivePower::new(PmuActiveCkPower::new(Block::hooked_at(log, instances::Pmu))),
            gates: PllGates::new(HpAliveSysPllClock::new(Block::hooked_at(
                log,
                instances::HpAliveSys,
            ))),
            controller: PsramController::new(Controller::new(Block::hooked_at(
                log,
                instances::Memspi2,
            ))),
            port: PsramCommandPort::new(CommandPort::new(Block::hooked_at(
                log,
                instances::Memspi3,
            ))),
            pads: PsramPads::new(IomuxMspiPsramPins::new(Block::hooked_at(
                log,
                instances::IomuxMspiPin,
            ))),
        }
    }

    fn lend(&mut self) -> Lent<'_, 'a> {
        (
            PsramDevices {
                clocks: &mut self.clocks,
                clock: &mut self.clock,
                power: &mut self.power,
                gates: &mut self.gates,
                divider: &mut self.divider,
                analog: Master::new(&mut self.bus),
                active: &mut self.active,
                controller: &mut self.controller,
                port: &mut self.port,
                pads: &mut self.pads,
            },
            self.cache.sync_engine(),
        )
    }
}

/// Bring the PSRAM up over `log`.
fn run(log: &Log, profile: PsramProfile) -> Run {
    let mut bench = Bench::new(log);
    let (devices, cache) = bench.lend();
    let mut mapped = None;
    let result = within!(
        log,
        deadline,
        start(
            devices,
            mmu(log),
            cache,
            profile,
            WAITS,
            &deadline,
            |range| {
                mapped = Some(range);
                lent(range)
            },
        )
    );
    let (answered, owner) = match result {
        Ok(up) => {
            let taken = up.read_point();
            let memory = up.lend();
            (
                Ok((memory.as_ptr().addr(), size_of_val(memory))),
                Err(taken),
            )
        }
        Err(not_mapped) => {
            let failure = not_mapped.failure();
            let (owner, _) = not_mapped.into_parts();
            (Err(failure), Ok(owner))
        }
    };
    let taken = owner.as_ref().err().copied();
    let owner_returned = owner.is_ok_and(|mut owner| {
        let before = log.accesses().len();
        owner.write_entry(EntryIndex::constant::<1023>(), U32::constant::<0>());
        log.accesses()[before..].iter().any(|access| {
            access.region == regions::memspi2::REGION && access.direction == Direction::Write
        })
    });
    Run {
        answered,
        taken,
        mapped,
        owner_returned,
    }
}

/// The bring-up's writes at `place`, each with its index in the journal.
fn writes_at(log: &Log, place: Place) -> Vec<(usize, Access)> {
    log.accesses()
        .into_iter()
        .enumerate()
        .filter(|(_, access)| access.direction == Direction::Write && access.place() == place)
        .collect()
}

/// The mode registers' transactions, those of the search apart.
fn mode_registers(log: &Log) -> Vec<Transaction> {
    let all = log.answers().model.transactions();
    all.into_iter()
        .filter(|one| !matches!(one.command, Some(Command::SyncRead | Command::SyncWrite)))
        .collect()
}

fn read(address: u8) -> Transaction {
    Transaction {
        command: Some(Command::ModeRegisterRead),
        address: u32::from(address),
        output: 0,
        dummy: Dummy::constant::<16>(),
    }
}

#[test]
fn a_cold_psram_comes_up_and_maps_its_size_from_the_window_s_first_page() {
    let log = journal(
        REGISTERS,
        HostIdle::AfterEachCommand(Duration::from_micros(1)),
    );
    let run = run(&log, profile(16 * MIB));
    assert_eq!(
        run.mapped,
        Some(MappedRange {
            virtual_start: crate::WINDOW_BASE,
            len: density_bytes(mr2::Density::Mib16),
        })
    );
    let Ok((first, bytes)) = run.answered else {
        panic!("the memory is given out: {:?}", run.answered);
    };
    assert_eq!(bytes, 16 * MIB as usize);
    assert!(!run.owner_returned, "the owner ended before the loan");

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
    let transactions = mode_registers(&log);
    let write = |address: u8, pair: [u8; 2]| Transaction {
        command: Some(Command::ModeRegisterWrite),
        address: u32::from(address),
        output: u32::from(u16::from_le_bytes(pair)),
        dummy: Dummy::None,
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
        .map(|transaction| (transaction.command, transaction.dummy))
        .collect();
    assert_eq!(
        dummies,
        [
            (read(0).command, read(0).dummy),
            (write(0, [0, 0]).command, write(0, [0, 0]).dummy),
            (read(4).command, Dummy::constant::<16>()),
            (write(4, [0, 0]).command, Dummy::None),
            (read(8).command, Dummy::constant::<16>()),
            (write(8, [0, 0]).command, Dummy::None),
            (read(2).command, Dummy::constant::<16>()),
        ]
    );
    // The input word is read once a mode register read, never after a
    // write: up to the search, whose first transaction is the port's ninth, behind the one that
    // is read for nothing and the seven of the mode registers.
    let starts = writes_at(
        &log,
        Place::at(
            regions::memspi3::REGION,
            offset!(oer_ip_espressif_spi1_mem_s_block::registers::cmd::OFFSET),
        ),
    );
    let input_reads = log
        .accesses()
        .iter()
        .take(starts[8].0)
        .filter(|access| {
            access.direction == Direction::Read
                && access.place()
                    == Place::at(
                        regions::memspi3::REGION,
                        offset!(oer_ip_espressif_spi1_mem_s_block::registers::w::OFFSET),
                    )
        })
        .count();
    assert_eq!(input_reads, 4);
    assert_eq!(transactions[1], write(0, [registers[0], 0x0d]));
    assert_eq!(transactions[3], write(4, [registers[4], 0xa5]));
    assert_eq!(transactions[5], write(8, [registers[8], 0xa5]));

    // The family's map selects the size's entries from the first twice (each
    // found free, then each written and read back, which its `Ok` says
    // matched); nothing maps after them.
    let mut selected: Vec<u32> = writes_at(
        &log,
        Place::at(
            regions::memspi2::REGION,
            offset!(oer_ip_espressif_spi_mem_s_block::registers::mmu_item_index::OFFSET),
        ),
    )
    .into_iter()
    .map(|(_, selected)| {
        let index = selected.by(|at| {
            Entries::<Hooked<'_, Probe, instances::Memspi2>>::new(Block::hooked(at))
                .read_mmu_item_index()
                .mmu_item_index()
        });
        index.expect("the index's word")
    })
    .collect();
    selected.dedup();
    assert_eq!(selected, (0..256).chain(0..256).collect::<Vec<_>>());
    let dropped: Vec<_> = synced(&log)
        .iter()
        .map(|one| (one.command, one.map, one.start, one.bytes))
        .collect();
    assert_eq!(
        dropped,
        [(
            cache::Command::Invalidate,
            L1CacheMap::EMPTY.with(Cache::Data),
            // The memory given out, by the host's address of it.
            u32::try_from(first & 0xffff_ffff).unwrap(),
            16 * MIB,
        )]
    );
    // The lines are dropped after the last entry's write, and nothing is
    // mapped after it.
    let contents = writes_at(&log, Place::at(regions::memspi2::REGION, CONTENT));
    let after = writes_at(
        &log,
        Place::at(regions::cache::REGION, offset!(sync_ctrl::OFFSET)),
    )[0]
    .0;
    assert_eq!(contents.iter().filter(|(at, _)| *at < after).count(), 256);
    assert_eq!(contents.len(), 256);
}

#[test]
fn the_controller_is_powered_clocked_and_configured_before_its_mode_registers() {
    let log = journal(REGISTERS, HostIdle::AtFirstRead);
    let run = run(&log, profile(16 * MIB));
    assert!(run.answered.is_ok());
    let clkrst = HpSysClkrstBootClock::new(Block::hooked_at(&log, instances::HpSysClkrst));
    let ctrl = HpSysClkrstPsramClock::new(Block::hooked_at(&log, instances::HpSysClkrst))
        .read_psram_ctrl0();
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
    let pmu = PmuBootClock::new(Block::hooked_at(&log, instances::Pmu));
    let ldo = pmu.read_ext_ldo_ctrl();
    assert!(!ldo.ext_cur_lim(), "the current limit ends");
    assert!(ldo.ext_ldo_en_vdet());
    assert_eq!((ldo.ext_ldo_dref().get(), ldo.ext_ldo_mul().get()), (6, 5));
    assert!(pmu.read_psram_cfg().psram_xpd());
    let alive = HpAliveSysPllClock::new(Block::hooked_at(&log, instances::HpAliveSys));
    assert_eq!(
        alive.read_hp_clk_ctrl().hp_mpll_500m_clk_en(),
        ClockGate::Enabled
    );

    let spi2 = Controller::new(Block::hooked_at(&log, instances::Memspi2));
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
    let spi3 = CommandPort::new(Block::hooked_at(&log, instances::Memspi3));
    let clock = spi3.read_clock();
    assert_eq!(
        (clock.clkcnt_n(), clock.clkcnt_h(), clock.clkcnt_l()),
        (1, 0, 1)
    );
    let pins = IomuxMspiPsramPins::new(Block::hooked_at(&log, instances::IomuxMspiPin));
    assert_eq!(pins.read_psram_d_pin0().reg_psram_d_drv().get(), 2);

    // The cache's access is set after MR2's read, the first mode register
    // transaction after the chip select's timing.
    let first_start = writes_at(
        &log,
        Place::at(
            regions::memspi3::REGION,
            offset!(oer_ip_espressif_spi1_mem_s_block::registers::cmd::OFFSET),
        ),
    )[0]
    .0;
    let chip_select = writes_at(
        &log,
        Place::at(
            regions::memspi2::REGION,
            offset!(oer_ip_espressif_spi_mem_s_block::registers::smem_ac::OFFSET),
        ),
    );
    assert!(chip_select.last().unwrap().0 < first_start);
    let cache_access = writes_at(
        &log,
        Place::at(
            regions::memspi2::REGION,
            offset!(oer_ip_espressif_spi_mem_s_block::registers::cache_fctrl::OFFSET),
        ),
    );
    let last_start = writes_at(
        &log,
        Place::at(
            regions::memspi3::REGION,
            offset!(oer_ip_espressif_spi1_mem_s_block::registers::cmd::OFFSET),
        ),
    )
    .last()
    .unwrap()
    .0;
    assert!(cache_access.iter().all(|(index, _)| *index > last_start));
}

#[test]
fn the_memory_pll_is_powered_after_the_supply_s_settle_and_calibrated_before_the_first_command() {
    let log = journal(REGISTERS, HostIdle::AtFirstRead);
    assert!(run(&log, profile(16 * MIB)).answered.is_ok());
    let supply = offset!(oer_soc_espressif_esp32s31_pac::pmu::ext_ldo_ctrl::OFFSET);
    // Each write by its time on the journal's one clock, and by its place in the journal.
    let writes = log.answers().writes.borrow();
    let when = |wanted: Place| {
        writes
            .iter()
            .filter(|(region, at, _)| Place::at(*region, *at) == wanted)
            .map(|(_, _, now)| *now)
            .collect::<Vec<_>>()
    };
    let written = |place| {
        writes_at(&log, place)
            .into_iter()
            .map(|(index, _)| index)
            .collect::<Vec<_>>()
    };
    // The supply's power, its last write (the current limit lifted), its settle, then
    // everything of the PLL: its references, its ties and its 500-MHz gate.
    let supplied = written(Place::at(
        regions::pmu::REGION,
        offset!(oer_soc_espressif_esp32s31_pac::pmu::psram_cfg::OFFSET),
    ));
    let limited = *written(Place::at(regions::pmu::REGION, supply))
        .last()
        .unwrap();
    assert!(!supplied.is_empty() && supplied.iter().all(|index| *index < limited));
    // The level stands before the regulator gets its power: the reset's codes name 0.5 V.
    let levelled = writes_at(&log, Place::at(regions::pmu::REGION, supply))
        .into_iter()
        .filter(|(_, stored)| {
            let level = stored.by(|at| {
                let ldo = PmuBootClock::<Hooked<'_, Probe, instances::Pmu>>::new(Block::hooked(at))
                    .read_ext_ldo_ctrl();
                (ldo.ext_ldo_dref(), ldo.ext_ldo_mul())
            });
            level == Some((crate::SUPPLY.dref, crate::SUPPLY.mul))
        })
        .map(|(index, _)| index)
        .next()
        .unwrap();
    assert!(supplied.iter().all(|index| levelled < *index));
    let lifted = *when(Place::at(regions::pmu::REGION, supply))
        .last()
        .unwrap();
    let bound = WAITS.supply_settle.bound().as_micros();
    let ties = offset!(oer_soc_espressif_esp32s31_pac::pmu::imm_hp_ck_power_1::OFFSET);
    for (what, place) in [
        (
            "references",
            Place::at(
                regions::hp_sys_clkrst::REGION,
                offset!(oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::ref_500m_ctrl0::OFFSET),
            ),
        ),
        ("ties", Place::at(regions::pmu::REGION, ties)),
        (
            "gate",
            Place::at(
                regions::hp_alive_sys::REGION,
                offset!(oer_soc_espressif_esp32s31_pac::hp_alive_sys::hp_clk_ctrl::OFFSET),
            ),
        ),
    ] {
        let settled = when(place)[0].checked_sub(lifted).unwrap();
        assert!(settled >= bound, "{what}: {settled} µs after the supply");
        assert!(
            settled < bound + 50,
            "{what}: {settled} µs, only the settle"
        );
    }
    let tied = written(Place::at(regions::pmu::REGION, ties));
    // Each value reads its byte and writes it back with its own field changed, over
    // what the ones before it left.
    let commands = on_the_bus(&log);
    let mut bytes = std::collections::BTreeMap::new();
    let mut at = Vec::new();
    assert_eq!(commands.len(), 2 * IN_ORDER.len(), "{commands:?}");
    for (pair, (address, value)) in commands.chunks(2).zip(IN_ORDER) {
        let [(_, read), (index, back)] = pair else {
            panic!("a read and a write a value: {pair:?}");
        };
        let held = bytes.get(&address).copied().unwrap_or(ANSWERED);
        assert_eq!(
            (read.direction, read.address, read.byte),
            (ReadWrite::Read, address, held)
        );
        assert_eq!(
            (back.direction, back.address, back.byte),
            (ReadWrite::Write, address, value.apply(held))
        );
        bytes.insert(address, value.apply(held));
        at.push(*index);
    }
    // The divider: the set-up's code between the capacitor's enable and the reference, the
    // rate's at the end; the calibration let run between the values and the rate's code.
    let dividers = written(Place::at(
        regions::lp_aon_clkrst::REGION,
        offset!(mspi_div::OFFSET),
    ));
    let [set_up, rate] = dividers[..] else {
        panic!("two divider writes: {dividers:?}");
    };
    assert!(at[1] < set_up && set_up < at[2] && at[3] < rate);
    let calibration = written(Place::at(regions::hp_sys_clkrst::REGION, CALIBRATIONS));
    let [let_run, started, stopped] = calibration[..] else {
        panic!("let run, a start and a stop: {calibration:?}");
    };
    assert!(
        let_run < tied[0],
        "no stop of an earlier start holds the first calibration"
    );
    assert!(at[3] < started && started < rate && rate < stopped);
    // The calibration's end is read twice: after the PLL's power and before its values, and
    // between the rate's code and the stop.
    let accesses = log.accesses();
    let ends: Vec<_> = accesses
        .iter()
        .enumerate()
        .filter(|(_, access)| {
            access.place() == Place::at(regions::hp_sys_clkrst::REGION, CALIBRATIONS)
                && access.direction == Direction::Read
        })
        .map(|(index, _)| index)
        .collect();
    let powered = written(Place::at(
        regions::pmu::REGION,
        offset!(oer_soc_espressif_esp32s31_pac::pmu::hp_active_hp_ck_power::OFFSET),
    ));
    let on = *tied.last().max(powered.last()).unwrap();
    assert!(ends.iter().any(|end| on < *end && *end < at[0]));
    assert!(ends.iter().any(|end| rate < *end && *end < stopped));
    // The function clock's word is the controller's; its last write opens it.
    let function_clock = *written(Place::at(
        regions::hp_sys_clkrst::REGION,
        offset!(oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::psram_ctrl0::OFFSET),
    ))
    .last()
    .unwrap();
    let command = written(Place::at(
        regions::memspi3::REGION,
        offset!(oer_ip_espressif_spi1_mem_s_block::registers::cmd::OFFSET),
    ));
    assert!(stopped < function_clock && function_clock < command[0]);
    let opened = *when(Place::at(
        regions::hp_sys_clkrst::REGION,
        offset!(oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::psram_ctrl0::OFFSET),
    ))
    .last()
    .unwrap();
    let divided = *when(Place::at(
        regions::lp_aon_clkrst::REGION,
        offset!(mspi_div::OFFSET),
    ))
    .last()
    .unwrap();
    assert!(
        opened - divided >= WAITS.memory_pll_rate.bound().as_micros(),
        "the PLL is at its rate before the controller has its clock"
    );
    // The two holds of the whole start, behind the write each settles; what is polled stands by
    // its reads.
    let hold = |behind: usize, wait: BootWait| {
        let length = wait.bound().as_micros() + TICK.as_micros();
        (behind + 1, RunDuration::from_micros(length))
    };
    assert_eq!(
        log.spun_at(),
        [
            hold(limited, WAITS.supply_settle),
            hold(stopped, WAITS.memory_pll_rate)
        ]
    );
    let aon = LpAonClkrstMemoryPll::new(Block::hooked_at(&log, instances::LpAonClkrst));
    assert_eq!(aon.read_mspi_div().mspi_fb_div().get(), 24, "500 MHz");
}

#[test]
fn an_analog_write_that_does_not_end_gives_the_owner_back_before_any_command() {
    let log = journal_with(REGISTERS, HostIdle::AtFirstRead, Stuck::AnalogHosts);
    let run = run(&log, profile(16 * MIB));
    assert_eq!(
        run.answered,
        Err(PsramStartFailure::Analog(Fault {
            address: Address::new(0x0b, 1),
            exhausted: WaitFailure::TimedOut("psram-mpll-analog"),
        }))
    );
    assert!(run.owner_returned, "the failure gives the owner back");
    assert!(log.answers().model.transactions().is_empty());
}

#[test]
fn a_profile_s_supply_is_the_level_the_phy_gets() {
    let level = PsramSupplyLevel {
        dref: U32::constant::<7>(),
        mul: U32::constant::<4>(),
    };
    let log = journal(REGISTERS, HostIdle::AtFirstRead);
    let run = run(&log, profile(16 * MIB).with_supply(level));
    assert!(run.answered.is_ok());
    let pmu = PmuBootClock::new(Block::hooked_at(&log, instances::Pmu));
    let ldo = pmu.read_ext_ldo_ctrl();
    assert_eq!(
        (ldo.ext_ldo_dref(), ldo.ext_ldo_mul()),
        (level.dref, level.mul)
    );
}

#[test]
fn a_memory_pll_that_calibrates_by_the_vendor_s_values_alone_comes_up() {
    let log = journal_with(REGISTERS, HostIdle::AtFirstRead, Stuck::FirstCalibration);
    assert!(run(&log, profile(16 * MIB)).answered.is_ok());
}

#[test]
fn a_memory_pll_that_does_not_calibrate_stops_the_bring_up_before_any_command() {
    let log = journal_with(REGISTERS, HostIdle::AtFirstRead, Stuck::Calibration);
    let run = run(&log, profile(16 * MIB));
    assert_eq!(
        run.answered,
        Err(PsramStartFailure::Wait(WaitFailure::TimedOut(
            "psram-mpll-calibration"
        )))
    );
    assert_eq!(
        on_the_bus(&log).len(),
        2 * IN_ORDER.len(),
        "it had its values before it was given up"
    );
    assert!(run.owner_returned, "the failure gives the owner back");
    assert!(log.answers().model.transactions().is_empty());
}

#[test]
fn a_density_the_model_does_not_name_maps_nothing_and_keeps_the_owner() {
    for code in [0, 2, 4] {
        let mut registers = REGISTERS;
        registers[2] = mr2::DENSITY.insert_truncated(registers[2], code);
        let log = journal(registers, HostIdle::AtFirstRead);
        let run = run(&log, profile(16 * MIB));
        assert_eq!(
            run.answered,
            Err(PsramStartFailure::UnsupportedDensity(code))
        );
        assert!(run.owner_returned, "the failure gives the owner back");
        assert!(synced(&log).is_empty());
        let spi2 = Controller::new(Block::hooked_at(&log, instances::Memspi2));
        assert!(!spi2.read_cache_fctrl().axi_req_en(), "no cache access");
        assert_eq!(
            writes_at(&log, Place::at(regions::memspi2::REGION, CONTENT)).len(),
            1,
            "nothing mapped: the run's own write alone"
        );
    }
}

#[test]
fn a_density_other_than_the_profile_s_maps_nothing() {
    let mut registers = REGISTERS;
    registers[2] = mr2::DENSITY
        .place(mr2::Density::Mib8.code())
        .apply(REGISTERS[2]);
    let log = journal(registers, HostIdle::AtFirstRead);
    let run = run(&log, profile(16 * MIB));
    assert_eq!(
        run.answered,
        Err(PsramStartFailure::DensityMismatch {
            found: Size::new(8 * MIB as usize).unwrap()
        })
    );
    assert!(run.owner_returned, "the failure gives the owner back");
    assert!(synced(&log).is_empty());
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
        let log = journal(registers, HostIdle::AtFirstRead);
        let run = run(&log, profile(mib * MIB));
        assert_eq!(
            run.answered.map(|(_, bytes)| bytes),
            Ok((mib * MIB) as usize)
        );
    }
}

#[test]
fn a_mode_register_transaction_that_never_ends_stops_the_bring_up_unmapped() {
    let log = journal(REGISTERS, HostIdle::NeverAfterCommand);
    let run = run(&log, profile(16 * MIB));
    assert_eq!(
        run.answered,
        Err(PsramStartFailure::Wait(WaitFailure::TimedOut(
            "psram-transaction"
        )))
    );
    assert!(run.owner_returned, "the failure gives the owner back");
    let started = log.answers().model.transactions();
    let commands: Vec<_> = started.iter().map(|one| one.command).collect();
    assert_eq!(commands, [Some(Command::SyncRead)], "one start");
    assert!(synced(&log).is_empty());
}

#[test]
fn a_mapping_whose_lines_are_not_dropped_keeps_the_owner_and_lends_nothing() {
    let log = journal_with(REGISTERS, HostIdle::AtFirstRead, Stuck::CacheSync);
    let run = run(&log, profile(16 * MIB));
    assert_eq!(
        run.answered,
        Err(PsramStartFailure::Wait(WaitFailure::TimedOut("cache-sync")))
    );
    assert!(run.mapped.is_some(), "the engine had the memory");
    assert!(run.owner_returned, "the failure gives the owner back");
}

#[test]
fn a_page_that_does_not_read_back_keeps_the_owner_and_drops_no_line() {
    let log = journal(REGISTERS, HostIdle::AtFirstRead);
    log.answers().forgets_pages.set(true);
    let run = run(&log, profile(16 * MIB));
    assert_eq!(
        run.answered,
        Err(PsramStartFailure::Mapping(BootFailure::Mmu(
            MmuFailure::Readback
        )))
    );
    assert!(run.owner_returned, "the failure gives the owner back");
    assert!(synced(&log).is_empty());
}

#[test]
fn a_valid_entry_without_the_psram_s_flag_stops_the_mapping_unwritten() {
    let log = journal(REGISTERS, HostIdle::AtFirstRead);
    // Valid, naming page 0, which the mapping's first entry is to name.
    Entries::new(Block::hooked_at(&log, instances::Memspi2)).modify_mmu_item_content(|w| {
        w.set_valid();
    });
    let left = log.accesses().len();
    let run = run(&log, profile(16 * MIB));
    assert_eq!(
        run.answered,
        Err(PsramStartFailure::Mapping(BootFailure::Mmu(
            MmuFailure::Occupied
        )))
    );
    assert!(run.owner_returned, "the failure gives the owner back");
    assert!(synced(&log).is_empty());
    let contents: Vec<_> = writes_at(&log, Place::at(regions::memspi2::REGION, CONTENT))
        .into_iter()
        .filter(|(at, _)| *at >= left)
        .collect();
    assert_eq!(contents.len(), 1, "the run's own write alone");
}

#[test]
fn the_last_entry_maps_its_page_and_nothing_past_the_table_or_the_page_field_does() {
    let base = WINDOW.virtual_base().get();
    let page = WINDOW.page_bytes().get();
    let log = journal(REGISTERS, HostIdle::NeverAfterCommand);
    let mut owner = mmu(&log);
    let before = log.accesses().len();
    let entries = u32::try_from(ENTRIES).unwrap();
    for (virtual_start, physical, failure) in [
        (base + entries * page, 0, MmuFailure::OutsideWindow),
        (base, page << PAGE_BITS, MmuFailure::PhysicalRange),
    ] {
        assert_eq!(
            map(
                &mut Mmu(&mut owner),
                At::new(virtual_start),
                At::new(physical),
                Offset::new(page)
            ),
            Err(BootFailure::Mmu(failure))
        );
    }
    assert_eq!(log.accesses().len(), before, "no word read or written");

    assert_eq!(
        map(
            &mut Mmu(&mut owner),
            At::new(base + (entries - 1) * page),
            At::new(7 * page),
            Offset::new(page)
        )
        .map(|mapped| mapped.len),
        Ok(Offset::new(page))
    );
    assert_eq!(
        owner.read_entry(EntryIndex::new(ENTRIES - 1).unwrap()),
        MmuEntry::Page(U32::constant::<7>())
    );
}

#[test]
fn the_profile_s_supply_is_the_ldo_codes_that_give_exactly_1800_mv() {
    let level = crate::SUPPLY;
    assert_eq!((level.dref.get(), level.mul.get()), (6, 5));
    // vref 16 (10 + 6) with mul 5: the formula gives 1800 mV exactly.
    assert_eq!((10 + 6) * (4 + 5) * 1000 * 1000, 1800 * 80_000);
}

#[test]
fn the_psram_s_clock_is_the_500_mhz_memory_pll_halved() {
    assert_eq!(
        crate::sequence::CONTROLLER_CLOCK,
        oer_ip_espressif_spi_mem_s_block::ClockDivider::Divided { n: 1, h: 0 }
    );
    assert_eq!(
        crate::sequence::PORT_CLOCK,
        oer_ip_espressif_spi1_mem_s_block::ClockDivider::Divided { n: 1, h: 0 }
    );
}

#[test]
fn the_controller_s_two_resets_are_asserted_together_then_released_together() {
    let log = journal(REGISTERS, HostIdle::AtFirstRead);
    let run = run(&log, profile(16 * MIB));
    assert!(run.answered.is_ok());
    let resets = log.writes_of(|at| {
        let ctrl = HpSysClkrstPsramClock::<Hooked<'_, Probe, instances::HpSysClkrst>>::new(
            Block::hooked(at),
        )
        .read_psram_ctrl0();
        (ctrl.reg_psram_axi_rst_en(), ctrl.reg_psram_apb_rst_en())
    });
    let mut resets: Vec<(Reset, Reset)> = resets.into_iter().map(|(_, pair)| pair).collect();
    resets.dedup();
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
    let log = journal(REGISTERS, HostIdle::AtFirstRead);
    let run = run(&log, profile(16 * MIB));
    assert!(run.answered.is_ok());
    let active = |at: &Probe| {
        PmuActiveCkPower::<Hooked<'_, Probe, instances::Pmu>>::new(Block::hooked(at))
            .read_hp_active_hp_ck_power()
    };
    let expected = JournalLog::<_, oer_portable_machine_model::Unmarked>::new(
        oer_soc_espressif_esp32s31_testing_models::facts::FromFacts,
    );
    PmuActiveCkPower::new(Block::hooked_at(&expected, instances::Pmu))
        .modify_hp_active_hp_ck_power(|w| {
            w.set_hp_active_xpd_mpll().set_hp_active_xpd_mpll_i2c();
        });
    let last = log.writes_of(active).pop().map(|(_, word)| word);
    assert!(last.is_some());
    assert_eq!(last, expected.writes_of(active).pop().map(|(_, word)| word));
}

#[test]
fn a_transaction_s_wait_covers_the_longest_transaction_at_the_port_s_clock() {
    let longest = oer_portable_bus_contracts_command_port::OctalDdr
        .longest_cycles()
        .count();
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

/// The bits of the port's command word that a command of ours sets, and one of another's.
const OURS: u32 = oer_ip_espressif_spi1_mem_s_block::registers::cmd::USR_MASK;
const ANOTHER_S: u32 = oer_ip_espressif_spi1_mem_s_block::registers::cmd::FLASH_PE_MASK;

/// How often `log`'s run read the port's command word.
fn looks_at_the_port(log: &JournalLog<Model>) -> usize {
    let command = Place::at(
        regions::memspi3::REGION,
        offset!(oer_ip_espressif_spi1_mem_s_block::registers::cmd::OFFSET),
    );
    log.accesses()
        .iter()
        .filter(|access| access.direction == Direction::Read && access.place() == command)
        .count()
}

/// The port busy with an earlier stage's transaction, then another's command as ours is about to
/// start, then ours running for a microsecond: each step is refused once.
#[test]
fn a_transaction_s_polls_ask_each_refused_step_again_and_set_it_up_once() {
    const BEFORE: &[Foreign] = &[
        Foreign {
            bits: OURS,
            begins: Begins::At(Duration::ZERO),
            lasts: Duration::from_micros(2),
        },
        Foreign {
            bits: ANOTHER_S,
            begins: Begins::WithTheSetUp,
            lasts: Duration::from_micros(1),
        },
    ];
    let ends = HostIdle::AfterEachCommand(Duration::from_micros(1));
    let log = JournalLog::new(Model::beside(REGISTERS, ends, BEFORE));
    let mut port =
        PsramCommandPort::new(CommandPort::new(Block::hooked_at(&log, instances::Memspi3)));
    let clock = log.read_time();
    let deadline = BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(
        &clock,
        BootBudget::below(Duration::from_millis(100), Duration::from_secs(1)).unwrap(),
    );
    let mut port = crate::sequence::Port {
        port: &mut port,
        deadline: &deadline,
    };
    let pair = oer_ip_ap_memory_octal_psram_block::write_pair(
        &mut port,
        mr2::ADDRESS,
        [1, 2],
        WAITS.transaction,
    );
    assert_eq!(pair, Ok(()));
    assert_eq!(looks_at_the_port(&log), 6, "each step asked again once");
    let user2_writes = log
        .accesses()
        .iter()
        .filter(|access| {
            access.direction == Direction::Write
                && access.place()
                    == Place::at(
                        regions::memspi3::REGION,
                        offset!(oer_ip_espressif_spi1_mem_s_block::registers::user2::OFFSET),
                    )
        })
        .count();
    assert_eq!(user2_writes, 1, "the transaction is set up once");
}

/// The port busy for three looks before it is idle, and for three more before the end.
#[test]
fn the_idle_and_the_end_are_each_polled_from_their_own_start() {
    // Four attempts fit the bound on a clock that ticks once a read: the
    // idle's four and the end's four would not fit one wait.
    let wait = wait("psram-transaction", Duration::from_micros(4));
    const BEFORE: &[Foreign] = &[Foreign {
        bits: OURS,
        begins: Begins::At(Duration::ZERO),
        lasts: Duration::from_micros(4),
    }];
    let ends = HostIdle::AfterEachCommand(Duration::from_micros(3));
    let log = JournalLog::new(Model::beside(REGISTERS, ends, BEFORE));
    let mut port =
        PsramCommandPort::new(CommandPort::new(Block::hooked_at(&log, instances::Memspi3)));
    let clock = log.read_time();
    let deadline = BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(
        &clock,
        BootBudget::below(Duration::from_millis(100), Duration::from_secs(1)).unwrap(),
    );
    let mut port = crate::sequence::Port {
        port: &mut port,
        deadline: &deadline,
    };
    let pair =
        oer_ip_ap_memory_octal_psram_block::write_pair(&mut port, mr2::ADDRESS, [1, 2], wait);
    assert_eq!(pair, Ok(()));
    assert_eq!(looks_at_the_port(&log), 9);
}

/// The numbers of what a search took: the window's ends and the point.
fn numbers(taken: ReadPointTaken) -> (u32, u32, u32) {
    let ReadPointTaken { window, point } = taken;
    let [first, last, point] =
        [window.first(), window.last(), point].map(|point| point.number().to_u32());
    (first, last, point)
}

/// Whether the port's last transaction began behind the last write of a pad.
fn read_behind_the_last_change(log: &Log) -> bool {
    let accesses = log.accesses();
    let last = |region: Region| {
        accesses
            .iter()
            .rposition(|one| one.region == region && one.direction == Direction::Write)
    };
    last(regions::memspi3::REGION) > last(regions::iomux_mspi_pin::REGION)
}

/// The search's place among the steps: behind the size, before the cache can
/// reach the die; its writes where no pad is delayed, whatever stood in the
/// pads; and the pads left at the point told.
#[test]
fn a_start_reads_at_the_middle_of_the_window_it_found() {
    for (heard, taken) in [
        (7..=22, (7, 22, 15)),
        (12..=30, (12, 30, 21)),
        (3..=15, (3, 15, 9)),
    ] {
        let log = journal_heard(
            REGISTERS,
            HostIdle::AtFirstRead,
            Stuck::Nothing,
            heard.collect(),
        );
        let run = run(&log, profile(16 * MIB));
        assert!(run.answered.is_ok(), "{:?}", run.answered);
        assert_eq!(run.taken.map(numbers), Some(taken));
        assert_eq!(log.answers().pads.get().point, Some(taken.2));
        let commands: Vec<_> = log
            .answers()
            .model
            .transactions()
            .into_iter()
            .map(|one| (one.command.unwrap(), one.address, one.dummy))
            .collect();
        // Two blocks of 128 octets: four transactions of 64.
        let writes: Vec<_> = (0..4)
            .map(|half| (Command::SyncWrite, 64 * half, Dummy::constant::<16>()))
            .collect();
        assert_eq!(commands[8..12], writes);
        let reads = &commands[12..];
        assert!(
            reads
                .iter()
                .all(|(command, at, dummy)| *command == Command::SyncRead
                    && at % 64 == 0
                    && *dummy == Dummy::constant::<34>())
        );
        // Every good point is read whole, a bad one to its first error, each behind a read for
        // nothing; and one more stands behind the change to the point taken.
        let width = (taken.1 - taken.0 + 1) as usize;
        assert_eq!(reads.len(), 31 + 4 * width + (31 - width) + 1);
        assert!(
            read_behind_the_last_change(&log),
            "no read of the program's is the first"
        );
        let last = writes_at(
            &log,
            Place::at(
                regions::memspi3::REGION,
                offset!(oer_ip_espressif_spi1_mem_s_block::registers::cmd::OFFSET),
            ),
        )
        .last()
        .unwrap()
        .0;
        let access = writes_at(
            &log,
            Place::at(
                regions::memspi2::REGION,
                offset!(oer_ip_espressif_spi_mem_s_block::registers::cache_fctrl::OFFSET),
            ),
        );
        assert!(!access.is_empty() && access.iter().all(|(at, _)| *at > last));
    }
}

/// A window under the least width refuses the start with what was found, the
/// pads without a delay, nothing mapped and the owner given back.
#[test]
fn a_window_under_the_least_width_refuses_the_start() {
    for (heard, found) in [
        (std::vec![], None),
        (std::vec![15], Some((15, 15))),
        ((11..=18).collect(), Some((11, 18))),
    ] {
        let log = journal_heard(REGISTERS, HostIdle::AtFirstRead, Stuck::Nothing, heard);
        let run = run(&log, profile(16 * MIB));
        let Err(PsramStartFailure::ReadWindow { found: told }) = run.answered else {
            panic!("the window is refused: {:?}", run.answered);
        };
        let ends = |window: crate::read_point::ReadWindow| {
            (
                window.first().number().to_u32(),
                window.last().number().to_u32(),
            )
        };
        assert_eq!(told.map(ends), found);
        assert!(run.mapped.is_none() && run.owner_returned);
        assert_eq!(log.answers().pads.get().point, Some(15));
        assert!(read_behind_the_last_change(&log));
    }
    // Nine points are enough where nine are asked for, and not where ten are.
    for (least, starts) in [(9, true), (10, false)] {
        let log = journal_heard(
            REGISTERS,
            HostIdle::AtFirstRead,
            Stuck::Nothing,
            (11..=19).collect(),
        );
        let search = ReadSearch::new(least, 2).unwrap();
        let run = run(&log, profile_with(16 * MIB, search));
        assert_eq!(run.answered.is_ok(), starts, "{least}");
    }
}
