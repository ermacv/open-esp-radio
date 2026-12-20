//! The boot owners over host memory from each instance's base: each test
//! fills the words with a pattern, runs one sequence of
//! `oer-chips-family-boot` on an owner and reads the fields back through a
//! typed view of the same words. Host memory never clears a command the owner starts,
//! so a sequence that starts one ends with that command's named timeout,
//! after every word it set up.

use std::{vec, vec::Vec};

use oer_chips_family_boot::{
    Access, BootFailure, FlashFailure, MmuFailure, WaitFailure,
    cache::{
        CacheGeometry, FetchSuspendRegisters, SuspendWaits, publish_code, with_fetch_suspended,
    },
    clock::{ActivePllPower, ClockRates, ClockWaits, CpuClockProfile, bring_up},
    flash::{FlashGeometry, FlashReadMode, FlashStart, StartOwners, read, take},
    mmu::{self, MmuTarget, MmuWindow},
    psram::{self, OctalPsramProfile, PsramOwners, PsramWaits},
    wait::{BootBudget, BootDeadline, BootWait},
};
use oer_portable_bounded::bits::U32;
use oer_portable_clock::Clock;
use oer_portable_time::{Duration, Instant};
use oer_portable_time_virtual::VirtualClock;

use super::{
    BusDividers, CacheMap, CacheRegisters, ClockRegisters, CpllDividers, CpuRoot, FlashRegisters,
    MemDivider, PsramRegisters, PsramSupplyLevel,
};
use oer_chips_esp32s31_pac::{
    cache::cache_host, hp_alive_sys::HpAliveSysPllClock as HpAliveSys,
    hp_sys_clkrst::HpSysClkrstBootClock as HpSysClkrst, instances,
    iomux_mspi_pin::IomuxMspiPsramPins as IomuxMspiPin,
    lp_aonclkrst::LpAonClkrstCpll as LpAonClkrst, pmu::PmuBootClock as Pmu,
    spi_mem_c::Spi0Flash as Spi0, spi_mem_s::Memspi2Psram as Memspi2,
    spi1_mem_c::Spi1Flash as Spi1, spi1_mem_s::Memspi3Psram as Memspi3,
};

fn memory(size: usize, fill: u32) -> Vec<u32> {
    vec![fill; size / 4]
}

/// Virtual time that moves a microsecond at every read.
struct Ticking<'a>(&'a VirtualClock);

impl Clock for Ticking<'_> {
    fn now(&self) -> Instant {
        self.0
            .advance(Duration::from_micros(1))
            .expect("the test's virtual time does not overflow")
    }
}

fn budget() -> BootBudget {
    BootBudget::below(Duration::from_millis(10), Duration::from_secs(9)).expect("below")
}

/// The PMU's active-state power: the radio PMU block's word, not this
/// PAC's soc blocks; the tests count its calls.
#[derive(Default)]
struct Active {
    cpu: usize,
    memory: usize,
}

impl ActivePllPower for Active {
    fn keep_cpu_pll(&mut self, _: Access<'_>) {
        self.cpu += 1;
    }
    fn keep_memory_pll(&mut self, _: Access<'_>) {
        self.memory += 1;
    }
}

/// The clock owner's four blocks over host memory.
struct ClockMemory {
    clkrst: Vec<u32>,
    aon: Vec<u32>,
    pmu: Vec<u32>,
    alive: Vec<u32>,
}

impl ClockMemory {
    fn new(fill: u32) -> Self {
        Self {
            clkrst: memory(instances::hp_sys_clkrst::SIZE, fill),
            aon: memory(instances::lp_aon_clkrst::SIZE, fill),
            pmu: memory(instances::pmu::SIZE, fill),
            alive: memory(instances::hp_alive_sys::SIZE, fill),
        }
    }

    fn owner(
        &mut self,
    ) -> ClockRegisters<
        oer_portable_mmio::Host<'_>,
        oer_portable_mmio::Host<'_>,
        oer_portable_mmio::Host<'_>,
        oer_portable_mmio::Host<'_>,
    > {
        ClockRegisters::host(
            &mut self.clkrst,
            &mut self.aon,
            &mut self.pmu,
            &mut self.alive,
        )
        .expect("host memory holds them")
    }
}

const PROFILE: CpuClockProfile<CpuRoot, BusDividers, CpllDividers> = CpuClockProfile {
    root: CpuRoot::Cpll,
    pll: Some(CpllDividers {
        feedback: 8,
        reference: U32::constant::<1>(),
    }),
    dividers: BusDividers {
        cpu: 1,
        mem: MemDivider::Same,
        sys: 1,
        apb: 1,
    },
    rates: ClockRates {
        cpu_hz: 160_000_000,
        mem_hz: 160_000_000,
        sys_hz: 80_000_000,
        apb_hz: 40_000_000,
    },
};

const WAITS: ClockWaits = ClockWaits {
    calibration: const {
        match BootWait::new("cpll-calibration", Duration::from_micros(100)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    calibration_settle: const {
        match BootWait::new("cpll-settle", Duration::from_micros(10)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    update: const {
        match BootWait::new("clock-update", Duration::from_micros(100)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
};

/// The CPU clock's reset clock is staged: the crystal, the CPU undivided,
/// the memory clock half of it, the system clock a third and the APB clock
/// half the system clock.
fn assert_reset_clock_staged<P: oer_portable_mmio::Placement>(view: &HpSysClkrst<P>) {
    assert_eq!(
        view.read_soc_clk_sel().reg_soc_clk_sel(),
        oer_chips_esp32s31_pac::hp_sys_clkrst::soc_clk_sel::RegSocClkSel::Xtal
    );
    let cpu = view.read_cpu_freq_ctrl0();
    assert_eq!(cpu.reg_cpu_clk_div_num(), 0);
    assert_eq!(cpu.reg_cpu_clk_div_numerator().get(), 0);
    assert_eq!(cpu.reg_cpu_clk_div_denominator().get(), 0);
    assert!(view.read_mem_freq_ctrl0().reg_mem_clk_div_num());
    assert_eq!(view.read_sys_freq_ctrl0().reg_sys_clk_div_num(), 2);
    assert_eq!(view.read_apb_freq_ctrl0().reg_apb_clk_div_num(), 1);
}

#[test]
fn a_running_update_holds_the_set_up_at_the_reset_clock_before_the_pll() {
    // All ones: the root reads PLL_F240M and an update reads running: the
    // reset clock is staged and its update's start is refused until its
    // wait ends, before the CPLL or its power is touched.
    let mut words = ClockMemory::new(u32::MAX);
    let aon_before = words.aon.clone();
    let virtual_clock = VirtualClock::new();
    let ticking = Ticking(&virtual_clock);
    let deadline = BootDeadline::start(&ticking, budget());
    let mut active_words = memory(instances::pmu::SIZE, 0x5a5a_a5a5);
    let active_before = active_words.clone();
    let mut active =
        crate::power::active_power::ActivePower::<crate::power::active_power::Plls, _>::host(
            &mut active_words,
        )
        .expect("host memory holds it");
    let mut owner = words.owner();
    assert_eq!(
        bring_up(&mut owner, &mut active, PROFILE, WAITS, &deadline),
        Err(BootFailure::Wait(WaitFailure::TimedOut("clock-update")))
    );
    drop(owner);
    drop(active);
    assert_eq!(active_words, active_before, "no PLL power changes");
    assert_eq!(words.aon, aon_before, "the CPLL's configuration is kept");
    let view = HpSysClkrst::host(&mut words.clkrst).expect("host memory holds it");
    assert_reset_clock_staged(&view);
}

#[test]
fn a_clock_off_its_profile_first_moves_to_the_reset_clock_through_one_update() {
    // All zeros: the root reads XTAL with every divider zero, so the reset
    // clock is staged and its update started; host memory never ends the
    // update, so the CPLL is never reached.
    let mut words = ClockMemory::new(0);
    let aon_before = words.aon.clone();
    let virtual_clock = VirtualClock::new();
    let ticking = Ticking(&virtual_clock);
    let deadline = BootDeadline::start(&ticking, budget());
    let mut active = Active::default();
    let mut owner = words.owner();
    assert_eq!(
        bring_up(&mut owner, &mut active, PROFILE, WAITS, &deadline),
        Err(BootFailure::Wait(WaitFailure::TimedOut("clock-update")))
    );
    drop(owner);
    assert_eq!(words.aon, aon_before, "the CPLL's configuration is kept");
    let view = HpSysClkrst::host(&mut words.clkrst).expect("host memory holds it");
    assert_reset_clock_staged(&view);
    assert!(
        view.read_root_clk_ctrl0().reg_soc_clk_update(),
        "one update started"
    );
    assert!(
        !view.read_ana_pll_ctrl0().reg_cpu_pll_cal_stop(),
        "no calibration ran"
    );
}

const GEOMETRY: CacheGeometry<CacheMap> = CacheGeometry {
    line_bytes: 64,
    data: CacheMap::Data,
    writeback_passes: 2,
    instruction: Some(CacheMap::BothInstructionCaches),
};

#[test]
fn a_range_the_size_field_cannot_hold_is_refused_before_any_write() {
    let mut words = memory(instances::cache::SIZE, 0);
    let before = words.clone();
    let virtual_clock = VirtualClock::new();
    let ticking = Ticking(&virtual_clock);
    let deadline = BootDeadline::start(&ticking, budget());
    let mut owner = CacheRegisters::host(&mut words).expect("host memory holds it");
    let sync = const {
        match BootWait::new("cache-sync", Duration::from_micros(50)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    };
    // 2^28 bytes: one past the 28-bit size field.
    assert_eq!(
        publish_code(&mut owner, GEOMETRY, 0, 1 << 28, sync, &deadline),
        Err(BootFailure::Cache(
            oer_chips_family_boot::cache::CacheFailure::RangeTooLarge
        ))
    );
    drop(owner);
    assert_eq!(words, before, "no word written");
}

#[test]
fn a_publication_starts_one_writeback_of_the_data_caches_whole_lines() {
    // All zeros: no command runs, and the engine never reports done.
    let mut words = memory(instances::cache::SIZE, 0);
    let virtual_clock = VirtualClock::new();
    let ticking = Ticking(&virtual_clock);
    let deadline = BootDeadline::start(&ticking, budget());
    let mut owner = CacheRegisters::host(&mut words).expect("host memory holds it");
    let sync = const {
        match BootWait::new("cache-sync", Duration::from_micros(50)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    };
    assert_eq!(
        publish_code(&mut owner, GEOMETRY, 0x5000_0123, 0x100, sync, &deadline),
        Err(BootFailure::Wait(WaitFailure::TimedOut("cache-sync")))
    );
    drop(owner);
    let (_buses, view) = cache_host(&mut words).expect("host memory holds it");
    assert_eq!(
        view.read_sync_map().sync_map().get(),
        0x10,
        "the data cache"
    );
    assert_eq!(view.read_sync_addr().sync_addr(), 0x5000_0100);
    assert_eq!(view.read_sync_size().sync_size().get(), 0x140);
    let ctrl = view.read_sync_ctrl();
    assert!(ctrl.writeback_ena(), "the writeback started");
    assert!(!ctrl.invalidate_ena() && !ctrl.clean_ena() && !ctrl.writeback_invalidate_ena());
}

const FLASH: FlashGeometry = FlashGeometry {
    capacity: 16 * 1024 * 1024,
};

/// SPI1 in QIO mode, idle, its status word sending no mode bits.
fn qio_spi1() -> Vec<u32> {
    let mut words = memory(instances::spi1::SIZE, 0);
    let mut view = Spi1::host(&mut words).expect("host memory holds it");
    view.modify_ctrl(|w| {
        w.set_fread_qio().set_fastrd_mode();
    });
    words
}

#[test]
fn a_flash_read_sets_up_the_read_modes_command_then_starts_the_user_command() {
    let mut spi0 = memory(instances::spi0::SIZE, 0);
    let mut spi1 = qio_spi1();
    let virtual_clock = VirtualClock::new();
    let ticking = Ticking(&virtual_clock);
    let deadline = BootDeadline::start(&ticking, budget());
    let mut owner = FlashRegisters::host(&mut spi0, &mut spi1).expect("host memory holds them");
    let wait = const {
        match BootWait::new("flash-command", Duration::from_micros(50)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    };
    let mut destination = [0_u32; 4];
    assert_eq!(
        read(&mut owner, FLASH, 0x2000, &mut destination, wait, &deadline),
        Err(BootFailure::Wait(WaitFailure::TimedOut("flash-command")))
    );
    drop(owner);
    let view = Spi1::host(&mut spi1).expect("host memory holds it");
    let user = view.read_user();
    assert!(user.usr_command() && user.usr_addr() && user.usr_dummy());
    assert!(user.usr_miso() && !user.usr_mosi());
    let user1 = view.read_user1();
    assert_eq!(
        user1.usr_addr_bitlen().get(),
        31,
        "24 address and 8 mode bits"
    );
    assert_eq!(user1.usr_dummy_cyclelen().get(), 3, "4 dummy cycles");
    let user2 = view.read_user2();
    assert_eq!(user2.usr_command_bitlen().get(), 7);
    assert_eq!(user2.usr_command_value(), 0xeb);
    assert_eq!(view.read_addr().usr_addr_value(), 0x2000);
    assert_eq!(view.read_miso_dlen().usr_miso_dbitlen().get(), 127);
    assert!(view.read_cmd().usr(), "the user command started");
}

#[test]
fn each_read_mode_writes_its_rom_opcode_address_bits_and_dummy_cycles() {
    let wait = const {
        match BootWait::new("flash-command", Duration::from_micros(50)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    };
    // The controller's read-mode bits, then the ROM's flash read: opcode,
    // address-phase bits, dummy cycles.
    for (qio, fast, dio, quad, dual, mode, opcode, address_bits, dummy_cycles) in [
        (
            true,
            true,
            false,
            false,
            false,
            FlashReadMode::Qio,
            0xeb,
            32,
            4,
        ),
        (
            false,
            true,
            true,
            false,
            false,
            FlashReadMode::Dio,
            0xbb,
            28,
            2,
        ),
        (
            false,
            true,
            false,
            true,
            false,
            FlashReadMode::Qout,
            0x6b,
            24,
            8,
        ),
        (
            false,
            true,
            false,
            false,
            true,
            FlashReadMode::Dout,
            0x3b,
            24,
            8,
        ),
        (
            false,
            true,
            false,
            false,
            false,
            FlashReadMode::FastRead,
            0x0b,
            24,
            8,
        ),
        (
            false,
            false,
            false,
            false,
            false,
            FlashReadMode::SlowRead,
            0x03,
            24,
            0,
        ),
    ] {
        let mut spi0 = memory(instances::spi0::SIZE, 0);
        let mut spi1 = memory(instances::spi1::SIZE, 0);
        Spi1::host(&mut spi1)
            .expect("host memory holds it")
            .modify_ctrl(|w| {
                w.assign_fread_qio(qio)
                    .assign_fastrd_mode(fast)
                    .assign_fread_dio(dio)
                    .assign_fread_quad(quad)
                    .assign_fread_dual(dual);
            });
        let virtual_clock = VirtualClock::new();
        let ticking = Ticking(&virtual_clock);
        let deadline = BootDeadline::start(&ticking, budget());
        let mut owner = FlashRegisters::host(&mut spi0, &mut spi1).expect("host memory holds them");
        let mut destination = [0_u32; 1];
        assert_eq!(
            read(&mut owner, FLASH, 0, &mut destination, wait, &deadline),
            Err(BootFailure::Wait(WaitFailure::TimedOut("flash-command"))),
            "{mode:?}"
        );
        drop(owner);
        let view = Spi1::host(&mut spi1).expect("host memory holds it");
        let user2 = view.read_user2();
        assert_eq!(user2.usr_command_value(), opcode, "{mode:?}");
        assert_eq!(user2.usr_command_bitlen().get(), 7, "an eight-bit command");
        let user1 = view.read_user1();
        assert_eq!(user1.usr_addr_bitlen().get() + 1, address_bits, "{mode:?}");
        let user = view.read_user();
        assert_eq!(user.usr_dummy(), dummy_cycles > 0, "{mode:?}");
        if dummy_cycles > 0 {
            assert_eq!(
                user1.usr_dummy_cyclelen().get() + 1,
                dummy_cycles,
                "{mode:?}"
            );
        }
    }
}

#[test]
fn a_flash_read_waits_for_every_command_of_the_word_before_writing_its_phases() {
    // Every command of SPI1's command word but the user one reads running.
    let mut spi0 = memory(instances::spi0::SIZE, 0);
    let mut spi1 = qio_spi1();
    spi1[oer_chips_esp32s31_pac::spi1_mem_c::cmd::OFFSET / 4] =
        oer_chips_esp32s31_pac::spi1_mem_c::cmd::BUSY
            & !oer_chips_esp32s31_pac::spi1_mem_c::cmd::COMMANDS;
    let before = spi1.clone();
    let virtual_clock = VirtualClock::new();
    let ticking = Ticking(&virtual_clock);
    let deadline = BootDeadline::start(&ticking, budget());
    let mut owner = FlashRegisters::host(&mut spi0, &mut spi1).expect("host memory holds them");
    let wait = const {
        match BootWait::new("flash-command", Duration::from_micros(50)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    };
    let mut destination = [0_u32; 1];
    assert_eq!(
        read(&mut owner, FLASH, 0, &mut destination, wait, &deadline),
        Err(BootFailure::Wait(WaitFailure::TimedOut("flash-command")))
    );
    drop(owner);
    assert_eq!(spi1, before, "no phase, address or length changed");
}

#[test]
fn a_flash_read_while_the_status_word_sends_mode_bits_is_refused_unwritten() {
    // All ones: the status word's mode-bit enable reads set.
    let mut spi0 = memory(instances::spi0::SIZE, 0);
    let mut spi1 = memory(instances::spi1::SIZE, u32::MAX);
    let mut owner = FlashRegisters::host(&mut spi0, &mut spi1).expect("host memory holds them");
    let virtual_clock = VirtualClock::new();
    let ticking = Ticking(&virtual_clock);
    let deadline = BootDeadline::start(&ticking, budget());
    let wait = const {
        match BootWait::new("flash-command", Duration::from_micros(50)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    };
    let mut destination = [0_u32; 1];
    assert_eq!(
        read(&mut owner, FLASH, 0, &mut destination, wait, &deadline),
        Err(BootFailure::Flash(FlashFailure::StatusModeBits))
    );
    drop(owner);
    assert!(spi1.iter().all(|&word| word == u32::MAX), "nothing written");
}

const FLASH_WINDOW: MmuWindow = MmuWindow {
    virtual_base: 0x4000_0000,
    page_bytes: 0x1_0000,
    first_entry: 0,
    entries: 1024,
    physical_pages: 2048,
};

#[test]
fn a_flash_entry_maps_flash_only_and_an_invalid_one_is_never_page_zero() {
    let mut spi0 = memory(instances::spi0::SIZE, 0);
    let mut spi1 = memory(instances::spi1::SIZE, 0);
    let mut owner = FlashRegisters::host(&mut spi0, &mut spi1).expect("host memory holds them");
    assert_eq!(
        mmu::physical_address(&mut owner, FLASH_WINDOW, MmuTarget::Flash, 0x4000_1234),
        Err(BootFailure::Mmu(MmuFailure::Unmapped))
    );
    assert_eq!(
        mmu::map(
            &mut owner,
            FLASH_WINDOW,
            MmuTarget::Flash,
            0x4003_0000,
            0x7_0000,
            0x1_0000
        )
        .map(|mapped| mapped.len),
        Ok(0x1_0000)
    );
    assert_eq!(
        mmu::physical_address(&mut owner, FLASH_WINDOW, MmuTarget::Flash, 0x4003_0010),
        Ok(0x7_0010)
    );
    drop(owner);
    let view = Spi0::host(&mut spi0).expect("host memory holds it");
    let content = view.read_mmu_item_content();
    assert!(content.valid() && !content.sensitive());
    assert_eq!(content.paddr().get(), 7);
    assert_eq!(view.read_spi_mem_mmu_item_index().spi_mmu_item_index(), 3);

    let mut spi0 = memory(instances::spi0::SIZE, 0);
    let mut owner = FlashRegisters::host(&mut spi0, &mut spi1).expect("host memory holds them");
    assert_eq!(
        mmu::map(
            &mut owner,
            FLASH_WINDOW,
            MmuTarget::Psram,
            0x4000_0000,
            0,
            0x1_0000
        ),
        Err(BootFailure::Mmu(MmuFailure::Readback)),
        "a PSRAM target is written invalid"
    );
}

const PSRAM_WINDOW: MmuWindow = MmuWindow {
    virtual_base: 0x5000_0000,
    page_bytes: 0x1_0000,
    first_entry: 0,
    entries: 1024,
    physical_pages: 1024,
};

/// The PSRAM owner's three blocks over host memory.
struct PsramMemory {
    memspi2: Vec<u32>,
    memspi3: Vec<u32>,
    pins: Vec<u32>,
}

impl PsramMemory {
    fn new() -> Self {
        Self {
            memspi2: memory(instances::memspi2::SIZE, 0),
            memspi3: memory(instances::memspi3::SIZE, 0),
            pins: memory(instances::iomux_mspi_pin::SIZE, 0),
        }
    }

    fn owner(
        &mut self,
    ) -> PsramRegisters<
        oer_portable_mmio::Host<'_>,
        oer_portable_mmio::Host<'_>,
        oer_portable_mmio::Host<'_>,
    > {
        PsramRegisters::host(&mut self.memspi2, &mut self.memspi3, &mut self.pins)
            .expect("host memory holds them")
    }
}

#[test]
fn a_psram_entry_needs_its_access_flag_and_valid_flag() {
    let mut words = PsramMemory::new();
    {
        let mut view = Memspi2::host(&mut words.memspi2).expect("host memory holds it");
        view.modify_mmu_item_content(|w| {
            w.set_valid().set_paddr(U32::constant::<5>());
        });
    }
    let mut owner = words.owner();
    assert_eq!(
        mmu::physical_address(&mut owner, PSRAM_WINDOW, MmuTarget::Psram, 0x5000_0000),
        Err(BootFailure::Mmu(MmuFailure::Unmapped)),
        "valid without the PSRAM access flag is no PSRAM entry"
    );
    assert_eq!(
        mmu::map(
            &mut owner,
            PSRAM_WINDOW,
            MmuTarget::Psram,
            0x5000_0000,
            0,
            0x1_0000
        )
        .map(|mapped| mapped.virtual_start),
        Ok(0x5000_0000)
    );
    drop(owner);
    let view = Memspi2::host(&mut words.memspi2).expect("host memory holds it");
    let content = view.read_mmu_item_content();
    assert!(content.valid() && content.access_psram() && !content.sensitive());
    assert_eq!(content.paddr().get(), 0);
}

const PSRAM_PROFILE: OctalPsramProfile<PsramSupplyLevel> = OctalPsramProfile {
    supply: PsramSupplyLevel {
        dref: U32::constant::<6>(),
        mul: U32::constant::<5>(),
    },
    divider: 2,
    read_latency: 6,
    write_latency: 3,
    size: 16 * 1024 * 1024,
};

/// The analog bus over host memory: every host idle, so each of its
/// commands ends at its first observation, and every byte reads zero.
struct AnalogMemory {
    master: Vec<u32>,
    command_memory: Vec<u32>,
    lpcon: Vec<u32>,
    syscon: Vec<u32>,
}

impl AnalogMemory {
    fn new() -> Self {
        Self {
            master: memory(instances::i2c_ana_mst::SIZE, 0),
            command_memory: memory(instances::i2c_ana_mst_mem::SIZE, 0),
            lpcon: memory(instances::modem_lpcon::SIZE, 0),
            syscon: memory(instances::modem_syscon::SIZE, 0),
        }
    }

    fn bus(
        &mut self,
    ) -> super::AnalogBus<
        oer_portable_mmio::Host<'_>,
        oer_portable_mmio::Host<'_>,
        oer_portable_mmio::Host<'_>,
        oer_portable_mmio::Host<'_>,
    > {
        super::AnalogBus::new(
            oer_chips_esp32s31_pac::i2c_ana_mst::I2cAnaMst::host(&mut self.master)
                .expect("host memory holds it"),
            oer_chips_esp32s31_pac::i2c_ana_mst_mem::PhyI2cCommandRam::host(
                &mut self.command_memory,
            )
            .expect("host memory holds it"),
            super::AnalogMasterClock::new(
                oer_chips_esp32s31_pac::modem_lpcon::ModemLpconChipClocks::host(&mut self.lpcon)
                    .expect("host memory holds it"),
                oer_chips_esp32s31_pac::modem_syscon::ModemSysconClockReset::host(&mut self.syscon)
                    .expect("host memory holds it"),
            ),
        )
    }
}

const PSRAM_WAITS: PsramWaits = PsramWaits {
    memory_pll_analog: const {
        match BootWait::new("psram-mpll-analog", Duration::from_micros(1000)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    supply_settle: const {
        match BootWait::new("psram-supply", Duration::from_micros(1000)) {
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

/// The memory PLL's analog step wrote `I2C_MPLL_IR_CAL_EXT_CAP` = 3 to
/// MPLL byte 1 on host 0, the byte's other bits as read (zero), and the
/// bus's clock is off again.
fn assert_memory_pll_analog_written(analog: &mut AnalogMemory) {
    use oer_chips_esp32s31_pac::{
        dictionaries::ClockGate, i2c_ana_mst::I2cAnaMst, i2c_ana_mst::dictionaries::ReadWrite,
        modem_lpcon::ModemLpconChipClocks,
    };
    let master = I2cAnaMst::host(&mut analog.master).expect("host memory holds it");
    let command = master.read_i2c0_ctrl();
    assert_eq!(command.slave_addr(), 0x0b, "the memory PLL's block");
    assert_eq!(command.slave_reg_addr(), 1, "its byte 1");
    assert_eq!(command.read_write(), ReadWrite::Write);
    assert_eq!(
        command.data(),
        0b11,
        "the field's 3, every other bit as read"
    );
    let gate = ModemLpconChipClocks::host(&mut analog.lpcon).expect("host memory holds it");
    assert_eq!(
        gate.read_clk_conf().clk_i2c_mst_en(),
        ClockGate::Disabled,
        "the bus's clock is off after its lend"
    );
}

#[test]
fn a_mode_register_read_selects_four_byte_addresses_even_at_address_zero() {
    let mut clock = ClockMemory::new(0);
    let mut analog = AnalogMemory::new();
    let mut psram = PsramMemory::new();
    let mut cache_words = memory(instances::cache::SIZE, 0);
    let mut active_words = memory(instances::pmu::SIZE, 0);
    let virtual_clock = VirtualClock::new();
    let ticking = Ticking(&virtual_clock);
    let deadline = BootDeadline::start(&ticking, budget());
    let mut clock_owner = clock.owner();
    let psram_owner = psram.owner();
    let mut cache_owner = CacheRegisters::host(&mut cache_words).expect("host memory holds it");
    let mut active =
        crate::power::active_power::ActivePower::<crate::power::active_power::Plls, _>::host(
            &mut active_words,
        )
        .expect("host memory holds it");
    assert_eq!(
        psram::bring_up(
            PsramOwners {
                clock: &mut clock_owner,
                analog: &mut analog.bus(),
                active: &mut active,
                psram: psram_owner,
                cache: &mut cache_owner,
            },
            PSRAM_PROFILE,
            GEOMETRY,
            PSRAM_WAITS,
            &deadline,
        )
        .map(|mapped| mapped.mapped())
        .map_err(|error| error.failure()),
        Err(BootFailure::Wait(WaitFailure::TimedOut("psram-command")))
    );
    let command = Memspi3::host(&mut psram.memspi3).expect("host memory holds it");
    assert!(command.read_cmd().usr(), "the first MR read was submitted");
    assert_eq!(command.read_addr().usr_addr_value(), 0);
    assert!(
        command.read_cache_fctrl().cache_usr_addr_4byte(),
        "a 32-bit address also needs the user-command four-byte selector"
    );
}

#[test]
fn a_cold_psram_is_powered_and_clocked_and_its_first_mode_register_read_never_ending_maps_nothing()
{
    let mut clock = ClockMemory::new(0);
    {
        let mut view = Pmu::host(&mut clock.pmu).expect("host memory holds it");
        view.modify_ext_ldo_ctrl(|w| {
            w.set_ext_ldo_tie_high();
        });
    }
    let mut psram = PsramMemory::new();
    let mut analog = AnalogMemory::new();
    let mut cache_words = memory(instances::cache::SIZE, 0);
    let virtual_clock = VirtualClock::new();
    let ticking = Ticking(&virtual_clock);
    let deadline = BootDeadline::start(&ticking, budget());
    let mut active_words = memory(instances::pmu::SIZE, 0x5a5a_a5a5);
    let active_before = active_words.clone();
    let mut active =
        crate::power::active_power::ActivePower::<crate::power::active_power::Plls, _>::host(
            &mut active_words,
        )
        .expect("host memory holds it");
    let mut clock_owner = clock.owner();
    let psram_owner = psram.owner();
    let mut cache_owner = CacheRegisters::host(&mut cache_words).expect("host memory holds it");
    assert_eq!(
        psram::bring_up(
            PsramOwners {
                clock: &mut clock_owner,
                analog: &mut analog.bus(),
                active: &mut active,
                psram: psram_owner,
                cache: &mut cache_owner,
            },
            PSRAM_PROFILE,
            GEOMETRY,
            PSRAM_WAITS,
            &deadline,
        )
        .map(|mapped| mapped.mapped())
        .map_err(|error| error.failure()),
        Err(BootFailure::Wait(WaitFailure::TimedOut("psram-command")))
    );
    drop((clock_owner, cache_owner));
    drop(active);
    assert_active_power(&mut active_words, &active_before, false);
    assert_memory_pll_analog_written(&mut analog);

    let view = HpSysClkrst::host(&mut clock.clkrst).expect("host memory holds it");
    let ctrl = view.read_psram_ctrl0();
    assert_eq!(
        ctrl.reg_psram_sys_clk_en(),
        oer_chips_esp32s31_pac::dictionaries::ClockGate::Enabled
    );
    assert_eq!(
        ctrl.reg_psram_pll_clk_en(),
        oer_chips_esp32s31_pac::dictionaries::ClockGate::Enabled
    );
    assert_eq!(
        ctrl.reg_psram_core_clk_en(),
        oer_chips_esp32s31_pac::dictionaries::ClockGate::Enabled
    );
    assert_eq!(
        ctrl.reg_psram_axi_rst_en(),
        oer_chips_esp32s31_pac::dictionaries::Reset::Released,
        "reset released"
    );
    assert_eq!(
        ctrl.reg_psram_apb_rst_en(),
        oer_chips_esp32s31_pac::dictionaries::Reset::Released,
        "reset released"
    );
    assert_eq!(ctrl.reg_psram_clk_src_sel().get(), 1, "MPLL");
    assert_eq!(view.read_ref_25m_ctrl0().reg_ref_25m_clk_div_num(), 19);
    assert_eq!(view.read_ref_50m_ctrl0().reg_ref_50m_clk_div_num(), 9);
    assert!(
        view.read_ref_500m_ctrl0().reg_ref_500m_sel()
            == oer_chips_esp32s31_pac::hp_sys_clkrst::ref_500m_ctrl0::RegRef500mSel::Mpll
    );
    let pmu = Pmu::host(&mut clock.pmu).expect("host memory holds it");
    let ldo = pmu.read_ext_ldo_ctrl();
    assert!(!ldo.ext_cur_lim(), "the current limit ends");
    assert!(ldo.ext_ldo_en_vdet() && !ldo.ext_ldo_tie_high());
    assert_eq!((ldo.ext_ldo_dref().get(), ldo.ext_ldo_mul().get()), (6, 5));
    assert!(pmu.read_psram_cfg().psram_xpd());
    let alive = HpAliveSys::host(&mut clock.alive).expect("host memory holds it");
    assert!(alive.read_hp_clk_ctrl().hp_mpll_500m_clk_en());

    let spi2 = Memspi2::host(&mut psram.memspi2).expect("host memory holds it");
    let sram_clk = spi2.read_sram_clk();
    assert!(
        sram_clk.sclk_equ_sysclk()
            == oer_chips_esp32s31_pac::dictionaries::MspiClockDivision::Divided
    );
    assert_eq!(
        (
            sram_clk.sclkcnt_n(),
            sram_clk.sclkcnt_h(),
            sram_clk.sclkcnt_l()
        ),
        (1, 0, 1)
    );
    assert!(
        spi2.read_timing_cali().dll_timing_cali() && spi2.read_smem_timing_cali().dll_timing_cali()
    );
    let ac = spi2.read_smem_ac();
    assert!(ac.cs_setup() && ac.cs_hold() && ac.split_trans_en());
    assert_eq!(
        (
            ac.cs_setup_time().get(),
            ac.cs_hold_time().get(),
            ac.cs_hold_delay().get()
        ),
        (3, 3, 2)
    );
    assert!(
        !spi2.read_cache_fctrl().axi_req_en(),
        "the cache's access waits for the density"
    );
    assert!(!spi2.read_mmu_item_content().valid(), "nothing mapped");
    let spi3 = Memspi3::host(&mut psram.memspi3).expect("host memory holds it");
    let clock3 = spi3.read_clock();
    assert_eq!(
        (clock3.clkcnt_n(), clock3.clkcnt_h(), clock3.clkcnt_l()),
        (1, 0, 1)
    );
    let ctrl = spi3.read_ctrl();
    assert!(
        ctrl.fdout_oct()
            && ctrl.fdin_oct()
            && ctrl.faddr_oct()
            && ctrl.fcmd_oct()
            && ctrl.fastrd_mode()
    );
    assert!(
        spi3.read_ddr().en()
            && spi3.read_ddr().cmd_dis()
                == oer_chips_esp32s31_pac::dictionaries::DdrCommandEdge::Dual
    );
    let user2 = spi3.read_user2();
    assert_eq!(
        (user2.usr_command_bitlen().get(), user2.usr_command_value()),
        (15, 0x4040)
    );
    let user1 = spi3.read_user1();
    assert_eq!(
        (
            user1.usr_addr_bitlen().get(),
            user1.usr_dummy_cyclelen().get()
        ),
        (31, 15)
    );
    assert_eq!(spi3.read_miso_dlen().usr_miso_dbitlen().get(), 15);
    let user = spi3.read_user();
    assert!(
        user.usr_command()
            && user.usr_addr()
            && user.usr_miso()
            && user.usr_dummy()
            && !user.usr_mosi()
    );
    let misc = spi3.read_misc();
    assert!(
        misc.cs1_dis() == oer_chips_esp32s31_pac::spi1_mem_s::dictionaries::ChipSelect::Active
            && misc.cs0_dis()
                == oer_chips_esp32s31_pac::spi1_mem_s::dictionaries::ChipSelect::Disabled,
        "the PSRAM's chip select"
    );
    assert!(spi3.read_cmd().usr(), "the mode register read started");
    let pins = IomuxMspiPin::host(&mut psram.pins).expect("host memory holds it");
    assert_eq!(pins.read_psram_d_pin0().reg_psram_d_drv().get(), 2);
    assert!(pins.read_psram_dqs_0_pin0().reg_psram_dqs_0_xpd());
}

const SUSPEND: SuspendWaits = SuspendWaits {
    autoload: const {
        match BootWait::new("icache-autoload", Duration::from_micros(20)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    preload: const {
        match BootWait::new("icache-preload", Duration::from_micros(20)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    sync: const {
        match BootWait::new("cache-sync-idle", Duration::from_micros(20)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    lock: const {
        match BootWait::new("cache-lock-idle", Duration::from_micros(20)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    freeze: const {
        match BootWait::new("icache-freeze", Duration::from_micros(20)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    thaw: const {
        match BootWait::new("icache-thaw", Duration::from_micros(20)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
};

#[test]
fn a_cache_that_never_reports_idle_has_fetch_opened_again() {
    // All zeros: autoload is off and never reports done.
    let mut words = memory(instances::cache::SIZE, 0);
    let virtual_clock = VirtualClock::new();
    let ticking = Ticking(&virtual_clock);
    let deadline = BootDeadline::start(&ticking, budget());
    let mut owner = CacheRegisters::host(&mut words).expect("host memory holds it");
    let result = with_fetch_suspended(&mut owner, SUSPEND, &deadline, || ());
    assert_eq!(
        result,
        Err(BootFailure::Wait(WaitFailure::TimedOut("icache-autoload")))
    );
    drop(owner);
    let (_buses, view) = cache_host(&mut words).expect("host memory holds it");
    assert!(
        view.read_l1_icache_ctrl().l1_icache_shut_ibus0()
            == oer_chips_esp32s31_pac::cache::dictionaries::IbusAccess::Enabled
    );
    assert!(
        !view
            .read_l1_icache0_autoload_ctrl()
            .l1_icache0_autoload_ena()
    );
}

#[test]
fn a_thaw_that_never_reports_restores_fetch_autoload_and_freeze() {
    // All ones: autoload runs, every idle flag and the freeze's done flag
    // read set, so the freeze takes effect and its thaw never reports.
    let mut words = memory(instances::cache::SIZE, u32::MAX);
    let virtual_clock = VirtualClock::new();
    let ticking = Ticking(&virtual_clock);
    let deadline = BootDeadline::start(&ticking, budget());
    let mut owner = CacheRegisters::host(&mut words).expect("host memory holds it");
    let result = with_fetch_suspended(&mut owner, SUSPEND, &deadline, || ());
    assert_eq!(
        result,
        Err(BootFailure::Wait(WaitFailure::TimedOut("icache-thaw")))
    );
    drop(owner);
    let (_buses, view) = cache_host(&mut words).expect("host memory holds it");
    assert!(
        view.read_l1_icache_ctrl().l1_icache_shut_ibus0()
            == oer_chips_esp32s31_pac::cache::dictionaries::IbusAccess::Enabled,
        "fetch open"
    );
    assert!(
        view.read_l1_icache_ctrl().l1_icache_shut_ibus1()
            == oer_chips_esp32s31_pac::cache::dictionaries::IbusAccess::Disabled,
        "bus 1 kept"
    );
    assert!(
        view.read_l1_icache0_autoload_ctrl()
            .l1_icache0_autoload_ena(),
        "autoload restarted"
    );
    let freeze = view.read_l1_cache_freeze_ctrl();
    assert!(!freeze.l1_icache0_freeze_en(), "thawed");
    assert!(!freeze.l1_icache0_freeze_mode(), "mode 0");
    assert!(
        freeze.l1_dcache_freeze_en(),
        "the data cache's freeze is kept"
    );
}

#[test]
fn a_mask_without_hart_1_leaves_every_cache_word_alone() {
    use oer_chips_family_boot::cache::open_secondary_fetch;
    let mut words = memory(instances::cache::SIZE, 0);
    let before = words.clone();
    let virtual_clock = VirtualClock::new();
    let ticking = Ticking(&virtual_clock);
    let deadline = BootDeadline::start(&ticking, budget());
    let mut owner = CacheRegisters::host(&mut words).expect("host memory holds it");
    assert_eq!(
        open_secondary_fetch(&mut owner, 0b01, SUSPEND, &deadline),
        Ok(())
    );
    drop(owner);
    assert_eq!(words, before);
}

#[test]
fn hart_1_s_suspension_shuts_only_its_bus_and_keeps_it_shut_on_a_failed_wait() {
    use oer_chips_family_boot::cache::open_secondary_fetch;
    // All zeros: hart 1's autoload is off and never reports done.
    let mut words = memory(instances::cache::SIZE, 0);
    let virtual_clock = VirtualClock::new();
    let ticking = Ticking(&virtual_clock);
    let deadline = BootDeadline::start(&ticking, budget());
    let mut owner = CacheRegisters::host(&mut words).expect("host memory holds it");
    assert_eq!(
        open_secondary_fetch(&mut owner, 0b11, SUSPEND, &deadline),
        Err(BootFailure::Wait(WaitFailure::TimedOut("icache-autoload")))
    );
    drop(owner);
    let (buses, view) = cache_host(&mut words).expect("host memory holds it");
    let control = buses.read_l1_icache_ctrl();
    assert!(
        control.l1_icache_shut_ibus1()
            == oer_chips_esp32s31_pac::cache::dictionaries::IbusAccess::Disabled,
        "hart 1's bus shut"
    );
    assert!(
        control.l1_icache_shut_ibus0()
            == oer_chips_esp32s31_pac::cache::dictionaries::IbusAccess::Enabled,
        "hart 0's bus kept"
    );
    assert!(!control.l1_icache_shut_ibus2() && !control.l1_icache_shut_ibus3());
    assert!(!buses.read_l1_dcache_ctrl().l1_dcache_shut_dbus0());
    assert!(
        !view
            .read_l1_icache1_autoload_ctrl()
            .l1_icache1_autoload_ena()
    );
}

#[test]
fn hart_1_s_thaw_that_never_reports_restores_its_cache_and_keeps_its_bus_shut() {
    use oer_chips_family_boot::cache::open_secondary_fetch;
    // All ones but hart 1's open bus: its autoload runs, every idle flag
    // and the freeze's done flag read set, so its thaw never reports.
    let mut words = memory(instances::cache::SIZE, u32::MAX);
    {
        let (_buses, mut view) = cache_host(&mut words).expect("host memory holds it");
        view.modify_l1_icache_ctrl(|w| {
            w.set_l1_icache_shut_ibus1(
                oer_chips_esp32s31_pac::cache::dictionaries::IbusAccess::Enabled,
            );
        });
    }
    let virtual_clock = VirtualClock::new();
    let ticking = Ticking(&virtual_clock);
    let deadline = BootDeadline::start(&ticking, budget());
    let mut owner = CacheRegisters::host(&mut words).expect("host memory holds it");
    assert_eq!(
        open_secondary_fetch(&mut owner, 0b10, SUSPEND, &deadline),
        Err(BootFailure::Wait(WaitFailure::TimedOut("icache-thaw")))
    );
    drop(owner);
    let (buses, view) = cache_host(&mut words).expect("host memory holds it");
    let control = buses.read_l1_icache_ctrl();
    assert!(
        control.l1_icache_shut_ibus1()
            == oer_chips_esp32s31_pac::cache::dictionaries::IbusAccess::Disabled,
        "hart 1's bus shut"
    );
    assert!(
        control.l1_icache_shut_ibus0()
            == oer_chips_esp32s31_pac::cache::dictionaries::IbusAccess::Disabled,
        "hart 0's bus kept"
    );
    assert!(
        view.read_l1_icache1_autoload_ctrl()
            .l1_icache1_autoload_ena(),
        "autoload restarted"
    );
    assert!(
        view.read_l1_icache0_autoload_ctrl()
            .l1_icache0_autoload_ena(),
        "hart 0's autoload kept"
    );
    let freeze = view.read_l1_cache_freeze_ctrl();
    assert!(!freeze.l1_icache1_freeze_en(), "thawed");
    assert!(!freeze.l1_icache1_freeze_mode(), "mode 0");
    assert!(freeze.l1_icache0_freeze_en(), "hart 0's freeze kept");
    assert!(freeze.l1_dcache_freeze_en(), "the data cache's freeze kept");
}

/// The boot sequence keeps its PLL powered without changing the radio's other fields.
fn assert_active_power(words: &mut [u32], before: &[u32], cpu: bool) {
    let mut expected = before.to_vec();
    let mut view =
        oer_chips_esp32s31_pac::pmu::PmuActiveCkPower::host(&mut expected).expect("host PMU");
    view.modify_hp_active_hp_ck_power(|w| {
        if cpu {
            w.set_hp_active_xpd_cpll().set_hp_active_xpd_cpll_i2c();
        } else {
            w.set_hp_active_xpd_mpll().set_hp_active_xpd_mpll_i2c();
        }
    });
    assert_eq!(
        words, expected,
        "only this PLL's active-state power changes"
    );
}

#[test]
fn the_entropy_start_asserts_then_releases_the_generator_s_reset() {
    use oer_chips_esp32s31_pac::{
        dictionaries::Reset, hp_apm::HpApmFilter, hp_mem_apm::HpMemApmFilter, lp_apm::LpApmFilter,
        lp_peri_clkrst::LpPericlkrstRngInit,
    };
    use oer_chips_family_boot::drivers::entropy;
    use oer_portable_mmio::Block;
    use oer_tools_test_journal::{AsWritten, Direction, JournalLog};

    use crate::regions;

    for fill in [0, u32::MAX] {
        let mut log = JournalLog::new(AsWritten);
        let lp_apm = log.block(regions::lp_apm::REGION, fill);
        let hp_apm = log.block(regions::hp_apm::REGION, fill);
        let hp_mem_apm = log.block(regions::hp_mem_apm::REGION, fill);
        let trng = log.block(regions::trng::REGION, fill);
        let rng_clock = log.block(regions::lp_periclkrst::REGION, fill);
        {
            let mut soc = super::Soc::parts(
                LpApmFilter::new(Block::hooked(&log, lp_apm).expect("the memory holds it")),
                HpApmFilter::new(Block::hooked(&log, hp_apm).expect("the memory holds it")),
                HpMemApmFilter::new(Block::hooked(&log, hp_mem_apm).expect("the memory holds it")),
                oer_chips_esp32s31_pac::trng::trng_divide(
                    Block::hooked(&log, trng).expect("the memory holds it"),
                )
                .0,
                LpPericlkrstRngInit::new(
                    Block::hooked(&log, rng_clock).expect("the memory holds it"),
                ),
            );
            entropy::start(
                &mut soc,
                &entropy::Profile {
                    noise_source: U32::constant::<1>(),
                    noise_position: U32::constant::<2>(),
                    repetition_cutoff: U32::constant::<3>(),
                    adaptive_cutoff: U32::constant::<4>(),
                    startup_samples: 5,
                },
            );
        }
        // Each write to the clock block, its reset field read by the PAC
        // from a copy of the block holding the written word alone.
        let resets: Vec<Reset> = log
            .accesses()
            .into_iter()
            .filter(|access| {
                access.region == regions::lp_periclkrst::REGION
                    && access.direction == Direction::Write
            })
            .map(|access| {
                let mut words = memory(instances::lp_periclkrst::SIZE, fill);
                words[usize::try_from(access.offset.get() / 4).unwrap()] = access.value;
                LpPericlkrstRngInit::host(&mut words)
                    .expect("host memory holds it")
                    .read_rng_ctrl()
                    .lp_rng_rst_en()
            })
            .collect();
        assert_eq!(
            resets.last_chunk::<2>(),
            Some(&[Reset::Asserted, Reset::Released]),
            "{fill:#x}"
        );
        // The health tests run: the TRNG's debug word as the start left it.
        let mut trng_words = memory(instances::trng::SIZE, fill);
        for access in log.accesses() {
            if access.region == regions::trng::REGION && access.direction == Direction::Write {
                trng_words[usize::try_from(access.offset.get() / 4).unwrap()] = access.value;
            }
        }
        let (trng, _) =
            oer_chips_esp32s31_pac::trng::trng_host(&mut trng_words).expect("host memory holds it");
        assert_eq!(
            trng.read_debug_conf().health_test_bypass(),
            oer_chips_esp32s31_pac::trng::debug_conf::HealthTestBypass::NotBypassed,
            "{fill:#x}"
        );
    }
}

#[test]
fn the_psram_start_asserts_then_releases_both_controller_resets() {
    use oer_chips_esp32s31_pac::dictionaries::Reset;
    use oer_portable_mmio::Block;
    use oer_tools_test_journal::{AsWritten, Direction, JournalLog};

    use crate::regions;

    let mut log = JournalLog::new(AsWritten);
    let clkrst = log.block(regions::hp_sys_clkrst::REGION, 0);
    let aon = log.block(regions::lp_aon_clkrst::REGION, 0);
    let pmu = log.block(regions::pmu::REGION, 0);
    let alive = log.block(regions::hp_alive_sys::REGION, 0);
    {
        let mut view = Pmu::new(Block::hooked(&log, pmu).expect("the memory holds it"));
        view.modify_ext_ldo_ctrl(|w| {
            w.set_ext_ldo_tie_high();
        });
    }
    let mut psram = PsramMemory::new();
    let mut cache_words = memory(instances::cache::SIZE, 0);
    let mut active_words = memory(instances::pmu::SIZE, 0);
    let virtual_clock = VirtualClock::new();
    let ticking = Ticking(&virtual_clock);
    let deadline = BootDeadline::start(&ticking, budget());
    {
        let mut clock_owner = ClockRegisters::parts(
            HpSysClkrst::new(Block::hooked(&log, clkrst).expect("the memory holds it")),
            LpAonClkrst::new(Block::hooked(&log, aon).expect("the memory holds it")),
            Pmu::new(Block::hooked(&log, pmu).expect("the memory holds it")),
            HpAliveSys::new(Block::hooked(&log, alive).expect("the memory holds it")),
        );
        let mut active = crate::power::active_power::ActivePower::<
            crate::power::active_power::Plls,
            _,
        >::host(&mut active_words)
        .expect("host memory holds it");
        let mut cache_owner = CacheRegisters::host(&mut cache_words).expect("host memory holds it");
        let mut analog = AnalogMemory::new();
        let outcome = psram::bring_up(
            PsramOwners {
                clock: &mut clock_owner,
                analog: &mut analog.bus(),
                active: &mut active,
                psram: psram.owner(),
                cache: &mut cache_owner,
            },
            PSRAM_PROFILE,
            GEOMETRY,
            PSRAM_WAITS,
            &deadline,
        )
        .map(|mapped| mapped.mapped())
        .map_err(|error| error.failure());
        assert_eq!(
            outcome,
            Err(BootFailure::Wait(WaitFailure::TimedOut("psram-command")))
        );
    }
    // The clock block as each of its writes left it, the two resets of
    // the controller read from it by the PAC, a change at a time.
    let mut words = memory(instances::hp_sys_clkrst::SIZE, 0);
    let mut resets: Vec<(Reset, Reset)> = Vec::new();
    for access in log.accesses() {
        if access.region != regions::hp_sys_clkrst::REGION || access.direction != Direction::Write {
            continue;
        }
        words[usize::try_from(access.offset.get() / 4).unwrap()] = access.value;
        let ctrl = HpSysClkrst::host(&mut words)
            .expect("host memory holds it")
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
fn a_suspension_shuts_the_fetch_bus_and_opens_it_again() {
    use oer_chips_esp32s31_pac::cache::dictionaries::IbusAccess;
    use oer_portable_mmio::Block;
    use oer_tools_test_journal::{AsWritten, Direction, JournalLog};

    use crate::regions;

    // All ones: autoload runs and every idle and done flag reads set.
    let mut log = JournalLog::new(AsWritten);
    let block = log.block(regions::cache::REGION, u32::MAX);
    let virtual_clock = VirtualClock::new();
    let ticking = Ticking(&virtual_clock);
    let deadline = BootDeadline::start(&ticking, budget());
    {
        let (_buses, cache) = oer_chips_esp32s31_pac::cache::cache_divide(
            Block::hooked(&log, block).expect("the memory holds it"),
        );
        let mut cache = cache;
        // The bus open before the suspension, as a boot leaves it.
        cache.modify_l1_icache_ctrl(|w| {
            w.set_l1_icache_shut_ibus0(IbusAccess::Enabled);
        });
        let mut owner = CacheRegisters::part(cache);
        let _ = with_fetch_suspended(&mut owner, SUSPEND, &deadline, || ());
    }
    // The bus's access as each write to the cache left it, a change at a
    // time.
    let mut words = memory(instances::cache::SIZE, u32::MAX);
    let mut accesses: Vec<IbusAccess> = Vec::new();
    for access in log.accesses() {
        if access.region != regions::cache::REGION || access.direction != Direction::Write {
            continue;
        }
        words[usize::try_from(access.offset.get() / 4).unwrap()] = access.value;
        let (_buses, view) = cache_host(&mut words).expect("host memory holds it");
        let state = view.read_l1_icache_ctrl().l1_icache_shut_ibus0();
        if accesses.last() != Some(&state) {
            accesses.push(state);
        }
    }
    assert_eq!(
        accesses.last_chunk::<3>(),
        Some(&[
            IbusAccess::Enabled,
            IbusAccess::Disabled,
            IbusAccess::Enabled
        ])
    );
}

/// The cache's fetch, whose suspension ends at once: every idle flag reads
/// idle and the freeze's done flag follows the freeze.
#[derive(Default)]
struct Fetch {
    shut: bool,
    frozen: bool,
    suspensions: usize,
}

impl FetchSuspendRegisters for Fetch {
    fn shut_fetch(&mut self, _: Access<'_>, shut: bool) {
        self.shut = shut;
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

/// The flash clock's source and divider, and the cache's controller's
/// chip-select phases and times, as `(source, divider, setup, hold,
/// setup time, hold time)`.
fn flash_start_words(clock: &mut ClockMemory, spi0: &mut [u32]) -> (u32, u8, bool, bool, u32, u32) {
    use oer_chips_esp32s31_pac::dictionaries::ClockGate;
    let view = HpSysClkrst::host(&mut clock.clkrst).expect("host memory holds it");
    let ctrl = view.read_flash_ctrl0();
    for gate in [
        ctrl.reg_flash_sys_clk_en(),
        ctrl.reg_flash_pll_clk_en(),
        ctrl.reg_flash_core_clk_en(),
    ] {
        assert_eq!(gate, ClockGate::Enabled, "the flash clock's gates");
    }
    let spi0 = Spi0::host(spi0).expect("host memory holds it");
    let user = spi0.read_spi_mem_user();
    let times = spi0.read_spi_mem_ctrl2();
    (
        ctrl.reg_flash_clk_src_sel().get(),
        ctrl.reg_flash_core_clk_div_num(),
        user.spi_mem_cs_setup(),
        user.spi_mem_cs_hold(),
        times.spi_mem_cs_setup_time().get(),
        times.spi_mem_cs_hold_time().get(),
    )
}

/// Leave the flash clock and the chip-select words as a stage before the
/// bootstrap would: `source` and `divider`, both phases on, `setup` and
/// `hold` SPI clocks less one.
fn leave_flash_start(
    clock: &mut ClockMemory,
    spi0: &mut [u32],
    (source, divider): (u32, u8),
    (setup, hold): (u32, u32),
) {
    use oer_chips_esp32s31_pac::dictionaries::ClockGate;
    let mut view = HpSysClkrst::host(&mut clock.clkrst).expect("host memory holds it");
    view.modify_flash_ctrl0(|w| {
        w.set_reg_flash_sys_clk_en(ClockGate::Enabled)
            .set_reg_flash_pll_clk_en(ClockGate::Enabled)
            .set_reg_flash_core_clk_en(ClockGate::Enabled)
            .set_reg_flash_clk_src_sel(U32::new(source).expect("a source code"))
            .set_reg_flash_core_clk_div_num(divider);
    });
    let mut spi0 = Spi0::host(spi0).expect("host memory holds it");
    spi0.modify_spi_mem_user(|w| {
        w.set_spi_mem_cs_setup().set_spi_mem_cs_hold();
    });
    spi0.modify_spi_mem_ctrl2(|w| {
        w.set_spi_mem_cs_setup_time(U32::new(setup).expect("a setup time"))
            .set_spi_mem_cs_hold_time(U32::new(hold).expect("a hold time"));
    });
}

fn take_flash(clock: &mut ClockMemory, spi0: &mut [u32], fetch: &mut Fetch) -> FlashStart {
    let mut spi1 = memory(instances::spi1::SIZE, 0);
    let virtual_clock = VirtualClock::new();
    let ticking = Ticking(&virtual_clock);
    let deadline = BootDeadline::start(&ticking, budget());
    take(
        StartOwners {
            flash: &mut FlashRegisters::host(spi0, &mut spi1).expect("host memory holds them"),
            clock: &mut clock.owner(),
            cache: fetch,
        },
        SUSPEND,
        &deadline,
    )
    .expect("the fetch suspends")
}

#[test]
fn the_flash_take_moves_the_loaders_pll_clock_to_the_crystal_and_keeps_it_after() {
    let mut clock = ClockMemory::new(0);
    let mut spi0 = memory(instances::spi0::SIZE, 0);
    // The vendor's loader: the CPU PLL / 4, both chip-select times 0.
    leave_flash_start(&mut clock, &mut spi0, (2, 3), (0, 0));
    let mut fetch = Fetch::default();
    assert_eq!(
        take_flash(&mut clock, &mut spi0, &mut fetch),
        FlashStart::SetUp
    );
    assert_eq!((fetch.suspensions, fetch.shut), (1, false));
    assert_eq!(
        flash_start_words(&mut clock, &mut spi0),
        (0, 0, true, true, 0, 0),
        "the crystal undivided, one SPI clock of setup and of hold"
    );
    assert_eq!(
        take_flash(&mut clock, &mut spi0, &mut fetch),
        FlashStart::Kept
    );
    assert_eq!(fetch.suspensions, 1, "a kept take suspends nothing");
}

#[test]
fn the_flash_take_replaces_the_roms_chip_select_times_with_the_vendors_final_ones() {
    let mut clock = ClockMemory::new(0);
    let mut spi0 = memory(instances::spi0::SIZE, 0);
    // The ROM: the crystal undivided, setup 1 and hold 2.
    leave_flash_start(&mut clock, &mut spi0, (0, 0), (1, 2));
    let mut fetch = Fetch::default();
    assert_eq!(
        take_flash(&mut clock, &mut spi0, &mut fetch),
        FlashStart::SetUp
    );
    assert_eq!(
        flash_start_words(&mut clock, &mut spi0),
        (0, 0, true, true, 0, 0)
    );
}

/// Four chip-select fields with no two of a kind equal: the setup phase on
/// and the hold phase off, or the reverse, and the two times apart.
fn uneven_chip_selects() -> [super::flash::ChipSelectTimes; 2] {
    [
        super::flash::ChipSelectTimes {
            setup: true,
            hold: false,
            setup_time: U32::constant::<1>(),
            hold_time: U32::constant::<2>(),
        },
        super::flash::ChipSelectTimes {
            setup: false,
            hold: true,
            setup_time: U32::constant::<2>(),
            hold_time: U32::constant::<1>(),
        },
    ]
}

/// The four chip-select fields as the PAC's typed view reads them:
/// `(setup, hold, setup time, hold time)`.
fn chip_select_fields(spi0: &mut [u32]) -> (bool, bool, u32, u32) {
    let spi0 = Spi0::host(spi0).expect("host memory holds it");
    let user = spi0.read_spi_mem_user();
    let times = spi0.read_spi_mem_ctrl2();
    (
        user.spi_mem_cs_setup(),
        user.spi_mem_cs_hold(),
        times.spi_mem_cs_setup_time().get(),
        times.spi_mem_cs_hold_time().get(),
    )
}

#[test]
fn the_chip_select_owner_reads_each_of_its_four_fields_from_its_own_place() {
    for times in uneven_chip_selects() {
        let mut spi0 = memory(instances::spi0::SIZE, 0);
        {
            let mut view = Spi0::host(&mut spi0).expect("host memory holds it");
            view.modify_spi_mem_user(|w| {
                w.assign_spi_mem_cs_setup(times.setup)
                    .assign_spi_mem_cs_hold(times.hold);
            });
            view.modify_spi_mem_ctrl2(|w| {
                w.set_spi_mem_cs_setup_time(times.setup_time)
                    .set_spi_mem_cs_hold_time(times.hold_time);
            });
        }
        let mut spi1 = memory(instances::spi1::SIZE, 0);
        let owner = FlashRegisters::host(&mut spi0, &mut spi1).expect("host memory holds them");
        assert_eq!(owner.read_chip_select(), times);
    }
}

#[test]
fn the_chip_select_owner_writes_each_of_its_four_fields_to_its_own_place() {
    for times in uneven_chip_selects() {
        let mut spi0 = memory(instances::spi0::SIZE, 0);
        let mut spi1 = memory(instances::spi1::SIZE, 0);
        FlashRegisters::host(&mut spi0, &mut spi1)
            .expect("host memory holds them")
            .write_chip_select(times);
        assert_eq!(
            chip_select_fields(&mut spi0),
            (
                times.setup,
                times.hold,
                times.setup_time.get(),
                times.hold_time.get()
            )
        );
    }
}

#[test]
fn a_take_counts_one_nonzero_time_or_one_phase_off_as_not_wanted_and_writes_all_four() {
    // (setup, hold, setup time, hold time): each differs from the wanted
    // (on, on, 0, 0) in one field only.
    for (setup, hold, setup_time, hold_time) in [
        (true, true, 1, 0),
        (true, true, 0, 2),
        (true, false, 0, 0),
        (false, true, 0, 0),
    ] {
        let mut clock = ClockMemory::new(0);
        let mut spi0 = memory(instances::spi0::SIZE, 0);
        leave_flash_start(&mut clock, &mut spi0, (0, 0), (setup_time, hold_time));
        Spi0::host(&mut spi0)
            .expect("host memory holds it")
            .modify_spi_mem_user(|w| {
                w.assign_spi_mem_cs_setup(setup)
                    .assign_spi_mem_cs_hold(hold);
            });
        let mut fetch = Fetch::default();
        assert_eq!(
            take_flash(&mut clock, &mut spi0, &mut fetch),
            FlashStart::SetUp,
            "found ({setup}, {hold}, {setup_time}, {hold_time})"
        );
        assert_eq!(chip_select_fields(&mut spi0), (true, true, 0, 0));
    }
}
