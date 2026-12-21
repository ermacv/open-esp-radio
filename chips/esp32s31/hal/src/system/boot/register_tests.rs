//! The boot owners over host memory from each instance's base: each test
//! fills the words with a pattern, runs one sequence of
//! `oer-chips-family-boot` on an owner and reads the fields back through a
//! typed view of the same words. Host memory never clears a command the owner starts,
//! so a sequence that starts one ends with that command's named timeout,
//! after every word it set up.

use std::{vec, vec::Vec};

use oer_chips_family_boot::{
    BootFailure, WaitFailure,
    cache::{CacheGeometry, SuspendWaits, publish_code, with_fetch_suspended},
    wait::{BootBudget, BootDeadline, BootWait},
};
use oer_portable_bounded::bits::U32;
use oer_portable_clock::Clock;
use oer_portable_time::{Duration, Instant};
use oer_portable_time_virtual::VirtualClock;

use super::{CacheMap, CacheRegisters};
use oer_chips_esp32s31_pac::{cache::cache_host, instances};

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

#[test]
fn the_entropy_start_asserts_then_releases_the_generator_s_reset() {
    use oer_chips_esp32s31_pac::{
        dictionaries::Reset, hp_apm::HpApmFilter, hp_mem_apm::HpMemApmFilter, lp_apm::LpApmFilter,
        lp_peri_clkrst::LpPericlkrstRngInit,
    };
    use oer_chips_family_boot::drivers::entropy;
    use oer_portable_mmio::Block;
    use oer_tools_test_journal::{AsWritten, Direction, JournalLog};

    use oer_chips_esp32s31_testing_models::regions;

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
fn a_suspension_shuts_the_fetch_bus_and_opens_it_again() {
    use oer_chips_esp32s31_pac::cache::dictionaries::IbusAccess;
    use oer_portable_mmio::Block;
    use oer_tools_test_journal::{AsWritten, Direction, JournalLog};

    use oer_chips_esp32s31_testing_models::regions;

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
