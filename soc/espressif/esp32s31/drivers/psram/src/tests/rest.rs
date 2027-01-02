//! The half sleep and the way down, over the journal of the bring-up's tests: how the PSRAM stood after
//! each step, and what the die holds behind it.

use super::*;
use crate::rest::{HalfAsleep, Mapped, NotAsleep, StillAsleep, half_sleep, take_down, wake};
use oer_ip_espressif_spi_mem_s_block::registers::smem_axi_addr_ctrl;
use oer_soc_espressif_esp32s31_pac::pmu::imm_hp_ck_power_1;

/// The word that tells whether the controller's queues are empty.
pub(super) const QUEUES: Offset = offset!(smem_axi_addr_ctrl::OFFSET);

/// One thing of how the PSRAM stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Moved {
    Supply(bool),
    /// The memory PLL's tie in the PMU.
    Pll(bool),
    /// Its clock's gate.
    PllGate(bool),
    /// The controllers' source is the memory PLL.
    OnPll(bool),
    Function(bool),
    Bus(bool),
    Reset(bool),
    /// Every pad is held; no pad is.
    Held(bool),
    /// The power of the strobe's pad.
    Strobe(bool),
    Asleep(bool),
}

/// How things stand after `write`, as far as its block tells.
pub(super) fn stands(block: &BlockWords<'_>, write: &Write, asleep: bool) -> Vec<Moved> {
    let mut words = block.image();
    if write.region == regions::pmu::REGION {
        let supply = PmuBootClock::host(&mut words)
            .unwrap()
            .read_psram_cfg()
            .psram_xpd();
        let mut moved = std::vec![Moved::Supply(supply)];
        if write.offset == offset!(imm_hp_ck_power_1::OFFSET) {
            if write.value & imm_hp_ck_power_1::TIE_HIGH_XPD_MPLL_MASK != 0 {
                moved.push(Moved::Pll(true));
            }
            if write.value & imm_hp_ck_power_1::TIE_LOW_XPD_MPLL_MASK != 0 {
                moved.push(Moved::Pll(false));
            }
        }
        return moved;
    }
    if write.region == regions::hp_alive_sys::REGION {
        let gates = HpAliveSysPllClock::host(&mut words).unwrap();
        return std::vec![Moved::PllGate(
            gates.read_hp_clk_ctrl().hp_mpll_500m_clk_en() == ClockGate::Enabled
        )];
    }
    if write.region == regions::hp_sys_clkrst::REGION {
        let control = HpSysClkrstPsramClock::host(&mut words)
            .unwrap()
            .read_psram_ctrl0();
        return std::vec![
            Moved::OnPll(control.reg_psram_clk_src_sel().get() == 1),
            Moved::Function(control.reg_psram_core_clk_en() == ClockGate::Enabled),
            Moved::Bus(control.reg_psram_sys_clk_en() == ClockGate::Enabled),
            Moved::Reset(control.reg_psram_axi_rst_en() == Reset::Asserted),
        ];
    }
    if write.region == regions::iomux_mspi_pin::REGION {
        let pads = IomuxMspiPsramPins::host(&mut words).unwrap();
        let held = [
            pads.read_psram_d_pin0().reg_psram_d_hold(),
            pads.read_psram_q_pin0().reg_psram_q_hold(),
            pads.read_psram_wp_pin0().reg_psram_wp_hold(),
            pads.read_psram_hold_pin0().reg_psram_hold_hold(),
            pads.read_psram_dq4_pin0().reg_psram_dq4_hold(),
            pads.read_psram_dq5_pin0().reg_psram_dq5_hold(),
            pads.read_psram_dq6_pin0().reg_psram_dq6_hold(),
            pads.read_psram_dq7_pin0().reg_psram_dq7_hold(),
            pads.read_psram_dqs_0_pin0().reg_psram_dqs_hold(),
            pads.read_psram_ck_pin0().reg_psram_ck_hold(),
            pads.read_psram_cs_pin0().reg_psram_cs_hold(),
        ];
        let mut moved = std::vec![Moved::Strobe(
            pads.read_psram_dqs_0_pin0().reg_psram_dqs_0_xpd()
        )];
        match (held.iter().all(|one| *one), held.iter().any(|one| *one)) {
            (true, _) => moved.push(Moved::Held(true)),
            (_, false) => moved.push(Moved::Held(false)),
            _ => {}
        }
        return moved;
    }
    if write.region == regions::memspi3::REGION {
        return std::vec![Moved::Asleep(asleep)];
    }
    Vec::new()
}

type Window<'a> = On<'a, instances::Memspi2>;

pub(super) fn up<'a>(log: &'a Log, bench: &mut Bench<'a>) -> Mapped<Window<'a>> {
    up_by(log, bench, mmu(log))
}

fn up_by<'a>(
    log: &'a Log,
    bench: &mut Bench<'a>,
    window: PsramMmu<Window<'a>>,
) -> Mapped<Window<'a>> {
    let (devices, cache) = bench.lend();
    let profile = profile(16 * MIB);
    let started = within!(
        log,
        deadline,
        start(devices, window, cache, profile, WAITS, &deadline, lent)
    );
    started.ok().unwrap()
}

fn to_sleep<'a>(
    log: &'a Log,
    bench: &mut Bench<'a>,
    up: Mapped<Window<'a>>,
) -> Result<HalfAsleep<Window<'a>>, NotAsleep<Window<'a>>> {
    let (devices, cache) = bench.lend();
    within!(
        log,
        deadline,
        half_sleep(up, devices, cache, WAITS, &deadline)
    )
}

fn to_wake<'a>(
    log: &'a Log,
    bench: &mut Bench<'a>,
    asleep: HalfAsleep<Window<'a>>,
) -> Result<Mapped<Window<'a>>, StillAsleep<Window<'a>>> {
    let (devices, _) = bench.lend();
    within!(
        log,
        deadline,
        wake(asleep, devices, ANALOG, WAITS, &deadline)
    )
}

/// What moved since `from`, without its times.
pub(super) fn moved(log: &Log, from: usize) -> Vec<Moved> {
    log.answers().moved.borrow()[from..]
        .iter()
        .map(|(one, _)| *one)
        .collect()
}

fn write(address: u8, output: u32) -> Transaction {
    Transaction {
        command: Some(Command::ModeRegisterWrite),
        address: u32::from(address),
        output,
        dummy: Dummy::None,
    }
}

#[test]
fn a_half_sleep_takes_the_clocks_from_a_sleeping_die_and_its_end_gives_them_back_first() {
    let log = journal(REGISTERS, HostIdle::AtFirstRead);
    let mut bench = Bench::new(&log);
    let mut up = up(&log, &mut bench);
    let place = (up.memory().as_ptr().addr(), up.memory().len());
    let registers = log.answers().model.registers();
    let (told, seen, drops) = (
        mode_registers(&log).len(),
        log.answers().moved.borrow().len(),
        synced(&log).len(),
    );

    let asleep = to_sleep(&log, &mut bench, up).ok().unwrap();
    assert_eq!(synced(&log).len(), drops + 1, "the lines are written back");
    assert_eq!(
        moved(&log, seen),
        [
            Moved::Asleep(true),
            Moved::Held(true),
            Moved::OnPll(false),
            Moved::Function(false),
            Moved::Bus(false),
            Moved::Pll(false),
            Moved::PllGate(false),
        ]
    );
    // Constants: the latency 3 and the whole array, the refresh at a half; nothing is read.
    assert_eq!(
        mode_registers(&log)[told..],
        [write(4, 0b0111_1000), write(6, 0xf0)]
    );

    let (seen, told) = (
        log.answers().moved.borrow().len(),
        mode_registers(&log).len(),
    );
    let awake = to_wake(&log, &mut bench, asleep);
    let mut awake = awake.ok().unwrap();
    assert_eq!(
        moved(&log, seen),
        [
            Moved::Bus(true),
            Moved::Pll(true),
            Moved::PllGate(true),
            Moved::OnPll(true),
            Moved::Function(true),
            Moved::Held(false),
            Moved::Asleep(false),
        ],
        "no reset: the controllers keep their words"
    );
    assert_eq!(mode_registers(&log)[told..], [write(4, 0b0110_0000)]);
    let after = log.answers().model.registers();
    assert_eq!((after[0], after[8]), (registers[0], registers[8]));
    assert_eq!(
        (awake.memory().as_ptr().addr(), awake.memory().len()),
        place
    );
}

#[test]
fn a_waking_die_gets_no_command_before_its_time() {
    let log = journal(REGISTERS, HostIdle::AtFirstRead);
    let mut bench = Bench::new(&log);
    let up = up(&log, &mut bench);
    let asleep = to_sleep(&log, &mut bench, up).ok().unwrap();
    let awake = to_wake(&log, &mut bench, asleep);
    assert!(awake.is_ok());
    let writes = log.answers().writes.borrow();
    let at = |offset| {
        let of = |(region, at, _): &&(Region, Offset, u64)| {
            (*region, *at) == (regions::memspi3::REGION, offset)
        };
        writes
            .iter()
            .filter(of)
            .map(|(_, _, at)| *at)
            .collect::<Vec<_>>()
    };
    let woken = log
        .answers()
        .moved
        .borrow()
        .iter()
        .rev()
        .find_map(|(one, at)| (*one == Moved::Asleep(false)).then_some(*at))
        .unwrap();
    let selects = at(offset!(
        oer_ip_espressif_spi1_mem_s_block::registers::misc::OFFSET
    ));
    let let_go = *selects.iter().find(|at| **at > woken).unwrap();
    let command = *at(offset!(
        oer_ip_espressif_spi1_mem_s_block::registers::cmd::OFFSET
    ))
    .last()
    .unwrap();
    assert!((3..=5).contains(&(let_go - woken)), "{}", let_go - woken);
    assert!(command - let_go >= 150, "{}", command - let_go);
}

#[test]
fn a_controller_that_still_runs_keeps_the_psram_awake_with_its_clocks() {
    let log = journal_with(REGISTERS, HostIdle::AtFirstRead, Stuck::Transfers);
    let mut bench = Bench::new(&log);
    let up = up(&log, &mut bench);
    let (told, seen) = (
        mode_registers(&log).len(),
        log.answers().moved.borrow().len(),
    );
    let refused = to_sleep(&log, &mut bench, up);
    let Err(NotAsleep::Awake { mapped, failure }) = refused else {
        panic!("the PSRAM was not told to sleep");
    };
    assert_eq!(
        failure,
        PsramStartFailure::Wait(WaitFailure::TimedOut("psram-transaction"))
    );
    assert_eq!(mode_registers(&log).len(), told);
    assert_eq!(moved(&log, seen), []);
    assert_eq!(mapped.lend().len(), 16 * MIB as usize);
}

#[test]
fn a_port_that_does_not_answer_keeps_the_sleeper_for_another_wake() {
    let timed_out = PsramStartFailure::Wait(WaitFailure::TimedOut("psram-transaction"));
    let log = journal(REGISTERS, HostIdle::AtFirstRead);
    let mut bench = Bench::new(&log);
    let up = up(&log, &mut bench);
    log.answers().port_runs.set(true);
    let Err(NotAsleep::Told { asleep, failure }) = to_sleep(&log, &mut bench, up) else {
        panic!("whether the die sleeps is not known");
    };
    assert_eq!(failure, timed_out);
    let still = to_wake(&log, &mut bench, asleep).err().unwrap();
    assert_eq!(still.failure, timed_out);

    log.answers().port_runs.set(false);
    let up = to_wake(&log, &mut bench, still.asleep).ok().unwrap();
    let asleep = to_sleep(&log, &mut bench, up).ok().unwrap();
    assert!(log.answers().model.is_asleep());

    log.answers().port_runs.set(true);
    let still = to_wake(&log, &mut bench, asleep).err().unwrap();
    assert!(log.answers().model.is_asleep());
    log.answers().port_runs.set(false);
    assert!(to_wake(&log, &mut bench, still.asleep).is_ok());
    assert!(!log.answers().model.is_asleep());
}

#[test]
fn a_psram_taken_down_comes_up_again_as_it_did_first() {
    let log = journal(REGISTERS, HostIdle::AtFirstRead);
    let mut bench = Bench::new(&log);
    let places = |from: usize| -> Vec<_> {
        log.accesses()[from..]
            .iter()
            .filter(|access| access.direction == Direction::Write)
            .map(Access::place)
            .collect()
    };
    let first = up(&log, &mut bench);
    let wrote = places(0);
    let registers = log.answers().model.registers();

    let (seen, from) = (log.answers().moved.borrow().len(), log.accesses().len());
    let (devices, cache) = bench.lend();
    let down = within!(
        &log,
        deadline,
        take_down(first, devices, cache, WAITS, &deadline)
    );
    let mut down = down.ok().unwrap();
    let entries = places(from)
        .into_iter()
        .filter(|place| *place == Place::at(regions::memspi2::REGION, CONTENT))
        .count();
    assert_eq!(entries, ENTRIES, "the window maps nothing");
    down.cut_supply(&mut bench.power);
    assert_eq!(
        moved(&log, seen),
        [
            Moved::Strobe(false),
            Moved::OnPll(false),
            Moved::Reset(true),
            Moved::Reset(false),
            Moved::Function(false),
            Moved::Bus(false),
            Moved::Pll(false),
            Moved::PllGate(false),
            Moved::Supply(false),
        ],
        "the pads first; the supply last, for it is the PLL's too"
    );
    let pads = IomuxMspiPsramPins::new(Block::hooked_at(&log, instances::IomuxMspiPin));
    let clock = pads.read_psram_ck_pin0();
    assert_eq!(
        (
            clock.reg_psram_ck_drv().get(),
            clock.reg_psram_ck_dlc().get()
        ),
        (4, 0),
        "as the reset leaves it"
    );

    let from = log.accesses().len();
    let second = up_by(&log, &mut bench, down.into_mmu());
    assert_eq!(second.read_point(), {
        let log = journal(REGISTERS, HostIdle::AtFirstRead);
        run(&log, profile(16 * MIB)).taken.unwrap()
    });
    assert_eq!(places(from), wrote);
    assert_eq!(log.answers().model.registers(), registers);
}
