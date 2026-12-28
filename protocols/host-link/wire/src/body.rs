//! What each kind of frame carries, read and written.

use oer_portable_values_bounded::bits::U8;
use oer_portable_values_wire::{Error, Reader};

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

use crate::base::KeysSaid;
use crate::frame::Octets;
use crate::message::Key;
use crate::text::{Table, Text};

/// What a frame carries.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Stage,
    Hello,
    Answer,
    Refusal,
    Log,
    Lost,
    Event,
    Request,
    Credit,
    CrashStack,
}

impl Kind {
    pub(crate) const fn code(self) -> U8<4> {
        match self {
            Self::Stage => U8::constant::<1>(),
            Self::Hello => U8::constant::<2>(),
            Self::Answer => U8::constant::<3>(),
            Self::Refusal => U8::constant::<4>(),
            Self::Log => U8::constant::<5>(),
            Self::Lost => U8::constant::<6>(),
            Self::Event => U8::constant::<7>(),
            Self::Request => U8::constant::<8>(),
            Self::Credit => U8::constant::<9>(),
            Self::CrashStack => U8::constant::<10>(),
        }
    }

    pub(crate) const fn of(code: U8<4>) -> Option<Self> {
        Some(match code.get() {
            1 => Self::Stage,
            2 => Self::Hello,
            3 => Self::Answer,
            4 => Self::Refusal,
            5 => Self::Log,
            6 => Self::Lost,
            7 => Self::Event,
            8 => Self::Request,
            9 => Self::Credit,
            10 => Self::CrashStack,
            _ => return None,
        })
    }
}

/// How much a line matters. A lane that lets one through lets every line before it through.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize, Schema)]
pub enum Level {
    Error,
    Warn,
    Info,
    Debug,
}

impl Level {
    /// Its code; zero is none.
    pub const fn code(self) -> u8 {
        match self {
            Self::Error => 1,
            Self::Warn => 2,
            Self::Info => 3,
            Self::Debug => 4,
        }
    }

    pub const fn of(code: u8) -> Option<Self> {
        Some(match code {
            1 => Self::Error,
            2 => Self::Warn,
            3 => Self::Info,
            4 => Self::Debug,
            _ => return None,
        })
    }
}

/// Which image of a start speaks: each has its own table of texts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Speaker {
    Bootstrap,
    Program,
}

impl Speaker {
    const fn code(self) -> u8 {
        match self {
            Self::Bootstrap => 1,
            Self::Program => 2,
        }
    }

    const fn of(code: u8) -> Option<Self> {
        Some(match code {
            1 => Self::Bootstrap,
            2 => Self::Program,
            _ => return None,
        })
    }
}

/// The lane a line came by: 0 is the early writer's, the others are the program's in the order
/// of [`Hello::lanes`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Lane(pub u8);

/// When a line was said: the microseconds of the device's clock since its start, their low 32
/// bits, which come again after 71 minutes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stamp(pub u32);

impl Stamp {
    /// The device's clock at `micros` from its zero.
    pub fn of_micros(micros: u64) -> Self {
        Self(u32::try_from(micros & u64::from(u32::MAX)).unwrap_or(u32::MAX))
    }
}

/// What one writer of a start leaves to the next, which goes on in the same sequence.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Before {
    /// The number of the next frame.
    pub next: u16,
    /// The lines of the lane 0 that did not go out and that the host was not told of.
    pub lost: u32,
}

impl Before {
    /// Of a start in which nobody spoke.
    pub const NONE: Self = Self { next: 0, lost: 0 };
}

/// The number that a host gives its request, by which it knows the answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RequestNumber(pub u16);

/// An image of a start, and the name of its table of texts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Image {
    pub speaker: Speaker,
    pub table: Table,
}

/// Whether an image began before the frame that names it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Turn {
    /// The image says nothing before this frame.
    First,
    /// The image spoke before, and says its name once more.
    Again,
}

impl Turn {
    const fn code(self) -> u8 {
        match self {
            Self::First => 1,
            Self::Again => 2,
        }
    }

    const fn of(code: u8) -> Option<Self> {
        Some(match code {
            1 => Self::First,
            2 => Self::Again,
            _ => return None,
        })
    }
}

/// From this frame on, until the next of its kind, this image speaks, and the numbers of texts
/// are those of its table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stage {
    Bootstrap {
        turn: Turn,
        table: Table,
    },
    Program {
        turn: Turn,
        table: Table,
        /// The bootstrap's table, by which the lines before are read whose own `Stage` was lost;
        /// none where the bootstrap handed no name over.
        bootstrap: Option<Table>,
    },
}

impl Stage {
    /// The same image, which says its name in this turn.
    pub const fn in_turn(self, turn: Turn) -> Self {
        match self {
            Self::Bootstrap { table, .. } => Self::Bootstrap { turn, table },
            Self::Program {
                table, bootstrap, ..
            } => Self::Program {
                turn,
                table,
                bootstrap,
            },
        }
    }

    pub const fn turn(self) -> Turn {
        match self {
            Self::Bootstrap { turn, .. } | Self::Program { turn, .. } => turn,
        }
    }

    /// The image that speaks from here on.
    pub const fn image(self) -> Image {
        match self {
            Self::Bootstrap { table, .. } => Image {
                speaker: Speaker::Bootstrap,
                table,
            },
            Self::Program { table, .. } => Image {
                speaker: Speaker::Program,
                table,
            },
        }
    }
}

/// The most lanes a program has.
pub const MAX_LANES: usize = 16;

/// What `Hello` says of one lane.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LaneSaid {
    pub name: Text,
    /// The last level that it lets through; none while it is off.
    pub least: Option<Level>,
}

/// More lanes than [`MAX_LANES`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TooManyLanes;

/// The program's lanes in their order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LaneNames {
    lanes: [Option<LaneSaid>; MAX_LANES],
}

impl LaneNames {
    pub const NONE: Self = Self {
        lanes: [None; MAX_LANES],
    };

    /// `lanes` in their order.
    ///
    /// # Errors
    ///
    /// There are too many.
    pub fn new(lanes: &[LaneSaid]) -> Result<Self, TooManyLanes> {
        let mut names = Self::NONE;
        if lanes.len() > MAX_LANES {
            return Err(TooManyLanes);
        }
        for (slot, lane) in names.lanes.iter_mut().zip(lanes) {
            *slot = Some(*lane);
        }
        Ok(names)
    }

    /// `lanes` in their order; what is past [`MAX_LANES`] is left out.
    pub fn of(lanes: impl Iterator<Item = LaneSaid>) -> Self {
        let mut names = Self::NONE;
        for (slot, lane) in names.lanes.iter_mut().zip(lanes) {
            *slot = Some(lane);
        }
        names
    }

    pub fn iter(&self) -> impl Iterator<Item = LaneSaid> + '_ {
        self.lanes.iter().map_while(|lane| *lane)
    }
}

/// What a program is, sent at its start and when it is asked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Hello {
    /// The boot's identity, which a request carries.
    pub boot: u64,
    /// The CRC of the program's loaded image.
    pub image: u32,
    /// The name of the program's table of texts.
    pub table: Table,
    /// The keys that it answers.
    pub keys: KeysSaid,
    pub lanes: LaneNames,
}

/// A line of a log.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Log<'a> {
    pub lane: Lane,
    pub at: Stamp,
    pub text: Text,
    /// The line's values, each as its text's description says.
    pub values: &'a [u8],
}

/// `lines` lines of `lane` were dropped since the last such frame, for want of room.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Lost {
    pub lane: Lane,
    pub lines: u32,
}

/// The most addresses of a [`CrashStack`]'s frame.
pub const CRASH_ADDRESSES: usize = 40;

/// The addresses of an image's code that an exception found on the stack of an interrupt, above
/// `sp`: a host that has the image's ELF tells the chain of calls from them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CrashStack<'a> {
    /// The number of the start that the exception ended.
    pub start: u32,
    /// The registers that it found.
    pub mepc: u32,
    pub ra: u32,
    pub sp: u32,
    /// From `sp` up, each with its first octet first.
    addresses: &'a [u8],
    /// The words between `sp` and each, as many as there are addresses.
    words: &'a [u8],
}

impl<'a> CrashStack<'a> {
    /// The octets of the longest one.
    pub const MOST: usize = 16 + CRASH_ADDRESSES * 6;

    /// Of the start `start`, whose exception found `mepc`, `ra` and `sp`. What is over the most,
    /// or has no partner in the other list, is left out.
    pub fn new(
        start: u32,
        [mepc, ra, sp]: [u32; 3],
        addresses: &'a [[u8; 4]],
        words: &'a [[u8; 2]],
    ) -> Self {
        let count = addresses.len().min(words.len()).min(CRASH_ADDRESSES);
        Self {
            start,
            mepc,
            ra,
            sp,
            addresses: addresses.get(..count).unwrap_or(addresses).as_flattened(),
            words: words.get(..count).unwrap_or(words).as_flattened(),
        }
    }

    /// The words between `sp` and each address, and the address, from `sp` up.
    pub fn found(&self) -> impl Iterator<Item = (u16, u32)> + 'a {
        let (mut words, mut addresses) = (Reader::new(self.words), Reader::new(self.addresses));
        core::iter::from_fn(move || {
            let words = WordsField::from_bytes(words.read().ok()?).words();
            Some((
                words,
                AddressField::from_bytes(addresses.read().ok()?).address(),
            ))
        })
    }

    fn read(from: &mut Reader<'a>) -> Result<Self, Error> {
        let field = CrashField::from_bytes(from.read()?);
        let rest = rest(from)?;
        let count = rest.len() / 6;
        if !rest.len().is_multiple_of(6) || count > CRASH_ADDRESSES {
            return Err(Error::LengthOverflow);
        }
        let (addresses, words) = rest
            .split_at_checked(count.saturating_mul(4))
            .ok_or(Error::LengthOverflow)?;
        Ok(Self {
            start: field.start(),
            mepc: field.mepc(),
            ra: field.ra(),
            sp: field.sp(),
            addresses,
            words,
        })
    }
}

/// What answers a request. Of what the payload is, the host knows by the request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Answer<'a> {
    pub request: RequestNumber,
    pub payload: &'a [u8],
}

/// Why a request is refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RejectReason {
    /// It names another boot.
    BootId,
    /// Its payload is not its key's.
    InvalidConfiguration,
    /// The program serves no request with its key.
    Unsupported,
    /// A command is in work.
    Busy,
    /// Its command gave no answer, or one that fits no frame.
    Internal,
}

impl RejectReason {
    const fn code(self) -> u8 {
        match self {
            Self::BootId => 1,
            Self::InvalidConfiguration => 2,
            Self::Unsupported => 3,
            Self::Busy => 4,
            Self::Internal => 5,
        }
    }

    const fn of(code: u8) -> Option<Self> {
        Some(match code {
            1 => Self::BootId,
            2 => Self::InvalidConfiguration,
            3 => Self::Unsupported,
            4 => Self::Busy,
            5 => Self::Internal,
            _ => return None,
        })
    }
}

/// What refuses a request: nothing of it was done, but for [`RejectReason::Internal`], which
/// says nothing of that.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Refusal {
    pub request: RequestNumber,
    pub reason: RejectReason,
}

/// What the stream gave that `request` opened.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Event<'a> {
    pub request: RequestNumber,
    pub payload: &'a [u8],
}

/// What a host asks of the boot `boot`; any other refuses it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Request<'a> {
    pub boot: u64,
    pub request: RequestNumber,
    pub key: Key,
    pub payload: &'a [u8],
}

/// `events` more events may come of the stream that `request` opened.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Credit {
    pub request: RequestNumber,
    pub events: u16,
}

/// What a device says.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sent<'a> {
    Stage(Stage),
    Hello(Hello),
    Answer(Answer<'a>),
    Refusal(Refusal),
    Log(Log<'a>),
    Lost(Lost),
    Event(Event<'a>),
    CrashStack(CrashStack<'a>),
}

/// What a host says.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Asked<'a> {
    Request(Request<'a>),
    Credit(Credit),
}

/// Why a whole frame says nothing: a defect of its sender, since its check held.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BodyError {
    /// The other side's kind.
    Kind(Kind),
    /// A body of `kind` that is too short, too long, or holds a value of no meaning.
    Body(Kind),
}

oer_portable_values_wire::bitfield! {
    /// `README.md`, "Stage": what each image says.
    struct StageField[6] (little) {
        speaker, with_speaker: {u8} = 0..8;
        turn, with_turn: {u8} = 8..16;
        table, with_table: {u32} = 16..48;
    }
}

oer_portable_values_wire::bitfield! {
    /// `README.md`, "Stage": what the program says behind it.
    struct BeforeField[4] (little) {
        bootstrap, with_bootstrap: {u32} = 0..32;
    }
}

oer_portable_values_wire::bitfield! {
    /// `README.md`, "Hello": what stands before the lanes.
    struct HelloField[26] (little) {
        boot, with_boot: {u64} = 0..64;
        image, with_image: {u32} = 64..96;
        table, with_table: {u32} = 96..128;
        count, with_count: {u16} = 128..144;
        digest, with_digest: {u64} = 144..208;
    }
}

oer_portable_values_wire::bitfield! {
    /// `README.md`, "Log": what stands before the text's number.
    struct LogField[5] (little) {
        lane, with_lane: {u8} = 0..8;
        at, with_at: {u32} = 8..40;
    }
}

oer_portable_values_wire::bitfield! {
    /// `README.md`, "CrashStack": what stands before the addresses.
    struct CrashField[16] (little) {
        start, with_start: {u32} = 0..32;
        mepc, with_mepc: {u32} = 32..64;
        ra, with_ra: {u32} = 64..96;
        sp, with_sp: {u32} = 96..128;
    }
}

oer_portable_values_wire::bitfield! {
    /// `README.md`, "CrashStack": one address.
    struct AddressField[4] (little) {
        address, with_address: {u32} = 0..32;
    }
}

oer_portable_values_wire::bitfield! {
    /// `README.md`, "CrashStack": the words between `sp` and one address.
    struct WordsField[2] (little) {
        words, with_words: {u16} = 0..16;
    }
}

oer_portable_values_wire::bitfield! {
    /// `README.md`, "Lost".
    struct LostField[5] (little) {
        lane, with_lane: {u8} = 0..8;
        lines, with_lines: {u32} = 8..40;
    }
}

oer_portable_values_wire::bitfield! {
    /// `README.md`, "Answer" and "Event": what stands before the payload.
    struct NumberField[2] (little) {
        number, with_number: {u16} = 0..16;
    }
}

oer_portable_values_wire::bitfield! {
    /// `README.md`, "Refusal".
    struct RefusalField[3] (little) {
        request, with_request: {u16} = 0..16;
        reason, with_reason: {u8} = 16..24;
    }
}

oer_portable_values_wire::bitfield! {
    /// `README.md`, "Request": what stands before the key.
    struct RequestField[10] (little) {
        boot, with_boot: {u64} = 0..64;
        request, with_request: {u16} = 64..80;
    }
}

oer_portable_values_wire::bitfield! {
    /// `README.md`, "Credit".
    struct CreditField[4] (little) {
        request, with_request: {u16} = 0..16;
        events, with_events: {u16} = 16..32;
    }
}

impl<'a> Sent<'a> {
    pub const fn kind(&self) -> Kind {
        match self {
            Self::Stage(_) => Kind::Stage,
            Self::Hello(_) => Kind::Hello,
            Self::Answer(_) => Kind::Answer,
            Self::Refusal(_) => Kind::Refusal,
            Self::Log(_) => Kind::Log,
            Self::Lost(_) => Kind::Lost,
            Self::Event(_) => Kind::Event,
            Self::CrashStack(_) => Kind::CrashStack,
        }
    }

    pub(crate) fn put(&self, to: &mut Octets<'_>) {
        match self {
            Self::Stage(stage) => stage.put(to),
            Self::Hello(hello) => hello.put(to),
            Self::Answer(answer) => numbered(to, answer.request.0, answer.payload),
            Self::Refusal(refusal) => to.push(
                &RefusalField::from_bytes([0; 3])
                    .with_request(refusal.request.0)
                    .with_reason(refusal.reason.code())
                    .to_bytes(),
            ),
            Self::Log(log) => {
                to.push(
                    &LogField::from_bytes([0; 5])
                        .with_lane(log.lane.0)
                        .with_at(log.at.0)
                        .to_bytes(),
                );
                log.text.put(to);
                to.push(log.values);
            }
            Self::Lost(lost) => to.push(
                &LostField::from_bytes([0; 5])
                    .with_lane(lost.lane.0)
                    .with_lines(lost.lines)
                    .to_bytes(),
            ),
            Self::Event(event) => numbered(to, event.request.0, event.payload),
            Self::CrashStack(stack) => {
                to.push(
                    &CrashField::from_bytes([0; 16])
                        .with_start(stack.start)
                        .with_mepc(stack.mepc)
                        .with_ra(stack.ra)
                        .with_sp(stack.sp)
                        .to_bytes(),
                );
                to.push(stack.addresses);
                to.push(stack.words);
            }
        }
    }

    pub(crate) fn read(kind: Kind, body: &'a [u8]) -> Result<Self, BodyError> {
        let mut from = Reader::new(body);
        let sent = match kind {
            Kind::Stage => Stage::read(&mut from).map(Self::Stage),
            Kind::Hello => Hello::read(&mut from).map(Self::Hello),
            Kind::Answer => Answer::read(&mut from).map(Self::Answer),
            Kind::Refusal => Refusal::read(&mut from).map(Self::Refusal),
            Kind::Log => Log::read(&mut from).map(Self::Log),
            Kind::Lost => from.read().map(LostField::from_bytes).map(|field| {
                Self::Lost(Lost {
                    lane: Lane(field.lane()),
                    lines: field.lines(),
                })
            }),
            Kind::Event => read_numbered(&mut from).map(|(number, payload)| {
                Self::Event(Event {
                    request: RequestNumber(number),
                    payload,
                })
            }),
            Kind::CrashStack => CrashStack::read(&mut from).map(Self::CrashStack),
            Kind::Request | Kind::Credit => return Err(BodyError::Kind(kind)),
        };
        whole(kind, &from, sent)
    }
}

impl<'a> Asked<'a> {
    pub const fn kind(&self) -> Kind {
        match self {
            Self::Request(_) => Kind::Request,
            Self::Credit(_) => Kind::Credit,
        }
    }

    pub(crate) fn put(&self, to: &mut Octets<'_>) {
        match self {
            Self::Request(request) => {
                to.push(
                    &RequestField::from_bytes([0; 10])
                        .with_boot(request.boot)
                        .with_request(request.request.0)
                        .to_bytes(),
                );
                to.push(&request.key.0);
                to.push(request.payload);
            }
            Self::Credit(credit) => to.push(
                &CreditField::from_bytes([0; 4])
                    .with_request(credit.request.0)
                    .with_events(credit.events)
                    .to_bytes(),
            ),
        }
    }

    pub(crate) fn read(kind: Kind, body: &'a [u8]) -> Result<Self, BodyError> {
        let mut from = Reader::new(body);
        let asked = match kind {
            Kind::Request => Request::read(&mut from).map(Self::Request),
            Kind::Credit => from.read().map(CreditField::from_bytes).map(|field| {
                Self::Credit(Credit {
                    request: RequestNumber(field.request()),
                    events: field.events(),
                })
            }),
            Kind::Stage
            | Kind::Hello
            | Kind::Answer
            | Kind::Refusal
            | Kind::Log
            | Kind::Lost
            | Kind::CrashStack
            | Kind::Event => return Err(BodyError::Kind(kind)),
        };
        whole(kind, &from, asked)
    }
}

/// `said`, if the body of `kind` ends with it.
fn whole<T>(kind: Kind, from: &Reader<'_>, said: Result<T, Error>) -> Result<T, BodyError> {
    said.ok()
        .filter(|_| from.is_empty())
        .ok_or(BodyError::Body(kind))
}

fn numbered(to: &mut Octets<'_>, number: u16, payload: &[u8]) {
    to.push(
        &NumberField::from_bytes([0; 2])
            .with_number(number)
            .to_bytes(),
    );
    to.push(payload);
}

fn read_numbered<'a>(from: &mut Reader<'a>) -> Result<(u16, &'a [u8]), Error> {
    let number = NumberField::from_bytes(from.read()?).number();
    Ok((number, rest(from)?))
}

/// All that is left.
fn rest<'a>(from: &mut Reader<'a>) -> Result<&'a [u8], Error> {
    from.take(from.remaining().len())
}

impl Stage {
    fn put(&self, to: &mut Octets<'_>) {
        let image = self.image();
        to.push(
            &StageField::from_bytes([0; 6])
                .with_speaker(image.speaker.code())
                .with_turn(self.turn().code())
                .with_table(image.table.0)
                .to_bytes(),
        );
        if let Self::Program { bootstrap, .. } = self {
            to.push(
                &BeforeField::from_bytes([0; 4])
                    .with_bootstrap(bootstrap.map_or(0, |table| table.0))
                    .to_bytes(),
            );
        }
    }

    fn read(from: &mut Reader<'_>) -> Result<Self, Error> {
        let field = StageField::from_bytes(from.read()?);
        let table = Table(field.table());
        let turn = Turn::of(field.turn()).ok_or(Error::ValueOutOfRange)?;
        Ok(
            match Speaker::of(field.speaker()).ok_or(Error::ValueOutOfRange)? {
                Speaker::Bootstrap => Self::Bootstrap { turn, table },
                Speaker::Program => {
                    let name = BeforeField::from_bytes(from.read()?).bootstrap();
                    Self::Program {
                        turn,
                        table,
                        bootstrap: (name != 0).then_some(Table(name)),
                    }
                }
            },
        )
    }
}

impl Hello {
    fn put(&self, to: &mut Octets<'_>) {
        to.push(
            &HelloField::from_bytes([0; 26])
                .with_boot(self.boot)
                .with_image(self.image)
                .with_table(self.table.0)
                .with_count(self.keys.count)
                .with_digest(self.keys.digest)
                .to_bytes(),
        );
        for lane in self.lanes.iter() {
            lane.name.put(to);
            to.push(&[lane.least.map_or(0, Level::code)]);
        }
    }

    fn read(from: &mut Reader<'_>) -> Result<Self, Error> {
        let field = HelloField::from_bytes(from.read()?);
        let mut lanes = LaneNames::NONE;
        for slot in &mut lanes.lanes {
            if from.is_empty() {
                break;
            }
            let name = Text::read(from)?;
            let least = match from.u8()? {
                0 => None,
                code => Some(Level::of(code).ok_or(Error::ValueOutOfRange)?),
            };
            *slot = Some(LaneSaid { name, least });
        }
        Ok(Self {
            boot: field.boot(),
            image: field.image(),
            table: Table(field.table()),
            keys: KeysSaid {
                count: field.count(),
                digest: field.digest(),
            },
            lanes,
        })
    }
}

impl<'a> Answer<'a> {
    fn read(from: &mut Reader<'a>) -> Result<Self, Error> {
        let (number, payload) = read_numbered(from)?;
        Ok(Self {
            request: RequestNumber(number),
            payload,
        })
    }
}

impl Refusal {
    fn read(from: &mut Reader<'_>) -> Result<Self, Error> {
        let field = RefusalField::from_bytes(from.read()?);
        Ok(Self {
            request: RequestNumber(field.request()),
            reason: RejectReason::of(field.reason()).ok_or(Error::ValueOutOfRange)?,
        })
    }
}

impl<'a> Log<'a> {
    fn read(from: &mut Reader<'a>) -> Result<Self, Error> {
        let field = LogField::from_bytes(from.read()?);
        Ok(Self {
            lane: Lane(field.lane()),
            at: Stamp(field.at()),
            text: Text::read(from)?,
            values: rest(from)?,
        })
    }
}

impl<'a> Request<'a> {
    fn read(from: &mut Reader<'a>) -> Result<Self, Error> {
        let field = RequestField::from_bytes(from.read()?);
        Ok(Self {
            boot: field.boot(),
            request: RequestNumber(field.request()),
            key: Key(from.read()?),
            payload: rest(from)?,
        })
    }
}
