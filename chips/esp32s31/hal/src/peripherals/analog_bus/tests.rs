//! The bus's transactions on the journal of register accesses: their
//! outcomes, bounds and exhaustion. The command memory's load is the
//! golden of `radio/phy/ops_tests.rs`; the boot's wait and threshold are
//! `system/boot/brownout/tests.rs`'s.

use std::vec::Vec;

use oer_chips_esp32s31_pac::{
    analog_i2c::{self, Request},
    i2c_ana_mst::I2cAnaMst,
    instances,
};
use oer_chips_family_registers_analog_i2c::AnalogField;
use oer_portable_mmio::{Block, hook::Hooked};
use oer_portable_settle::{Settle, SettleLimit, Unsettled};
use oer_portable_time::Duration;
use oer_portable_time_virtual::VirtualCounter;
use oer_tools_test_journal::{Access, Answers, Direction, JournalLog, Read};

use super::{Fault, Master, read_byte, routed, routed_field, write_byte, write_field};
use crate::radio::phy::registers::journal::{HostAnswers, HostIdle};
use crate::wait::tests::Jumping;

/// The byte an analog read is answered with.
pub(crate) const ANSWERED: u8 = 0b1010_0101;

/// The answers of the direct tests: idle at the first read, at a later
/// read, and never.
pub(crate) const IDLE: [HostIdle; 3] = [HostIdle::AtFirstRead, HostIdle::After(5), HostIdle::Never];

pub(crate) fn answers(
    idle: HostIdle,
) -> HostAnswers<impl Fn(analog_i2c::Address) -> Option<u8> + Copy> {
    HostAnswers::new(idle, |_| Some(ANSWERED))
}

pub(crate) fn master<A: Answers>(log: &mut JournalLog<A>) -> I2cAnaMst<Hooked<'_, JournalLog<A>>> {
    let memory = log.block("i2c_ana_mst", instances::i2c_ana_mst::SIZE, 0);
    I2cAnaMst::new(Block::hooked(log, memory).expect("the memory holds the master's words"))
}

/// A settle on a counter that moves a microsecond at each sample.
fn settle(counter: &VirtualCounter) -> Settle<'_, VirtualCounter> {
    const LIMIT: SettleLimit = match SettleLimit::new(Duration::from_micros(20)) {
        Some(limit) => limit,
        None => panic!("the observation settle limit is within the settle bound"),
    };
    Settle::new(LIMIT, counter)
}

/// A field of the analog space, on its routed byte.
const FIELD: AnalogField<Request> =
    match routed_field(analog_i2c::txrf::byte_0a_opaque::PHY_SET_RATE_CLASS) {
        Some(field) => field,
        None => panic!("a host serves the TXRF block"),
    };

const BYTE: Request = match routed(analog_i2c::bbtop::rf_close_control::ADDRESS) {
    Some(byte) => byte,
    None => panic!("a host serves the BBTOP block"),
};

#[test]
fn a_byte_read_answers_the_byte_or_its_fault() {
    for idle in IDLE {
        let mut log = JournalLog::new(answers(idle));
        let mut master = master(&mut log);
        let counter = VirtualCounter::new(0, 1);
        let read = read_byte(Master::new(&mut master), BYTE, settle(&counter));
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
    let mut master = master(&mut log);
    let counter = VirtualCounter::new(0, 1);
    let written = write_byte(Master::new(&mut master), BYTE, ANSWERED, settle(&counter));
    assert_eq!(written.map_err(|fault| fault.exhausted), Err(Unsettled));
    // Nothing was published: every access is a busy sample, one an attempt,
    // the settle's twenty and the one after the limit was seen.
    let accesses = log.accesses();
    assert!(
        accesses
            .iter()
            .all(|access| access.direction == oer_tools_test_journal::Direction::Read)
    );
    assert_eq!(accesses.len(), 20);
}

#[test]
fn a_field_read_extracts_its_field_from_the_byte() {
    let mut log = JournalLog::new(answers(HostIdle::After(3)));
    let mut master = master(&mut log);
    let counter = VirtualCounter::new(0, 1);
    let read = super::read_field(Master::new(&mut master), FIELD, settle(&counter));
    assert_eq!(read, Ok(FIELD.extract(ANSWERED)));
}

/// A host busy for `read` reads after a field write's first command and for
/// `write` reads after its second: the two commands' waits apart.
#[derive(Clone, Copy, Debug)]
struct PerCommand {
    read: u32,
    write: u32,
}

/// Whether `access` is a command: a write of a host's control word.
fn is_command(access: &Access) -> bool {
    use oer_chips_esp32s31_pac::i2c_ana_mst::{i2c0_ctrl, i2c1_ctrl};
    access.block == "i2c_ana_mst"
        && access.direction == Direction::Write
        && (access.offset == i2c0_ctrl::OFFSET || access.offset == i2c1_ctrl::OFFSET)
}

impl Answers for PerCommand {
    fn written(&self, _: &oer_tools_test_journal::Write) {}

    fn answer(&self, read: &Read<'_>) -> u32 {
        let commands = read
            .history()
            .iter()
            .filter(|access| is_command(access))
            .count();
        let busy = if commands > 1 { self.write } else { self.read };
        answers(HostIdle::AfterEachCommand(busy)).answer(read)
    }
}

/// The data a command `access` published, read by the master's accessors
/// over a copy of its word.
fn command_data(access: &Access) -> u8 {
    let mut words = [0; instances::i2c_ana_mst::SIZE / 4];
    *words
        .get_mut(access.offset / 4)
        .expect("the command word lies in the master") = access.value;
    let master = I2cAnaMst::host(&mut words).expect("the copy holds the master's words");
    super::data(&master, FIELD.address().route().host)
}

/// The field's value the writes below place.
fn placed() -> oer_chips_family_registers_analog_i2c::FieldValue<Request> {
    FIELD.place(1).expect("one fits the field")
}

/// A field write on `answers`, each wait a 20 µs settle, with its commands.
fn written(answers: PerCommand) -> (Result<(), Fault<Unsettled>>, Vec<Access>) {
    let mut log = JournalLog::new(answers);
    let mut master = master(&mut log);
    let counter = VirtualCounter::new(0, 1);
    let written = write_field(Master::new(&mut master), placed(), settle(&counter));
    let commands = log
        .accesses()
        .into_iter()
        .filter(is_command)
        .collect::<Vec<_>>();
    (written, commands)
}

#[test]
fn a_field_write_gives_each_command_its_own_waits() {
    // Fifteen observations a command: thirty in all, more than one 20 µs
    // settle holds, and each command within its own wait.
    let (written, commands) = written(PerCommand {
        read: 15,
        write: 15,
    });
    assert_eq!(written, Ok(()));
    let [read, write] = commands.as_slice() else {
        panic!("a field write is two commands: {commands:?}");
    };
    // The read carries no byte; the write carries the answered byte with the
    // field replaced, read back through the master's own accessors.
    assert_eq!(command_data(read), 0);
    assert_eq!(command_data(write), placed().apply(ANSWERED));
}

#[test]
fn a_field_write_whose_read_outlasts_its_wait_ends_there_with_nothing_written() {
    let (written, commands) = written(PerCommand { read: 25, write: 0 });
    assert_eq!(
        written,
        Err(Fault {
            address: FIELD.address().address(),
            exhausted: Unsettled,
        })
    );
    assert_eq!(commands.len(), 1, "only the read was published");
}

#[test]
fn a_field_write_whose_write_outlasts_its_wait_ends_at_the_write() {
    let (written, commands) = written(PerCommand { read: 0, write: 25 });
    assert_eq!(
        written,
        Err(Fault {
            address: FIELD.address().address(),
            exhausted: Unsettled,
        })
    );
    assert_eq!(commands.len(), 2, "the write was published and did not end");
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
    fn on(self, counter: &Jumping) -> (Result<Option<u8>, Fault<Unsettled>>, Vec<Access>) {
        let mut log = JournalLog::new(answers(HostIdle::AtFirstRead));
        let mut master = master(&mut log);
        let master = Master::new(&mut master);
        let settle = counter.settle();
        let result = match self {
            Self::ReadByte => read_byte(master, BYTE, settle).map(Some),
            Self::WriteByte => write_byte(master, BYTE, ANSWERED, settle).map(|()| None),
            Self::WriteField => write_field(master, placed(), settle).map(|()| None),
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
