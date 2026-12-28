//! The bus's operations on the journal of register accesses, over the
//! analog master's model: each atom against the PAC's accessors with
//! literal values on a second journal, each transaction against its atoms
//! with literal arguments, each read's value against the PAC's getter of
//! its field; the transactions' outcomes, bounds and exhaustion. The boot's
//! wait and threshold are `system/boot/brownout/tests.rs`'s.

use core::cell::Cell;

use oer_portable_bus_byte_registers::ByteField;
use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{
    Answers, Direction, Entry, JournalBlock, JournalLog, Unmarked, compare_runs,
};
use oer_portable_time_contracts_settle::{
    Settle, SettleCounter, SettleLimit, Unsettled, Wait as _,
};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::Index;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::analog_i2c::txrf::byte_0a_opaque::PhySetRateClass;
use oer_soc_espressif_esp32s31_pac::{
    analog_i2c::{self, Address, Host, Request, Route},
    i2c_ana_mst::{I2cAnaMst, ana_conf0::BbpllCalMode, dictionaries::ReadWrite},
    i2c_ana_mst_mem::PhyI2cCommandRam,
};

use oer_portable_machine_model::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_testing_models::{
    analog_bus::{
        AnalogAsWritten, AnalogMaster, AnalogSpace, Command, HostScript, OnTheBus, bus_view,
        command_of,
    },
    counter::Jumping,
    regions,
};

use super::{
    Fault, Master, ParallelPair, configure_clock_selection, configure_host_map,
    configure_master_registers, data, is_busy, load_command_memory, publish_command,
    publish_read_mask, pulse_master_reset, read_byte, read_field, routed, routed_field,
    select_parallel_host_map, set_bbpll_calibration, write_byte, write_field, write_parallel_pairs,
};

/// The byte an analog read is answered with.
pub(crate) const ANSWERED: u8 = 0b1010_0101;

/// The answers of the direct tests: idle at the first read, at a later
/// read, and never.
pub(crate) const IDLE: [HostIdle; 3] = [
    HostIdle::AtFirstRead,
    HostIdle::After(Duration::from_micros(5)),
    HostIdle::Never,
];

/// The master's model: its hosts idle as `idle` says, every register read
/// as written, [`ANSWERED`] before.
pub(crate) fn answers(idle: HostIdle) -> AnalogMaster<AnalogAsWritten> {
    scripted(HostScript::Idle(idle))
}

/// The master's model: its hosts as `script` says, every register read as
/// written, [`ANSWERED`] before.
fn scripted(script: HostScript) -> AnalogMaster<AnalogAsWritten> {
    AnalogMaster::new(script, AnalogAsWritten::new(ANSWERED))
}

pub(crate) fn master<'l, A: Answers, M: Copy>(
    log: &'l JournalLog<A, M>,
    memory: JournalBlock,
) -> I2cAnaMst<Hooked<'l, JournalLog<A, M>>> {
    I2cAnaMst::new(Block::hooked(log, memory).expect("the memory holds the master's words"))
}

/// The master's memory on `log`.
pub(crate) fn memory<A: Answers, M: Copy>(log: &mut JournalLog<A, M>) -> JournalBlock {
    log.block(regions::i2c_ana_mst::REGION, 0)
}

/// The observation settle on the journal's time.
fn settle<K: SettleCounter>(counter: &K) -> Settle<'_, K> {
    const LIMIT: SettleLimit = match SettleLimit::new(Duration::from_micros(20)) {
        Some(limit) => limit,
        None => panic!("the observation settle limit is within the settle bound"),
    };
    Settle::new(LIMIT, counter)
}

/// A field of the analog space, on its routed byte: TXRF (block 0x6b),
/// register 0x0a, bits 5..3, on host 1; its values are the rate classes.
const FIELD: ByteField<Request, PhySetRateClass> =
    match routed_field(analog_i2c::txrf::byte_0a_opaque::PHY_SET_RATE_CLASS) {
        Some(field) => field,
        None => panic!("a host serves the TXRF block"),
    };

/// BBTOP (block 0x67), register 2, on host 1.
const BYTE: Request = match routed(analog_i2c::bbtop::rf_close_control::ADDRESS) {
    Some(byte) => byte,
    None => panic!("a host serves the BBTOP block"),
};

/// SARADC (block 0x69), register 4, on host 0.
const HOST_0_BYTE: Request = match routed(
    analog_i2c::saradc::adc_sar2_initial_code_high_addr::ADC_SAR2_INITIAL_CODE_HIGH_ADDR.address(),
) {
    Some(byte) => byte,
    None => panic!("a host serves the SARADC block"),
};

/// BBTOP's route, written out: host 1, the selection 4.
/// SOURCE: ROM_REV0_PHY_I2C (the normal profile's block table).
const BBTOP_ROUTE: Route = Route {
    request_code: 0x67,
    command_code: 0x67,
    host: Host::Host1,
    read_select: 4,
    read_mask_bits: 24,
};

/// TXRF's route, written out: host 1, the selection 8.
const TXRF_ROUTE: Route = Route {
    request_code: 0x6b,
    command_code: 0x6b,
    host: Host::Host1,
    read_select: 8,
    read_mask_bits: 24,
};

/// SARADC's route, written out: host 0, the selection 0x800.
const SARADC_ROUTE: Route = Route {
    request_code: 0x69,
    command_code: 0x69,
    host: Host::Host0,
    read_select: 0x800,
    read_mask_bits: 24,
};

type Logged<'a, A> = I2cAnaMst<Hooked<'a, JournalLog<A, Unmarked>>>;

/// `operation` and `expected`, each on a master of its own over a fresh
/// model of `make`, make the same accesses in the same order and return
/// the same value.
fn same<A: Answers, T: PartialEq + core::fmt::Debug>(
    make: impl Fn() -> A,
    operation: impl FnOnce(&mut Logged<'_, A>, &JournalLog<A>) -> T,
    expected: impl FnOnce(&mut Logged<'_, A>, &JournalLog<A>) -> T,
) -> T {
    let (one, other) = (Cell::new(None), Cell::new(None));
    let difference = compare_runs(
        make,
        |log| {
            let memory = memory(log);
            let log = &*log;
            one.set(Some(operation(&mut master(log, memory), log)));
        },
        |log| {
            let memory = memory(log);
            let log = &*log;
            other.set(Some(expected(&mut master(log, memory), log)));
        },
    );
    assert_eq!(difference, None);
    let (one, other) = (one.into_inner(), other.into_inner());
    assert_eq!(one, other);
    one.expect("the operation ran")
}

// ---------------------------------------------------------------------------
// The atoms, each against the PAC's accessors with literal values.

#[test]
fn the_host_map_selects_host_0_for_bbpll_saradc_and_dig_reg() {
    same(
        || answers(HostIdle::AtFirstRead),
        |master, _| {
            configure_host_map(master);
        },
        |master, _| {
            master.modify_ana_conf2(|w| {
                w.clear_bbtop_mst0_select()
                    .clear_txrf_mst0_select()
                    .clear_sdm_mst0_select()
                    .clear_rfpll_mst0_select()
                    .clear_bias_mst0_select()
                    .set_bbpll_mst0_select()
                    .clear_ulp_bod_mst0_select()
                    .set_bits_11_12_opaque(U32::constant::<3>())
                    .set_saradc_mst0_select()
                    .set_bits_14_16_opaque(U32::constant::<7>())
                    .set_dig_reg_mst0_select();
            });
        },
    );
}

#[test]
fn the_parallel_host_map_selects_host_0_for_txrf_and_rfpll() {
    same(
        || answers(HostIdle::AtFirstRead),
        |master, _| {
            select_parallel_host_map(master);
        },
        |master, _| {
            master.modify_ana_conf2(|w| {
                w.clear_bbtop_mst0_select()
                    .set_txrf_mst0_select()
                    .clear_sdm_mst0_select()
                    .set_rfpll_mst0_select()
                    .clear_bias_mst0_select()
                    .clear_bbpll_mst0_select()
                    .clear_ulp_bod_mst0_select()
                    .set_bits_11_12_opaque(U32::constant::<0>())
                    .clear_saradc_mst0_select()
                    .set_bits_14_16_opaque(U32::constant::<0>())
                    .clear_dig_reg_mst0_select();
            });
        },
    );
}

#[test]
fn the_read_mask_is_the_route_s_selection_complemented() {
    for (route, octets) in [
        (BBTOP_ROUTE, [0xfb, 0xff, 0xff]),
        (TXRF_ROUTE, [0xf7, 0xff, 0xff]),
        (SARADC_ROUTE, [0xff, 0xf7, 0xff]),
    ] {
        same(
            || answers(HostIdle::AtFirstRead),
            |master, _| publish_read_mask(master, route),
            |master, _| master.publish_phy_i2c_read_mask(U32::from_le_bytes(octets)),
        );
    }
}

#[test]
fn a_command_is_one_write_of_its_host_s_control_word() {
    for direction in [ReadWrite::Read, ReadWrite::Write] {
        same(
            || answers(HostIdle::AtFirstRead),
            |master, _| {
                publish_command(master, Host::Host0, Address::new(0x69, 4), 0x5a, direction)
            },
            |master, _| {
                master.write_i2c0_ctrl(|w| {
                    w.set_slave_addr(0x69)
                        .set_slave_reg_addr(4)
                        .set_data(0x5a)
                        .set_read_write(direction)
                        .set_start_or_reset();
                });
            },
        );
        same(
            || answers(HostIdle::AtFirstRead),
            |master, _| {
                publish_command(master, Host::Host1, Address::new(0x67, 2), 0xa5, direction)
            },
            |master, _| {
                master.write_i2c1_ctrl(|w| {
                    w.set_slave_addr(0x67)
                        .set_slave_reg_addr(2)
                        .set_data(0xa5)
                        .set_read_write(direction)
                        .set_start_or_reset();
                });
            },
        );
    }
}

#[test]
fn a_master_reset_is_its_host_s_start_bit_alone() {
    same(
        || answers(HostIdle::AtFirstRead),
        |master, _| pulse_master_reset(master, Host::Host0),
        |master, _| {
            master.write_i2c0_ctrl(|w| {
                w.set_start_or_reset();
            });
        },
    );
    same(
        || answers(HostIdle::AtFirstRead),
        |master, _| pulse_master_reset(master, Host::Host1),
        |master, _| {
            master.write_i2c1_ctrl(|w| {
                w.set_start_or_reset();
            });
        },
    );
}

#[test]
fn the_clock_selection_is_six_writes_guard_then_pulse_of_each_host() {
    same(
        || answers(HostIdle::AtFirstRead),
        |master, _| {
            configure_clock_selection(master);
        },
        |master, _| {
            master.modify_i2c0_ctrl1(|w| {
                w.set_i2c0_sda_side_guard(U32::constant::<2>());
            });
            master.modify_i2c0_ctrl1(|w| {
                w.set_i2c0_scl_pulse_dur(U32::constant::<4>());
            });
            master.modify_i2c1_ctrl1(|w| {
                w.set_i2c1_sda_side_guard(U32::constant::<2>());
            });
            master.modify_i2c1_ctrl1(|w| {
                w.set_i2c1_scl_pulse_dur(U32::constant::<4>());
            });
            master.modify_hw_i2c_ctrl(|w| {
                w.set_hw_i2c_sda_side_guard(U32::constant::<2>());
            });
            master.modify_hw_i2c_ctrl(|w| {
                w.set_hw_i2c_scl_pulse_dur(U32::constant::<4>());
            });
        },
    );
}

#[test]
fn the_master_registers_are_mode_two_then_the_enable() {
    same(
        || answers(HostIdle::AtFirstRead),
        |master, _| {
            configure_master_registers(master);
        },
        |master, _| {
            master.modify_ana_conf0(|w| {
                w.set_phy_register_mode(U32::constant::<2>());
            });
            master.modify_ana_conf0(|w| {
                w.set_phy_register_enable();
            });
        },
    );
}

#[test]
fn the_bbpll_calibration_writes_its_mode() {
    // The field's codes: 1 for the disabled mode, 2 for the enabled.
    for (mode, code) in [
        (BbpllCalMode::Disabled, U32::constant::<1>()),
        (BbpllCalMode::Enabled, U32::constant::<2>()),
    ] {
        same(
            || answers(HostIdle::AtFirstRead),
            |master, _| set_bbpll_calibration(master, mode),
            |master, _| {
                master.modify_ana_conf0(|w| {
                    w.set_bbpll_cal_mode(code);
                });
            },
        );
    }
}

#[test]
fn a_busy_sample_is_one_read_of_the_host_s_busy_bit() {
    for (idle, busy) in [(HostIdle::AtFirstRead, false), (HostIdle::Never, true)] {
        let found = same(
            || answers(idle),
            |master, _| (is_busy(master, Host::Host0), is_busy(master, Host::Host1)),
            |master, _| {
                (
                    master.read_i2c0_ctrl().i2c0_busy(),
                    master.read_i2c1_ctrl().i2c1_busy(),
                )
            },
        );
        assert_eq!(found, (busy, busy), "{idle:?}");
    }
}

/// A script of each host's own: host 1 busy while host 0 is idle, and the
/// reverse.
#[test]
fn each_host_reads_busy_as_its_own_script_says() {
    for (scripts, busy) in [
        ([HostIdle::AtFirstRead, HostIdle::Never], (false, true)),
        ([HostIdle::Never, HostIdle::AtFirstRead], (true, false)),
    ] {
        let found = same(
            || scripted(HostScript::PerHost(scripts)),
            |master, _| (is_busy(master, Host::Host0), is_busy(master, Host::Host1)),
            |master, _| {
                (
                    master.read_i2c0_ctrl().i2c0_busy(),
                    master.read_i2c1_ctrl().i2c1_busy(),
                )
            },
        );
        assert_eq!(found, busy, "{scripts:?}");
    }
}

#[test]
fn the_data_is_one_read_of_the_host_s_data_field() {
    // A read command published on each host, then its data: the register's
    // byte the model gives, through the host's own data field.
    let read = |master: &mut Logged<'_, AnalogMaster<_>>| {
        master.write_i2c0_ctrl(|w| {
            w.set_slave_addr(0x69)
                .set_slave_reg_addr(4)
                .set_read_write(ReadWrite::Read);
        });
        master.write_i2c1_ctrl(|w| {
            w.set_slave_addr(0x67)
                .set_slave_reg_addr(2)
                .set_read_write(ReadWrite::Read);
        });
    };
    /// SARADC's register 4 reads 0x3c, BBTOP's register 2 0xc3.
    struct TwoRegisters;
    impl AnalogSpace for TwoRegisters {
        fn written(&self, _: Address, _: u8, _: oer_portable_machine_model::RunInstant) {}
        fn answer(&self, address: Address, _: oer_portable_machine_model::RunInstant) -> u8 {
            match (address.block(), address.index()) {
                (0x69, 4) => 0x3c,
                (0x67, 2) => 0xc3,
                _ => 0,
            }
        }
    }
    let make = || AnalogMaster::new(HostScript::Idle(HostIdle::AtFirstRead), TwoRegisters);
    let found = same(
        make,
        |master, _| {
            read(master);
            (data(master, Host::Host0), data(master, Host::Host1))
        },
        |master, _| {
            read(master);
            (
                master.read_i2c0_ctrl().data(),
                master.read_i2c1_ctrl().data(),
            )
        },
    );
    assert_eq!(found, (0x3c, 0xc3));
}

#[test]
fn the_command_memory_holds_each_slot_s_entry_in_slot_order() {
    let entry = |slot: Index<45>| {
        let slot = u8::try_from(slot.get()).expect("45 slots");
        (Address::new(0x60 | (slot & 0xf), slot), !slot)
    };
    let difference = compare_runs(
        || answers(HostIdle::AtFirstRead),
        |log| load_command_memory(&mut command_memory(log), entry),
        |log| {
            let mut ram = command_memory(log);
            for slot in 0..45u8 {
                let index = Index::new(usize::from(slot)).expect("45 slots");
                ram.write_command_memory(index, |w| {
                    w.set_block(0x60 | (slot & 0xf))
                        .set_register(slot)
                        .set_data(!slot);
                });
            }
        },
    );
    assert_eq!(difference, None);
}

/// The command memory over `log`.
fn command_memory<A: Answers>(
    log: &mut JournalLog<A, Unmarked>,
) -> PhyI2cCommandRam<Hooked<'_, JournalLog<A, Unmarked>>> {
    let memory = log.block(regions::i2c_ana_mst_mem::REGION, 0);
    PhyI2cCommandRam::new(Block::hooked(log, memory).expect("the memory holds the slots"))
}

// ---------------------------------------------------------------------------
// The transactions, each against its atoms with literal arguments.

/// A wait for a host idle at once, on the journal's time: the poll within the
/// observation settle's 20 us and its one sample.
fn idle<S: AnalogSpace>(
    master: &Logged<'_, AnalogMaster<S>>,
    counter: &JournalLog<AnalogMaster<S>>,
    host: Host,
) {
    assert_eq!(
        settle(counter).until_idle(|| !is_busy(master, host)),
        Ok(())
    );
}

/// The atoms of one command on a host idle at once: the wait before the
/// start, `publish`, the wait for its completion.
fn command<S: AnalogSpace>(
    master: &mut Logged<'_, AnalogMaster<S>>,
    counter: &JournalLog<AnalogMaster<S>>,
    host: Host,
    publish: impl FnOnce(&mut Logged<'_, AnalogMaster<S>>),
) {
    idle(master, counter, host);
    publish(master);
    idle(master, counter, host);
}

#[test]
fn a_byte_read_is_the_map_the_mask_the_command_and_the_data() {
    // ROM `phy_chip_i2c_readReg_org` and its wrapper: the host map, the read
    // mask, the read command, its completion, the data; no sample before.
    let read = same(
        || answers(HostIdle::AtFirstRead),
        |master, counter| read_byte(Master::new(master), BYTE, settle(counter)),
        |master, counter| {
            configure_host_map(master);
            publish_read_mask(master, BBTOP_ROUTE);
            publish_command(
                master,
                Host::Host1,
                Address::new(0x67, 2),
                0,
                ReadWrite::Read,
            );
            idle(master, counter, Host::Host1);
            Ok(master.read_i2c1_ctrl().data())
        },
    );
    assert_eq!(read, Ok(ANSWERED));
}

#[test]
fn a_byte_write_is_the_map_and_the_command() {
    // `phy_chip_i2c_writeReg`: the host map (its wrapper's
    // `phy_get_i2c_hostid_new`), then the ROM leaf: the host's sample
    // before, the write command, the sample after; the read mask is kept.
    let written = same(
        || answers(HostIdle::AtFirstRead),
        |master, counter| write_byte(Master::new(master), HOST_0_BYTE, 0x5a, settle(counter)),
        |master, counter| {
            configure_host_map(master);
            command(master, counter, Host::Host0, |master| {
                publish_command(
                    master,
                    Host::Host0,
                    Address::new(0x69, 4),
                    0x5a,
                    ReadWrite::Write,
                );
            });
            Ok(())
        },
    );
    assert_eq!(written, Ok(()));
}

#[test]
fn a_field_read_extracts_its_bits_from_the_byte() {
    let read = same(
        || answers(HostIdle::AtFirstRead),
        |master, counter| read_field(Master::new(master), FIELD, settle(counter)),
        |master, counter| {
            configure_host_map(master);
            publish_read_mask(master, TXRF_ROUTE);
            publish_command(
                master,
                Host::Host1,
                Address::new(0x6b, 0x0a),
                0,
                ReadWrite::Read,
            );
            idle(master, counter, Host::Host1);
            // The byte by the host's data getter; its bits 5..3 are 0b100.
            assert_eq!(master.read_i2c1_ctrl().data(), 0b1010_0101);
            Ok(0b100)
        },
    );
    assert_eq!(read, Ok(0b100));
}

#[test]
fn a_field_write_reads_the_byte_and_writes_it_back_with_the_field_replaced() {
    // ROM `phy_i2c_writeReg_Mask`: the byte read, then written with bits
    // 5..3 set to 1 and every other lane kept: 0b1010_0101 → 0b1000_1101.
    let written = same(
        || answers(HostIdle::AtFirstRead),
        |master, counter| {
            write_field(
                Master::new(master),
                FIELD.place(PhySetRateClass::ArgumentAtLeast8.code()),
                settle(counter),
            )
        },
        |master, counter| {
            configure_host_map(master);
            publish_read_mask(master, TXRF_ROUTE);
            publish_command(
                master,
                Host::Host1,
                Address::new(0x6b, 0x0a),
                0,
                ReadWrite::Read,
            );
            idle(master, counter, Host::Host1);
            let _ = master.read_i2c1_ctrl().data();
            configure_host_map(master);
            command(master, counter, Host::Host1, |master| {
                publish_command(
                    master,
                    Host::Host1,
                    Address::new(0x6b, 0x0a),
                    0b1000_1101,
                    ReadWrite::Write,
                );
            });
            Ok(())
        },
    );
    assert_eq!(written, Ok(()));
}

// ---------------------------------------------------------------------------
// The waits, on the model.

#[test]
fn a_byte_read_answers_the_byte_or_its_fault() {
    for idle in IDLE {
        let mut log = JournalLog::new(answers(idle));
        let memory = memory(&mut log);
        let log = &log;
        let mut master = master(log, memory);
        let counter = log;
        let read = read_byte(Master::new(&mut master), BYTE, settle(counter));
        match idle {
            HostIdle::Never => assert_eq!(
                read,
                Err(Fault {
                    address: BYTE.address(),
                    exhausted: Unsettled
                })
            ),
            _ => assert_eq!(read, Ok(ANSWERED)),
        }
    }
}

#[test]
fn a_host_never_idle_ends_a_byte_write_at_its_start_within_its_wait() {
    let mut log = JournalLog::new(answers(HostIdle::Never));
    let memory = memory(&mut log);
    let log = &log;
    let mut master = master(log, memory);
    let counter = log;
    let written = write_byte(Master::new(&mut master), BYTE, ANSWERED, settle(counter));
    assert_eq!(written.map_err(|fault| fault.exhausted), Err(Unsettled));
    // Nothing was published: the host map's read and write, then every
    // access a busy sample, one an attempt, the settle's twenty and the one
    // after the limit was seen.
    let model = log.answers();
    assert_eq!(model.commands(), 0);
    assert_eq!(model.busy_at_last_read(), Some(true));
    assert_eq!(log.accesses().len(), 2 + 20);
}

#[test]
fn a_byte_read_publishes_at_once_and_waits_only_for_its_completion() {
    // ROM `phy_chip_i2c_readReg_org`: the command is published with no
    // sample before it; a host never idle runs the read's one wait out
    // after the start (the write, by its ROM leaf, waits before it).
    let mut log = JournalLog::new(answers(HostIdle::Never));
    let memory = memory(&mut log);
    let log = &log;
    let mut master = master(log, memory);
    let counter = log;
    let read = read_byte(Master::new(&mut master), BYTE, settle(counter));
    assert_eq!(read.map_err(|fault| fault.exhausted), Err(Unsettled));
    let model = log.answers();
    assert_eq!(model.commands(), 1, "the read's command was published");
    assert_eq!(model.busy_at_last_read(), Some(true));
}

#[test]
fn a_field_read_extracts_its_field_from_the_byte_after_a_busy_host() {
    let mut log = JournalLog::new(answers(HostIdle::After(Duration::from_micros(3))));
    let memory = memory(&mut log);
    let log = &log;
    let mut master = master(log, memory);
    let counter = log;
    let read = read_field(Master::new(&mut master), FIELD, settle(counter));
    assert_eq!(read, Ok(FIELD.extract(ANSWERED)));
}

/// A field write over hosts as `script` says, each wait a 20 µs settle: its
/// outcome, and the model after it.
fn written(script: HostScript) -> (Result<(), Fault<Unsettled>>, Log) {
    let mut log = JournalLog::new(scripted(script));
    let memory = memory(&mut log);
    let written = {
        let log = &log;
        let mut master = master(log, memory);
        write_field(
            Master::new(&mut master),
            FIELD.place(PhySetRateClass::ArgumentAtLeast8.code()),
            settle(log),
        )
    };
    (written, log)
}

#[test]
fn a_field_write_gives_each_command_its_own_waits() {
    // Busy for 17 µs after each command: fifteen observations a command,
    // thirty in all, more than one 20 µs settle holds, and each command
    // within its own wait.
    let (written, log) = written(HostScript::Idle(HostIdle::AfterEachCommand(
        Duration::from_micros(17),
    )));
    assert_eq!(written, Ok(()));
    let model = log.answers();
    assert_eq!(model.commands(), 2);
    // The read of the byte, then its write with the field replaced.
    let address = FIELD.address().address();
    let byte = FIELD
        .place(PhySetRateClass::ArgumentAtLeast8.code())
        .apply(ANSWERED);
    assert_eq!(
        commands(&log),
        [
            Command {
                host: Host::Host1,
                direction: ReadWrite::Read,
                address,
                byte: ANSWERED
            },
            Command {
                host: Host::Host1,
                direction: ReadWrite::Write,
                address,
                byte
            },
        ]
    );
    assert_eq!(model.space().byte(address), Some(byte));
}

#[test]
fn a_field_write_whose_read_outlasts_its_wait_ends_there_with_nothing_written() {
    let (written, log) = written(HostScript::BusyAfter {
        commands: &[0],
        busy: Duration::from_micros(27),
    });
    assert_eq!(
        written,
        Err(Fault {
            address: FIELD.address().address(),
            exhausted: Unsettled,
        })
    );
    let model = log.answers();
    assert_eq!(model.commands(), 1, "only the read was published");
    assert_eq!(model.space().byte(FIELD.address().address()), None);
}

#[test]
fn a_field_write_whose_write_outlasts_its_wait_ends_at_the_write() {
    let (written, log) = written(HostScript::BusyAfter {
        commands: &[1],
        busy: Duration::from_micros(27),
    });
    assert_eq!(
        written,
        Err(Fault {
            address: FIELD.address().address(),
            exhausted: Unsettled,
        })
    );
    let model = log.answers();
    assert_eq!(
        model.commands(),
        2,
        "the write was published and did not end"
    );
    assert_eq!(model.busy_at_last_read(), Some(true));
}

/// A transaction of the bus over its master and a wait: a byte read, a
/// byte write, a field write.
#[derive(Clone, Copy, Debug)]
enum Transaction {
    ReadByte,
    WriteByte,
    WriteField,
}

impl Transaction {
    const ALL: [Self; 3] = [Self::ReadByte, Self::WriteByte, Self::WriteField];

    /// The transaction on a host idle at its first read, every wait a
    /// settle on `counter`: its result and its accesses.
    fn on(
        self,
        counter: &Jumping,
    ) -> (
        Result<Option<u8>, Fault<Unsettled>>,
        std::vec::Vec<oer_portable_machine_model::Access>,
    ) {
        let mut log = JournalLog::new(answers(HostIdle::AtFirstRead));
        let memory = memory(&mut log);
        let mut master = master(&log, memory);
        let master = Master::new(&mut master);
        let settle = counter.settle();
        let result = match self {
            Self::ReadByte => read_byte(master, BYTE, settle).map(Some),
            Self::WriteByte => write_byte(master, BYTE, ANSWERED, settle).map(|()| None),
            Self::WriteField => write_field(
                master,
                FIELD.place(PhySetRateClass::ArgumentAtLeast8.code()),
                settle,
            )
            .map(|()| None),
        };
        (result, log.accesses())
    }
}

#[test]
fn a_jump_at_any_sample_leaves_a_transaction_done_with_the_same_accesses() {
    // At every sample of the transaction in turn the counter jumps 100 µs,
    // past the 20 µs of a wait, and the host answers at the next sample: no
    // wait draws on the time before its own start, so each ends done.
    for transaction in Transaction::ALL {
        let reference = Jumping::default();
        let (done, accesses) = transaction.on(&reference);
        assert!(done.is_ok(), "{transaction:?}");
        for at in 1..=reference.samples() {
            assert_eq!(
                transaction.on(&Jumping::at(at)),
                (done, accesses.clone()),
                "{transaction:?} jumps at sample {at}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// The model's own rules and the bus's view.

/// A journal over the master and registers read as written.
type Log = JournalLog<AnalogMaster<AnalogAsWritten>>;

/// The commands of `log`'s record, in order, by the bus's view.
fn commands(log: &Log) -> std::vec::Vec<Command> {
    bus_view(&log.entries())
        .into_iter()
        .filter_map(|(_, entry)| match entry {
            Entry::Mark(OnTheBus::Command(command)) => Some(command),
            _ => None,
        })
        .collect()
}

#[test]
fn a_control_word_s_access_holds_its_command_alone() {
    let mut log = JournalLog::new(AnalogMaster::idle());
    let memory = memory(&mut log);
    let log = &log;
    let mut master = master(log, memory);
    let counter = log;
    write_byte(Master::new(&mut master), BYTE, 0x5a, settle(counter)).expect("idle at once");
    let entries = log.entries();
    let accesses: std::vec::Vec<_> = entries
        .iter()
        .filter_map(|entry| match entry {
            Entry::Access(access) => Some(*access),
            _ => None,
        })
        .collect();
    // The write that published the command holds it whole.
    let publishing = accesses
        .iter()
        .find(|access| access.direction == Direction::Write && command_of(access).is_some());
    let written = publishing.and_then(command_of);
    assert_eq!(written, commands(log).first().copied());
    assert_eq!(
        written.map(|command| (command.direction, command.address, command.byte)),
        Some((ReadWrite::Write, BYTE.address(), 0x5a))
    );
    // The same word of another block (the command memory) holds none.
    let elsewhere = publishing.map(|access| oer_portable_machine_model::Access {
        region: regions::i2c_ana_mst_mem::REGION,
        ..*access
    });
    assert_eq!(elsewhere.as_ref().and_then(command_of), None);
}

#[test]
fn the_registers_read_as_written_and_the_fill_before() {
    let mut log = JournalLog::new(AnalogMaster::idle());
    let memory = memory(&mut log);
    let log = &log;
    let mut master = master(log, memory);
    let counter = log;
    let address = BYTE.address();
    assert_eq!(
        read_byte(Master::new(&mut master), BYTE, settle(counter)),
        Ok(0)
    );
    write_byte(Master::new(&mut master), BYTE, 0x5a, settle(counter)).expect("idle at once");
    assert_eq!(
        read_byte(Master::new(&mut master), BYTE, settle(counter)),
        Ok(0x5a)
    );
    let model = log.answers();
    assert_eq!(model.space().byte(address), Some(0x5a));
    assert_eq!(model.commands(), 3);
}

#[test]
fn the_bus_s_view_is_each_command_with_its_byte_and_drops_the_polls() {
    // A host busy until its fifth read: a read command, polled until idle,
    // a mark, then a write. The map and the read mask stay as accesses;
    // every read of the control word leaves; the read's byte is the idle
    // read's; the mark stays where it was made.
    let mut log = JournalLog::<_, u8>::marked(AnalogMaster::new(
        HostScript::Idle(HostIdle::After(Duration::from_micros(5))),
        AnalogAsWritten::new(ANSWERED),
    ));
    let memory = memory(&mut log);
    let log = &log;
    let mut master = master(log, memory);
    let counter = log;
    assert_eq!(
        read_byte(Master::new(&mut master), BYTE, settle(counter)),
        Ok(ANSWERED)
    );
    log.mark(7);
    write_byte(Master::new(&mut master), BYTE, 0x5a, settle(counter)).expect("idle by then");
    let address = BYTE.address();
    let entries = log.entries();
    let view = bus_view(&entries);
    let commands: std::vec::Vec<_> = view
        .iter()
        .filter_map(|(_, entry)| match *entry {
            Entry::Mark(OnTheBus::Command(command)) => Some(command),
            _ => None,
        })
        .collect();
    assert_eq!(
        commands,
        [
            Command {
                host: Host::Host1,
                direction: ReadWrite::Read,
                address,
                byte: ANSWERED
            },
            Command {
                host: Host::Host1,
                direction: ReadWrite::Write,
                address,
                byte: 0x5a
            },
        ]
    );
    // Of the master's accesses, the control words' leave: their writes
    // become the two commands, their reads (the busy and the data) leave;
    // every other access of the master stays, in its order.
    let control = |offset: oer_portable_values_address_space::Offset| {
        offset
            == oer_portable_machine_model::offset!(
                oer_soc_espressif_esp32s31_pac::i2c_ana_mst::i2c0_ctrl::OFFSET
            )
            || offset
                == oer_portable_machine_model::offset!(
                    oer_soc_espressif_esp32s31_pac::i2c_ana_mst::i2c1_ctrl::OFFSET
                )
    };
    // Each entry of the view stands for the record's entry at its index: an
    // access kept is that entry, a command is the write of its control word.
    for (at, entry) in &view {
        match (entry, entries.get(at.get())) {
            (Entry::Access(access), Some(Entry::Access(source))) => assert_eq!(access, source),
            (Entry::Mark(OnTheBus::Command(_)), Some(Entry::Access(source))) => {
                assert!(source.region == regions::i2c_ana_mst::REGION && control(source.offset));
                assert_eq!(source.direction, Direction::Write);
            }
            (Entry::Mark(OnTheBus::Mark(mark)), Some(Entry::Mark(source))) => {
                assert_eq!(mark, source);
            }
            (Entry::Asked(asked), Some(Entry::Asked(source))) => assert_eq!(asked, source),
            (entry, source) => panic!("view entry {entry:?} at {at:?} stands for {source:?}"),
        }
    }
    // The indices themselves: each command's is its own control word's
    // write, in order, and the mark's is the mark's.
    let writes: std::vec::Vec<usize> = entries
        .iter()
        .enumerate()
        .filter_map(|(at, entry)| match entry {
            Entry::Access(access)
                if access.region == regions::i2c_ana_mst::REGION
                    && control(access.offset)
                    && access.direction == Direction::Write =>
            {
                Some(at)
            }
            _ => None,
        })
        .collect();
    let command_indices: std::vec::Vec<usize> = view
        .iter()
        .filter_map(|(at, entry)| {
            matches!(entry, Entry::Mark(OnTheBus::Command(_))).then_some(at.get())
        })
        .collect();
    assert_eq!(command_indices, writes);
    let marked = entries
        .iter()
        .position(|entry| matches!(entry, Entry::Mark(7)))
        .expect("the mark is in the record");
    assert!(marked > 0, "the mark follows the read's accesses");
    assert_eq!(
        view.iter()
            .filter(|(_, entry)| matches!(entry, Entry::Mark(OnTheBus::Mark(_))))
            .map(|(at, _)| at.get())
            .collect::<std::vec::Vec<_>>(),
        [marked]
    );
    assert!(command_indices[0] < marked && marked < command_indices[1]);
    let others: std::vec::Vec<_> = log
        .accesses()
        .into_iter()
        .filter(|access| !(access.region == regions::i2c_ana_mst::REGION && control(access.offset)))
        .collect();
    let kept: std::vec::Vec<_> = view
        .iter()
        .filter_map(|(_, entry)| match entry {
            Entry::Access(access) => Some(*access),
            _ => None,
        })
        .collect();
    assert_eq!(kept, others);
    assert!(!others.is_empty(), "the host map and the read mask stay");
}

#[test]
fn the_register_file_gives_every_register_written_with_its_last_byte() {
    let space = AnalogAsWritten::new(ANSWERED);
    assert_eq!(space.written_bytes(), []);
    space.written(
        Address::new(0x69, 4),
        1,
        oer_portable_machine_model::RunInstant::from_micros(0),
    );
    space.written(
        Address::new(0x67, 2),
        2,
        oer_portable_machine_model::RunInstant::from_micros(1),
    );
    space.written(
        Address::new(0x69, 4),
        3,
        oer_portable_machine_model::RunInstant::from_micros(2),
    );
    let written = space.written_bytes();
    assert_eq!(written.len(), 2);
    assert!(written.contains(&(Address::new(0x67, 2), 2)));
    assert!(written.contains(&(Address::new(0x69, 4), 3)));
}

/// One host word of the parallel map as ROM `phy_i2c_paral_write` stores
/// it: block, register, byte and the write bit, without the
/// start-or-reset bit (SOURCE: ROM_REV0_PHY_I2C_PARAL_WRITE).
fn parallel_write<P: oer_portable_machine_mmio::Placement>(
    master: &mut I2cAnaMst<P>,
    host: Host,
    address: Address,
    value: u8,
) {
    match host {
        Host::Host0 => master.write_i2c0_ctrl(|w| {
            w.set_slave_addr(address.block())
                .set_slave_reg_addr(address.index())
                .set_data(value)
                .set_read_write(ReadWrite::Write);
        }),
        Host::Host1 => master.write_i2c1_ctrl(|w| {
            w.set_slave_addr(address.block())
                .set_slave_reg_addr(address.index())
                .set_data(value)
                .set_read_write(ReadWrite::Write);
        }),
    }
}

/// Two pairs of the retained wake's parallel writes.
const PAIRS: [ParallelPair; 2] = [
    ParallelPair {
        host_0: (Address::new(0x6b, 0x00), 0x73),
        host_1: (Address::new(0x67, 0x02), 0x27),
    },
    ParallelPair {
        host_0: (Address::new(0x6b, 0x01), 0x11),
        host_1: (Address::new(0x67, 0x03), 0x22),
    },
];

#[test]
fn the_parallel_writes_are_the_map_each_pair_and_its_two_waits_then_the_map_again() {
    // ROM `phy_i2c_paral_write`: both host words, then host zero's busy
    // poll, then host one's; nothing sampled before. The parallel map before
    // the pairs, the normal map after.
    let written = same(
        || answers(HostIdle::AtFirstRead),
        |master, counter| write_parallel_pairs(Master::new(master), PAIRS, settle(counter)),
        |master, counter| {
            select_parallel_host_map(master);
            for pair in PAIRS {
                parallel_write(master, Host::Host0, pair.host_0.0, pair.host_0.1);
                parallel_write(master, Host::Host1, pair.host_1.0, pair.host_1.1);
                idle(master, counter, Host::Host0);
                idle(master, counter, Host::Host1);
            }
            configure_host_map(master);
            Ok(())
        },
    );
    assert_eq!(written, Ok(()));
}

#[test]
fn a_parallel_wait_that_runs_out_stops_the_pairs_and_restores_the_map() {
    // Host zero never idle: its wait of the first pair runs out, the second
    // pair is never published, and the normal map is written last.
    let pair = PAIRS[0];
    let fault = same(
        || answers(HostIdle::Never),
        |master, counter| {
            write_parallel_pairs(Master::new(master), PAIRS, settle(counter))
                .map_err(|fault| fault.address)
        },
        |master, counter| {
            select_parallel_host_map(master);
            parallel_write(master, Host::Host0, pair.host_0.0, pair.host_0.1);
            parallel_write(master, Host::Host1, pair.host_1.0, pair.host_1.1);
            let waited =
                oer_portable_time_contracts_settle::Wait::until_idle(settle(counter), || {
                    !is_busy(master, Host::Host0)
                });
            configure_host_map(master);
            waited.map_err(|_| pair.host_0.0)
        },
    );
    assert_eq!(
        fault,
        Err(pair.host_0.0),
        "host zero's wait of the first pair"
    );
}
