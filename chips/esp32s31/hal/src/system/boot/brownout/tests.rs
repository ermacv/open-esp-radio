//! The brownout's threshold on the journal of register accesses: written
//! through the boot's bus lent on (`AnalogBusOn`), over the analog
//! master's model; its outcome, its bound and its fault, and the master's
//! clock around it.

use oer_chips_esp32s31_ip_i2c_ana_mst::{AnalogBus as BusDevice, Fault};
use oer_chips_esp32s31_pac::{
    analog_i2c::{Address, Host},
    dictionaries::ClockGate,
    i2c_ana_mst::{I2cAnaMst, dictionaries::ReadWrite},
    i2c_ana_mst_mem::PhyI2cCommandRam,
    lp_ana::LpAnaBrownout,
    modem_lpcon::ModemLpconChipClocks,
    modem_syscon::{ModemSysconClockReset, clk_conf::ClkI2cMstSel160m},
};
use oer_chips_esp32s31_testing_models::{
    analog_bus::{AnalogAsWritten, AnalogMaster, Command, HostScript, OnTheBus, bus_view},
    host_idle::HostIdle,
};
use oer_chips_family_boot::{
    analog::{AnalogBus as _, FieldBus},
    drivers::brownout,
    wait::{BootDeadline, BootWait, WaitFailure},
};
use oer_portable_bounded::bits::U32;
use oer_portable_clock::Clock;
use oer_portable_mmio::Block;
use oer_portable_settle::SettleCounter;
use oer_portable_time::{Duration, Instant};
use oer_portable_time_virtual::VirtualCounter;
use oer_tools_test_journal::{Entry, JournalLog, Unmarked};
use std::vec::Vec;

use super::{BROWNOUT_THRESHOLD, BrownoutLevel};
use crate::system::boot::{AnalogBus, AnalogFault, AnalogMasterClock};
use oer_chips_esp32s31_testing_models::regions;

/// The byte an analog read is answered with before any write.
const ANSWERED: u8 = 0b1010_0101;

/// The bootstrap profile's threshold level.
const LEVEL: BrownoutLevel = match BROWNOUT_THRESHOLD.place(7) {
    Some(value) => value,
    None => panic!("the level fits the threshold field"),
};

/// The bootstrap profile's threshold wait.
const BOD_THRESHOLD: BootWait = match BootWait::new("bod-threshold", Duration::from_millis(1)) {
    Ok(wait) => wait,
    Err(_) => panic!("nonzero threshold bound"),
};

/// The boot's clock over a run's time: each reading one microsecond on.
struct Ticking<'t>(&'t VirtualCounter);

impl Clock for Ticking<'_> {
    fn now(&self) -> Instant {
        Instant::from_micros(u64::from(self.0.sample()))
    }
}

type Log = JournalLog<AnalogMaster<AnalogAsWritten>, Unmarked>;

/// The master's model: its hosts idle as `idle` says, every register read
/// as written, [`ANSWERED`] before.
fn answers(idle: HostIdle) -> AnalogMaster<AnalogAsWritten> {
    AnalogMaster::new(HostScript::Idle(idle), AnalogAsWritten::new(ANSWERED))
}

/// The threshold's write through the boot's bus lent on, each wait a poll
/// of the threshold's wait, the bus, its memory and its clock's two words
/// on `log`.
fn threshold(log: &mut Log) -> Result<(), AnalogFault> {
    let master = log.block(regions::i2c_ana_mst::REGION, 0);
    let memory = log.block(regions::i2c_ana_mst_mem::REGION, 0);
    let lpcon = log.block(regions::modem_lpcon::REGION, 0);
    let syscon = log.block(regions::modem_syscon::REGION, 0);
    let log = &*log;
    let (Ok(master), Ok(memory), Ok(lpcon), Ok(syscon)) = (
        Block::hooked(log, master),
        Block::hooked(log, memory),
        Block::hooked(log, lpcon),
        Block::hooked(log, syscon),
    ) else {
        panic!("the memories hold their blocks");
    };
    let mut bus = AnalogBus::new(
        BusDevice::new(I2cAnaMst::new(master), PhyI2cCommandRam::new(memory)),
        AnalogMasterClock::new(
            ModemLpconChipClocks::new(lpcon),
            ModemSysconClockReset::new(syscon),
        ),
    );
    let clock = Ticking(log.time());
    let deadline = BootDeadline::start(&clock, crate::system::boot::BOOT_BUDGET);
    bus.on().write_field(LEVEL, deadline.bounded(BOD_THRESHOLD))
}

/// The bus's commands of `log`, in order.
fn commands(log: &Log) -> Vec<Command> {
    bus_view(&log.entries())
        .into_iter()
        .filter_map(|(_, entry)| match entry {
            Entry::Access(_) | Entry::Mark(OnTheBus::Mark(_)) => None,
            Entry::Mark(OnTheBus::Command(command)) => Some(command),
        })
        .collect()
}

#[test]
fn the_boot_threshold_ends_for_a_host_that_idles_and_faults_for_one_that_never_does() {
    for idle in [
        HostIdle::AtFirstRead,
        HostIdle::After(Duration::from_micros(5)),
        HostIdle::Never,
    ] {
        let mut log = JournalLog::new(answers(idle));
        let written = threshold(&mut log);
        match idle {
            HostIdle::Never => assert_eq!(
                written,
                Err(AnalogFault(Fault {
                    address: LEVEL.address().address(),
                    exhausted: WaitFailure::TimedOut("bod-threshold"),
                }))
            ),
            _ => assert_eq!(written, Ok(()), "{idle:?}"),
        }
    }
}

#[test]
fn the_boot_threshold_writes_the_level_over_the_byte_it_read_on_host_one() {
    // The level 7 in bits 2..0 of ULP_BOD's register 5: the byte read,
    // 0b1010_0101, written back as 0b1010_0111, both on ULP_BOD's host.
    let byte = Address::new(0x61, 5);
    let mut log = JournalLog::new(answers(HostIdle::AtFirstRead));
    assert_eq!(threshold(&mut log), Ok(()));
    assert_eq!(
        commands(&log),
        [
            Command {
                host: Host::Host1,
                direction: ReadWrite::Read,
                address: byte,
                byte: ANSWERED,
            },
            Command {
                host: Host::Host1,
                direction: ReadWrite::Write,
                address: byte,
                byte: 0b1010_0111,
            },
        ]
    );
    assert_eq!(log.answers().space().byte(byte), Some(0b1010_0111));
}

#[test]
fn the_master_s_clock_runs_for_the_threshold_s_write_alone() {
    // The gate opened and the source selected before the bus's first
    // access; both written back after its last.
    let mut log = JournalLog::new(answers(HostIdle::AtFirstRead));
    assert_eq!(threshold(&mut log), Ok(()));
    let accesses = log.accesses();
    let is_bus = |region| region == regions::i2c_ana_mst::REGION;
    let first_bus = accesses.iter().position(|access| is_bus(access.region));
    let last_bus = accesses.iter().rposition(|access| is_bus(access.region));
    let clock_writes: Vec<usize> = accesses
        .iter()
        .enumerate()
        .filter(|(_, access)| {
            !is_bus(access.region) && access.direction == oer_tools_test_journal::Direction::Write
        })
        .map(|(at, _)| at)
        .collect();
    let (Some(first_bus), Some(last_bus)) = (first_bus, last_bus) else {
        panic!("the threshold reached the bus");
    };
    assert_eq!(clock_writes.len(), 4, "two on, two off");
    assert!(clock_writes[..2].iter().all(|&at| at < first_bus));
    assert!(clock_writes[2..].iter().all(|&at| at > last_bus));
    let memory = |region| {
        log.memories()
            .into_iter()
            .find_map(|(found, words)| (found == region).then_some(words))
            .expect("the run placed the block")
    };
    let mut lpcon = memory(regions::modem_lpcon::REGION);
    let mut syscon = memory(regions::modem_syscon::REGION);
    let gate = ModemLpconChipClocks::host(&mut lpcon).expect("memory holds the word");
    let select = ModemSysconClockReset::host(&mut syscon).expect("memory holds the word");
    assert_eq!(
        (
            gate.read_clk_conf().clk_i2c_mst_en(),
            select.read_clk_conf().clk_i2c_mst_sel_160m()
        ),
        (ClockGate::Disabled, ClkI2cMstSel160m::Default)
    );
}

#[test]
fn the_policy_ends_at_the_event_s_enable_and_reads_nothing_back() {
    // The vendor's `brownout_hal_config` only writes: after mode 0's series
    // and the threshold, the last access to the detector is the enable's
    // write, and nothing of its words is read after it.
    let mut log = JournalLog::new(answers(HostIdle::AtFirstRead));
    let detector = log.block(regions::lp_ana_peri::REGION, 0);
    let master = log.block(regions::i2c_ana_mst::REGION, 0);
    let memory = log.block(regions::i2c_ana_mst_mem::REGION, 0);
    let lpcon = log.block(regions::modem_lpcon::REGION, 0);
    let syscon = log.block(regions::modem_syscon::REGION, 0);
    {
        let log = &log;
        let (Ok(detector), Ok(master), Ok(memory), Ok(lpcon), Ok(syscon)) = (
            Block::hooked(log, detector),
            Block::hooked(log, master),
            Block::hooked(log, memory),
            Block::hooked(log, lpcon),
            Block::hooked(log, syscon),
        ) else {
            panic!("the memories hold their blocks");
        };
        let mut registers = super::BrownoutRegisters(LpAnaBrownout::new(detector));
        let mut bus = AnalogBus::new(
            BusDevice::new(I2cAnaMst::new(master), PhyI2cCommandRam::new(memory)),
            AnalogMasterClock::new(
                ModemLpconChipClocks::new(lpcon),
                ModemSysconClockReset::new(syscon),
            ),
        );
        let profile = brownout::Profile {
            settings: brownout::Settings {
                interrupt_wait: U32::constant::<2>(),
                reset_wait: U32::constant::<0x3ff>(),
                close_flash: true,
                power_down_rf: true,
                reset_enabled: true,
                system_reset: true,
            },
            threshold: LEVEL,
            threshold_wait: BOD_THRESHOLD,
        };
        let clock = Ticking(log.time());
        let deadline = BootDeadline::start(&clock, crate::system::boot::BOOT_BUDGET);
        assert_eq!(
            brownout::apply(&mut registers, &mut bus.on(), &profile, &deadline),
            Ok(())
        );
    }
    let accesses = log.accesses();
    let is_detector = |region| region == regions::lp_ana_peri::REGION;
    let last_bus = accesses
        .iter()
        .rposition(|access| access.region == regions::i2c_ana_mst::REGION);
    let last = accesses
        .iter()
        .rposition(|access| is_detector(access.region));
    let (Some(last_bus), Some(last)) = (last_bus, last) else {
        panic!("the policy reached the detector and the bus");
    };
    assert!(last > last_bus, "the enable follows the threshold");
    assert_eq!(
        accesses[last].direction,
        oer_tools_test_journal::Direction::Write
    );
    let mut words = log
        .memories()
        .into_iter()
        .find_map(|(found, words)| is_detector(found).then_some(words))
        .expect("the run placed the detector");
    let detector = LpAnaBrownout::host(&mut words).expect("memory holds the words");
    assert!(detector.read_bod_mode0_cntl().bod_mode0_intr_ena());
}
