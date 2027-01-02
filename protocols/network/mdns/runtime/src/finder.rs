//! What an application asks of others, and the program's half of it.
//!
//! Between them go the notes of one question: to the program with the question, and back with its end. So they have one owner at
//! a time, and the application reads what was found where it lies.

use core::future::poll_fn;
use core::mem::MaybeUninit;
use core::task::{Context, Poll};

use oer_portable_memory_hand_over::one_context::{Bell, Latest, Queue, Receiver, Sender};
use oer_portable_time_values::Instant;
use oer_protocols_network_mdns_core as machine;
use oer_protocols_network_mdns_core::{Does, Here, Host, Listens, Nobody, Out, Responder, Rest};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::dns::multicast::{KeptKind, KeptLabel, Label, Over, ServiceKind};

/// Why nothing was found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotFound {
    /// The host is there, and has no address of IPv4.
    NoAddress,
    /// Nobody answered, or not whole.
    Silent,
    /// The application ended the host, and nobody is asked any more.
    Retired,
}

/// How a question ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum End {
    Found,
    NotFound(machine::NotFound),
    /// Its asker gave it up.
    GivenUp,
}

/// Whether the program answers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Serves {
    /// Now, or once it runs.
    Yes,
    NoMore,
}

type Notes<'m, const FOUND: usize> = machine::Notes<'m, FOUND>;
type Back<'m, const FOUND: usize> = (&'m mut Notes<'m, FOUND>, End);

/// What lies between an asker and the program, two tasks of one executor. There is one pair of notes, so each way has the room
/// for all that goes there.
struct Lane<'m, const FOUND: usize> {
    asks: Queue<&'m mut Notes<'m, FOUND>, 1>,
    ends: Queue<Back<'m, FOUND>, 1>,
    gives_up: Bell,
    serves: Latest<Serves>,
}

/// The memory of who looks for others, and of a list of `FOUND` names, 7 to 18. It holds nothing until [`Self::open`].
#[derive(bytemuck::Zeroable)]
#[zeroable(bound = "")]
pub struct FinderStorage<'m, const FOUND: usize> {
    room: machine::Room<FOUND>,
    notes: MaybeUninit<Notes<'m, FOUND>>,
    machine: MaybeUninit<machine::Finder<'m, FOUND>>,
    lane: MaybeUninit<Lane<'m, FOUND>>,
}

impl<const FOUND: usize> FinderStorage<'_, FOUND> {
    /// With nobody in it.
    #[must_use]
    pub const fn uninit() -> Self {
        Self {
            room: [[0; 64]; FOUND],
            notes: MaybeUninit::uninit(),
            machine: MaybeUninit::uninit(),
            lane: MaybeUninit::uninit(),
        }
    }
}

impl<const FOUND: usize> Default for FinderStorage<'_, FOUND> {
    fn default() -> Self {
        Self::uninit()
    }
}

/// No question was asked with these.
const NOBODY: Label<'_> = match Label::new(b"nobody") {
    Some(label) => label,
    None => panic!("a label"),
};
const NOTHING: ServiceKind<'_> = match ServiceKind::new("_nothing", Over::Tcp) {
    Some(kind) => kind,
    None => panic!("a kind of service"),
};

impl<'m, const FOUND: usize> FinderStorage<'m, FOUND> {
    /// The program's half, for [`Storage::open_with`](crate::Storage::open_with), and the application's handle. `seed` parts
    /// this host's times from those of others.
    pub fn open(&'m mut self, seed: u64) -> (Finds<'m, FOUND>, Finder<'m, FOUND>) {
        let notes = self.notes.write(Notes::over(
            &mut self.room,
            KeptLabel::of(NOBODY),
            KeptKind::of(NOTHING),
        ));
        let Lane {
            asks,
            ends,
            gives_up,
            serves,
        } = self.lane.write(Lane {
            asks: Queue::empty(),
            ends: Queue::empty(),
            gives_up: Bell::new(),
            serves: Latest::new(Serves::Yes),
        });
        let (gives_up, serves) = (&*gives_up, &*serves);
        let (asks, asked) = asks.split();
        let (ends, ended) = ends.split();
        let finds = Finds {
            machine: self.machine.write(machine::Finder::new(seed)),
            asked,
            ends,
            gives_up,
            serves,
        };
        let finder = Finder {
            notes: Whereabouts::Here(notes),
            asks,
            ended,
            gives_up,
            serves,
        };
        (finds, finder)
    }
}

/// Where the notes are, as their asker knows it.
enum Whereabouts<'m, const FOUND: usize> {
    Here(&'m mut Notes<'m, FOUND>),
    /// The program has them, or they are on their way back.
    Out,
}

/// An application's handle to look for others in the local network, one question at a time.
///
/// What it gives is **a stranger's word**: whoever is in the network may say anything, and nothing of it is proven. Names and
/// texts are octets, as they came.
pub struct Finder<'m, const FOUND: usize> {
    notes: Whereabouts<'m, FOUND>,
    asks: Sender<'m, &'m mut Notes<'m, FOUND>, 1>,
    ended: Receiver<'m, Back<'m, FOUND>, 1>,
    gives_up: &'m Bell,
    serves: &'m Latest<Serves>,
}

impl<'m, const FOUND: usize> Finder<'m, FOUND> {
    /// The IPv4 addresses of `host`, its name without `.local`: one at the least, and four at the most. Our own name has our
    /// own address. It waits for an address of ours where there is none yet: how long that may take is the caller's to say, who
    /// drops the wait, and what was asked is given up with it.
    ///
    /// # Errors
    /// [`NotFound`]. Who is silent is asked for four seconds.
    pub async fn addresses(&mut self, host: Label<'_>) -> Result<&[Ipv4Address], NotFound> {
        let notes = self.ask(|notes| notes.host_of(host)).await?;
        Ok(notes.addresses())
    }

    /// The services of `kind` that others have, asked for through four seconds. None is an answer and no error.
    ///
    /// # Errors
    /// [`NotFound::Retired`].
    pub async fn services(
        &mut self,
        kind: ServiceKind<'_>,
    ) -> Result<Services<'_, FOUND>, NotFound> {
        let notes = self.ask(|notes| notes.services_of(kind)).await?;
        Ok(Services(notes))
    }

    /// Where the service `instance` of `kind` is, and what it says of itself.
    ///
    /// # Errors
    /// [`NotFound`]. Its host may be asked for by a question of its own: then it is four seconds more at the most.
    pub async fn service(
        &mut self,
        instance: Label<'_>,
        kind: ServiceKind<'_>,
    ) -> Result<At<'_, FOUND>, NotFound> {
        let notes = self.ask(|notes| notes.service_of(instance, kind)).await?;
        let (host, port) = notes.place().ok_or(NotFound::Silent)?;
        Ok(At { host, port, notes })
    }

    async fn ask(
        &mut self,
        write: impl FnOnce(&mut Notes<'m, FOUND>),
    ) -> Result<&Notes<'m, FOUND>, NotFound> {
        if self.serves.read() == Serves::NoMore {
            return Err(NotFound::Retired);
        }
        let notes = match core::mem::replace(&mut self.notes, Whereabouts::Out) {
            Whereabouts::Here(notes) => notes,
            // The question before was given up, and its notes come back.
            Whereabouts::Out => self.back().await?.0,
        };
        write(notes);
        // What was given up before is over.
        self.gives_up.take();
        if let Some(room) = self.asks.try_reserve() {
            room.send(notes);
        }
        let waits = Waits(self.gives_up);
        let (notes, end) = self.back().await?;
        drop(waits);
        self.notes = Whereabouts::Here(notes);
        let Whereabouts::Here(notes) = &self.notes else {
            return Err(NotFound::Retired);
        };
        match end {
            End::Found => Ok(notes),
            End::NotFound(machine::NotFound::NoAddress) => Err(NotFound::NoAddress),
            End::NotFound(machine::NotFound::Silent) | End::GivenUp => Err(NotFound::Silent),
        }
    }

    /// Wait until the notes come back.
    async fn back(&self) -> Result<Back<'m, FOUND>, NotFound> {
        poll_fn(|cx| {
            loop {
                if let Some(back) = self.ended.try_receive() {
                    return Poll::Ready(Ok(back));
                }
                if self.serves.read() == Serves::NoMore {
                    return Poll::Ready(Err(NotFound::Retired));
                }
                if self.serves.poll_said(cx).is_ready() {
                    self.serves.heard();
                    continue;
                }
                if self.ended.poll_ready(cx).is_pending() {
                    return Poll::Pending;
                }
            }
        })
        .await
    }
}

/// A question that goes on: dropped before its end, it is given up.
struct Waits<'a>(&'a Bell);

impl Drop for Waits<'_> {
    fn drop(&mut self) {
        self.0.ring();
    }
}

/// The services of a kind that were found.
pub struct Services<'f, const FOUND: usize>(&'f Notes<'f, FOUND>);

impl<const FOUND: usize> Services<'_, FOUND> {
    /// What each is called among those of its kind: octets of any sort, which people read as UTF-8 (RFC 6763, 4.1.1). One is
    /// asked for by this name.
    pub fn names(&self) -> impl Iterator<Item = Label<'_>> + Clone {
        self.0.services().0
    }

    /// Whether others answered for whom there was no room. Who looks for a certain one asks for it by its name.
    #[must_use]
    pub fn rest(&self) -> Rest {
        self.0.services().1
    }
}

/// Where a service is.
pub struct At<'f, const FOUND: usize> {
    pub host: Host<'f>,
    pub port: u16,
    notes: &'f Notes<'f, FOUND>,
}

impl<const FOUND: usize> At<'_, FOUND> {
    /// What it says of itself, `key=value` each as its kind has it, in octets of any sort.
    pub fn texts(&self) -> impl Iterator<Item = &[u8]> + Clone {
        self.notes.texts().0
    }

    /// Whether it says more than the 400 octets that are kept, or something that is no text.
    #[must_use]
    pub fn rest(&self) -> Rest {
        self.notes.texts().1
    }
}

/// Who looks for others in a program's run: [`NoFinder`], at no cost, or [`Finds`].
pub trait Looks: sealed::Looks {}

impl<L: sealed::Looks> Looks for L {}

pub(crate) mod sealed {
    use super::{Context, Here, Instant, Listens, Out, Poll, Responder};

    pub trait Looks {
        /// Who hears what others say.
        fn ear(&mut self) -> &mut impl Listens;
        fn here(&mut self, now: Instant, here: Option<Here>);
        /// Do what is due, and take what was asked. A message that goes lies at the front of `into`, which holds the longest.
        fn step<const SERVICES: usize>(
            &mut self,
            now: Instant,
            ours: &Responder<'_, SERVICES>,
            into: &mut [u8],
        ) -> Option<Out>;
        fn deadline(&self) -> Option<Instant>;
        /// Ready as something is asked or given up.
        fn poll_asked(&self, cx: &mut Context<'_>) -> Poll<()>;
        /// The application ended the host: nobody is asked any more.
        fn ends(&mut self);
    }
}

/// A host that looks for no others.
pub struct NoFinder(Nobody);

impl NoFinder {
    pub(crate) const fn new() -> Self {
        Self(Nobody)
    }
}

impl sealed::Looks for NoFinder {
    fn ear(&mut self) -> &mut impl Listens {
        &mut self.0
    }

    fn here(&mut self, _: Instant, _: Option<Here>) {}

    fn step<const SERVICES: usize>(
        &mut self,
        _: Instant,
        _: &Responder<'_, SERVICES>,
        _: &mut [u8],
    ) -> Option<Out> {
        None
    }

    fn deadline(&self) -> Option<Instant> {
        None
    }

    fn poll_asked(&self, _: &mut Context<'_>) -> Poll<()> {
        Poll::Pending
    }

    fn ends(&mut self) {}
}

/// The program's half of a [`Finder`].
pub struct Finds<'m, const FOUND: usize> {
    machine: &'m mut machine::Finder<'m, FOUND>,
    asked: Receiver<'m, &'m mut Notes<'m, FOUND>, 1>,
    ends: Sender<'m, Back<'m, FOUND>, 1>,
    gives_up: &'m Bell,
    serves: &'m Latest<Serves>,
}

impl<'m, const FOUND: usize> Finds<'m, FOUND> {
    /// The one pair of notes goes back, so there is room.
    fn gives_back(&mut self, notes: &'m mut Notes<'m, FOUND>, end: End) {
        if let Some(room) = self.ends.try_reserve() {
            room.send((notes, end));
        }
    }
}

impl<const FOUND: usize> sealed::Looks for Finds<'_, FOUND> {
    fn ear(&mut self) -> &mut impl Listens {
        &mut *self.machine
    }

    fn here(&mut self, now: Instant, here: Option<Here>) {
        self.machine.here(now, here);
    }

    fn step<const SERVICES: usize>(
        &mut self,
        now: Instant,
        ours: &Responder<'_, SERVICES>,
        into: &mut [u8],
    ) -> Option<Out> {
        let given_up = self.gives_up.take() != 0;
        if given_up && let Some(notes) = self.machine.gives_up() {
            self.gives_back(notes, End::GivenUp);
        }
        if let Some(notes) = self.asked.try_receive() {
            // The one pair of notes came, so the machine has no question.
            let refused = if given_up {
                Some(notes)
            } else {
                self.machine.asks(now, notes).err()
            };
            if let Some(notes) = refused {
                self.gives_back(notes, End::GivenUp);
            }
        }
        if self.machine.rests() {
            return None;
        }
        let (own, _) = ours.host();
        match self.machine.step(now, own.label(), into) {
            Ok(Does::Goes(out)) => Some(out),
            Ok(Does::Ended(notes, end)) => {
                let end = end.map_or_else(End::NotFound, |()| End::Found);
                self.gives_back(notes, end);
                None
            }
            // `into` holds the longest message.
            Ok(Does::Nothing) | Err(_) => None,
        }
    }

    fn deadline(&self) -> Option<Instant> {
        self.machine.deadline()
    }

    fn poll_asked(&self, cx: &mut Context<'_>) -> Poll<()> {
        let gives_up = self.gives_up.poll(cx);
        match self.asked.poll_ready(cx) {
            Poll::Ready(()) => Poll::Ready(()),
            Poll::Pending => gives_up,
        }
    }

    fn ends(&mut self) {
        self.serves.say(Serves::NoMore);
    }
}
