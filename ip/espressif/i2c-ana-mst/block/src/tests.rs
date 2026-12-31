//! The bus's operations on the journal of register accesses, over the
//! analog master's model: each atom against the PAC's accessors with
//! literal values on a second journal, each transaction against its atoms
//! with literal arguments, each read's value against the PAC's getter of
//! its field; the transactions' outcomes, bounds and exhaustion. The boot's
//! wait and threshold are `system/boot/brownout/tests.rs`'s.

use core::cell::Cell;

use oer_ip_espressif_i2c_ana_mst_model::{AnalogAsWritten, AnalogMaster, AnalogSpace, HostScript};
use oer_ip_espressif_testing_words::I2C_ANA_MST as FACTS;
use oer_portable_bus_byte_registers::{ByteField, FieldValue};
use oer_portable_machine_mmio::{Block, Instance, hook::Hooked};
use oer_portable_machine_model::{
    Answers, BlockFacts, BlockWords, JournalLog, Read, Region, Unmarked, Write, compare_runs,
    host_idle::HostIdle,
};
use oer_portable_time_contracts_settle::{
    Settle, SettleCounter, SettleLimit, Unsettled, Wait as _,
};
use oer_portable_time_model::counter::Jumping;
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U32;

use super::{
    Fault, Master, ParallelPair, configure_clock_selection, configure_host_map,
    configure_master_registers, is_busy, publish_command, publish_read_mask, pulse_master_reset,
    read_byte, read_field,
    registers::{SIZE, Transport, ana_conf0::BbpllCalMode, dictionaries::ReadWrite},
    select_parallel_host_map, set_bbpll_calibration,
    space::{Address, Host, Request, Route},
    write_byte, write_field, write_parallel_pairs,
};

/// The tests' instance of the block.
struct Unit;
impl Instance for Unit {
    const BASE: usize = 0x1000;
    const BYTES: usize = SIZE;
}
const REGION: Region = Region::of::<Unit>();

/// The master alone over a run of its own.
struct BusAlone<S>(AnalogMaster<Unit, S>);

impl<S: AnalogSpace> BusAlone<S> {
    /// The master whose hosts are busy as `script` says, over `space`.
    const fn new(script: HostScript, space: S) -> Self {
        Self(AnalogMaster::new(script, space))
    }
}

impl<S: AnalogSpace> Answers for BusAlone<S> {
    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        self.0.read(block, read);
    }

    fn written(&self, _: &mut BlockWords<'_>, write: &Write) {
        self.0.written(write);
    }

    fn facts(&self, region: Region) -> Option<&'static BlockFacts> {
        (region == REGION).then_some(&FACTS)
    }
}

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
fn answers(idle: HostIdle) -> BusAlone<AnalogAsWritten> {
    scripted(HostScript::Idle(idle))
}

/// The master's model: its hosts as `script` says, every register read as
/// written, [`ANSWERED`] before.
fn scripted(script: HostScript) -> BusAlone<AnalogAsWritten> {
    BusAlone::new(script, AnalogAsWritten::new(ANSWERED))
}

fn master<'l, A: Answers, M: Copy>(
    log: &'l JournalLog<A, M>,
) -> Transport<Hooked<'l, JournalLog<A, M>, Unit>> {
    Transport::new(Block::hooked_at(log, Unit))
}

/// The observation settle on the journal's time.
fn settle<K: SettleCounter>(counter: &K) -> Settle<'_, K> {
    const LIMIT: SettleLimit = match SettleLimit::new(Duration::from_micros(20)) {
        Some(limit) => limit,
        None => panic!("the observation settle limit is within the settle bound"),
    };
    Settle::new(LIMIT, counter)
}

/// The route of a block on host 1, the selection 4.
const ONE_ROUTE: Route = Route {
    request_code: 0x67,
    command_code: 0x67,
    host: Host::Host1,
    read_select: 4,
    read_mask_bits: 24,
};

/// The route of a second block on host 1, the selection 8.
const ANOTHER_ROUTE: Route = Route {
    request_code: 0x6b,
    command_code: 0x6b,
    host: Host::Host1,
    read_select: 8,
    read_mask_bits: 24,
};

/// The route of a block on host 0, the selection 0x800.
const HOST_0_ROUTE: Route = Route {
    request_code: 0x69,
    command_code: 0x69,
    host: Host::Host0,
    read_select: 0x800,
    read_mask_bits: 24,
};

/// Bits 5 to 3 of a byte of the second block on host 1.
const FIELD: ByteField<Request> = match ByteField::new(Request::new(ANOTHER_ROUTE, 0x0a), 5, 3) {
    Some(field) => field,
    None => panic!("three bits lie in a byte"),
};

/// A value of [`FIELD`].
const VALUE: FieldValue<Request> = match FIELD.place(1) {
    Some(value) => value,
    None => panic!("1 fits three bits"),
};

/// Register 2 of the block on host 1.
const BYTE: Request = Request::new(ONE_ROUTE, 2);

/// Register 4 of the block on host 0.
const HOST_0_BYTE: Request = Request::new(HOST_0_ROUTE, 4);

type Logged<'a, A> = Transport<Hooked<'a, JournalLog<A, Unmarked>, Unit>>;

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
            let log = &*log;
            one.set(Some(operation(&mut master(log), log)));
        },
        |log| {
            let log = &*log;
            other.set(Some(expected(&mut master(log), log)));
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
        (ONE_ROUTE, [0xfb, 0xff, 0xff]),
        (ANOTHER_ROUTE, [0xf7, 0xff, 0xff]),
        (HOST_0_ROUTE, [0xff, 0xf7, 0xff]),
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

// ---------------------------------------------------------------------------
// The transactions, each against its atoms with literal arguments.

/// A wait for a host idle at once, on the journal's time: the poll within the
/// observation settle's 20 us and its one sample.
fn idle<S: AnalogSpace>(
    master: &Logged<'_, BusAlone<S>>,
    counter: &JournalLog<BusAlone<S>>,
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
    master: &mut Logged<'_, BusAlone<S>>,
    counter: &JournalLog<BusAlone<S>>,
    host: Host,
    publish: impl FnOnce(&mut Logged<'_, BusAlone<S>>),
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
            publish_read_mask(master, ONE_ROUTE);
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
            publish_read_mask(master, ANOTHER_ROUTE);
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
        |master, counter| write_field(Master::new(master), VALUE, settle(counter)),
        |master, counter| {
            configure_host_map(master);
            publish_read_mask(master, ANOTHER_ROUTE);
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
        let log = JournalLog::new(answers(idle));
        let log = &log;
        let mut master = master(log);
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
    let log = JournalLog::new(answers(HostIdle::Never));
    let log = &log;
    let mut master = master(log);
    let counter = log;
    let written = write_byte(Master::new(&mut master), BYTE, ANSWERED, settle(counter));
    assert_eq!(written.map_err(|fault| fault.exhausted), Err(Unsettled));
    // Nothing was published: the host map's read and write, then every
    // access a busy sample, one an attempt, the settle's twenty and the one
    // after the limit was seen.
    let model = log.answers();
    assert_eq!(model.0.commands(), 0);
    assert_eq!(model.0.busy_at_last_read(), Some(true));
    assert_eq!(log.accesses().len(), 2 + 20);
}

#[test]
fn a_byte_read_publishes_at_once_and_waits_only_for_its_completion() {
    // ROM `phy_chip_i2c_readReg_org`: the command is published with no
    // sample before it; a host never idle runs the read's one wait out
    // after the start (the write, by its ROM leaf, waits before it).
    let log = JournalLog::new(answers(HostIdle::Never));
    let log = &log;
    let mut master = master(log);
    let counter = log;
    let read = read_byte(Master::new(&mut master), BYTE, settle(counter));
    assert_eq!(read.map_err(|fault| fault.exhausted), Err(Unsettled));
    let model = log.answers();
    assert_eq!(model.0.commands(), 1, "the read's command was published");
    assert_eq!(model.0.busy_at_last_read(), Some(true));
}

#[test]
fn a_field_read_extracts_its_field_from_the_byte_after_a_busy_host() {
    let log = JournalLog::new(answers(HostIdle::After(Duration::from_micros(3))));
    let log = &log;
    let mut master = master(log);
    let counter = log;
    let read = read_field(Master::new(&mut master), FIELD, settle(counter));
    assert_eq!(read, Ok(FIELD.extract(ANSWERED)));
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
        let log = JournalLog::new(answers(HostIdle::AtFirstRead));
        let mut master = master(&log);
        let master = Master::new(&mut master);
        let settle = counter.settle();
        let result = match self {
            Self::ReadByte => read_byte(master, BYTE, settle).map(Some),
            Self::WriteByte => write_byte(master, BYTE, ANSWERED, settle).map(|()| None),
            Self::WriteField => write_field(master, VALUE, settle).map(|()| None),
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

/// One host word of the parallel map as ROM `phy_i2c_paral_write` stores
/// it: block, register, byte and the write bit, without the
/// start-or-reset bit (SOURCE(esp32s31): ROM_REV0_PHY_I2C_PARAL_WRITE).
fn parallel_write<P: oer_portable_machine_mmio::Placement>(
    master: &mut Transport<P>,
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
