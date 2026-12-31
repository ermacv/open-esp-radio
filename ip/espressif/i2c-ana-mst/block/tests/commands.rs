//! The commands that the transactions publish, by the bus's view of a record, and the rules of the model that answers
//! them.

use oer_ip_espressif_i2c_ana_mst_block::{
    Fault, Master, read_byte,
    registers::{SIZE, Transport, dictionaries::ReadWrite},
    space::{Address, Host, Request, Route},
    write_byte, write_field,
};
use oer_ip_espressif_i2c_ana_mst_model::{
    self as model, AnalogAsWritten, AnalogMaster, AnalogSpace, Command, HostScript, OnTheBus,
};
use oer_ip_espressif_testing_words::I2C_ANA_MST as FACTS;
use oer_portable_bus_byte_registers::{ByteField, FieldValue};
use oer_portable_machine_mmio::{Block, Instance, hook::Hooked};
use oer_portable_machine_model::{
    Access, Answers, BlockFacts, BlockWords, Direction, Entry, EntryIndex, JournalLog, Read,
    Region, Write, host_idle::HostIdle,
};
use oer_portable_time_contracts_settle::{Settle, SettleCounter, SettleLimit, Unsettled};
use oer_portable_time_values::Duration;

/// The tests' instance of the block.
struct Unit;
impl Instance for Unit {
    const BASE: usize = 0x1000;
    const BYTES: usize = SIZE;
}
const REGION: Region = Region::of::<Unit>();

/// The master alone over a run of its own.
struct BusAlone<S>(AnalogMaster<Unit, S>);

impl BusAlone<AnalogAsWritten> {
    /// The master idle at once, over registers that read as written.
    const fn idle() -> Self {
        Self::new(
            HostScript::Idle(HostIdle::AtFirstRead),
            AnalogAsWritten::new(0),
        )
    }
}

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

/// The command that `access` holds, at the tests' instance.
fn command_of(access: &Access) -> Option<Command> {
    model::command_of::<Unit>(access)
}

/// The bus's level of `entries`, at the tests' instance.
fn bus_view<M: Copy>(entries: &[Entry<M>]) -> std::vec::Vec<(EntryIndex, Entry<OnTheBus<M>>)> {
    model::bus_view::<Unit, M>(entries)
}

/// The byte an analog read is answered with.
pub(crate) const ANSWERED: u8 = 0b1010_0101;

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

/// A journal over the master and registers read as written.
type Log = JournalLog<BusAlone<AnalogAsWritten>>;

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

/// A field write over hosts as `script` says, each wait a 20 µs settle: its
/// outcome, and the model after it.
fn written(script: HostScript) -> (Result<(), Fault<Unsettled>>, Log) {
    let log = JournalLog::new(BusAlone::new(script, AnalogAsWritten::new(ANSWERED)));
    let written = {
        let log = &log;
        let mut master = master(log);
        write_field(Master::new(&mut master), VALUE, settle(log))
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
    assert_eq!(model.0.commands(), 2);
    // The read of the byte, then its write with the field replaced.
    let address = FIELD.address().address();
    let byte = VALUE.apply(ANSWERED);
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
    assert_eq!(model.0.space().byte(address), Some(byte));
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
    assert_eq!(model.0.commands(), 1, "only the read was published");
    assert_eq!(model.0.space().byte(FIELD.address().address()), None);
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
        model.0.commands(),
        2,
        "the write was published and did not end"
    );
    assert_eq!(model.0.busy_at_last_read(), Some(true));
}

#[test]
fn a_byte_read_is_the_data_of_the_host_that_serves_its_block() {
    /// The byte of the one host and of the other, each its own.
    struct TwoRegisters;
    impl AnalogSpace for TwoRegisters {
        fn written(&self, _: Address, _: u8, _: oer_portable_machine_model::RunInstant) {}
        fn answer(&self, address: Address, _: oer_portable_machine_model::RunInstant) -> u8 {
            if address == HOST_0_BYTE.address() {
                0x3c
            } else if address == BYTE.address() {
                0xc3
            } else {
                0
            }
        }
    }
    let log = JournalLog::<_, oer_portable_machine_model::Unmarked>::new(BusAlone::new(
        HostScript::Idle(HostIdle::AtFirstRead),
        TwoRegisters,
    ));
    let mut master = master(&log);
    for (byte, holds) in [(HOST_0_BYTE, 0x3c), (BYTE, 0xc3)] {
        assert_eq!(
            read_byte(Master::new(&mut master), byte, settle(&log)),
            Ok(holds)
        );
    }
}

#[test]
fn a_control_word_s_access_holds_its_command_alone() {
    let log = JournalLog::new(BusAlone::idle());
    let log = &log;
    let mut master = master(log);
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
}

#[test]
fn the_registers_read_as_written_and_the_fill_before() {
    let log = JournalLog::new(BusAlone::idle());
    let log = &log;
    let mut master = master(log);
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
    assert_eq!(model.0.space().byte(address), Some(0x5a));
    assert_eq!(model.0.commands(), 3);
}

#[test]
fn the_bus_s_view_is_each_command_with_its_byte_and_drops_the_polls() {
    // A host busy until its fifth read: a read command, polled until idle,
    // a mark, then a write. The map and the read mask stay as accesses;
    // every read of the control word leaves; the read's byte is the idle
    // read's; the mark stays where it was made.
    let log = JournalLog::<_, u8>::marked(BusAlone::new(
        HostScript::Idle(HostIdle::After(Duration::from_micros(5))),
        AnalogAsWritten::new(ANSWERED),
    ));
    let log = &log;
    let mut master = master(log);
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
    type At<'p> = Transport<Hooked<'p, oer_portable_machine_model::Probe, Unit>>;
    let places = [
        oer_portable_machine_model::Place::of(|at| At::new(Block::hooked(at)).read_i2c0_ctrl()),
        oer_portable_machine_model::Place::of(|at| At::new(Block::hooked(at)).read_i2c1_ctrl()),
    ];
    let control = |access: &oer_portable_machine_model::Access| places.contains(&access.place());
    // Each entry of the view stands for the record's entry at its index: an
    // access kept is that entry, a command is the write of its control word.
    for (at, entry) in &view {
        match (entry, entries.get(at.get())) {
            (Entry::Access(access), Some(Entry::Access(source))) => assert_eq!(access, source),
            (Entry::Mark(OnTheBus::Command(_)), Some(Entry::Access(source))) => {
                assert!(control(source));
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
            Entry::Access(access) if control(access) && access.direction == Direction::Write => {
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
        .filter(|access| !control(access))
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
