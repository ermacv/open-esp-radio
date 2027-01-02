#![no_std]
#![forbid(unsafe_code)]

//! A host that is found by its name: the program that runs [`Responder`] over a socket, and what the application has of it
//! (see the README).

mod finder;

use core::future::{pending, poll_fn};
use core::mem::MaybeUninit;
use core::task::Poll;

use embassy_futures::select::{Either, Either4, select, select4};
use oer_portable_memory_hand_over::one_context::{Bell, Latest};
use oer_portable_memory_placement::Occupied;
use oer_portable_time_contracts_clock::Timer;
use oer_portable_values_bounded::Index;
use oer_protocols_network_contracts_ethernet::LinkState;
use oer_protocols_network_core::{Arrival, Block, Configuration, Remote, SentTo};
use oer_protocols_network_mdns_core::{Came, Here, Out, Responder, To};
use oer_protocols_network_runtime::{Socket, SocketClosed, Watch};
use oer_protocols_network_wire::address::{Ipv4Address, Ipv4Group};
use oer_protocols_network_wire::dns::multicast::{KeptLabel, LONGEST};

pub use finder::{At, Finder, FinderStorage, Finds, Looks, NoFinder, NotFound, Services};
pub use oer_protocols_network_mdns_core::{Found, Host, HostName, Rest, Service, Stands};
pub use oer_protocols_network_wire::dns::multicast::{Label, Over, PORT, ServiceKind, Texts};

/// The group of multicast DNS, which the program's socket is in. SOURCE: RFC 6762, 3.
pub const GROUP: Ipv4Group = Ipv4Group::MULTICAST_DNS;

/// A name of the host's.
#[derive(Clone, Copy, Debug)]
pub struct Named {
    /// Without what stands behind it: `lamp`, and `Lamp` of a service.
    pub name: KeptLabel,
    pub stands: Stands,
}

/// What the host is found by now.
#[derive(Clone, Copy, Debug)]
pub struct Names<const SERVICES: usize> {
    /// Where it is; `None` while it is nowhere.
    pub address: Option<Ipv4Address>,
    pub host: Named,
    /// In the order of [`Found`].
    pub services: [Named; SERVICES],
}

/// Whether the program is there to say a farewell.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Runs {
    No,
    Yes,
}

/// What lies between the program and the application, two tasks of one executor.
struct Between<const SERVICES: usize> {
    names: Latest<Names<SERVICES>>,
    /// Rung as the application ends it, and never taken: it ends once.
    ends: Bell,
    runs: Latest<Runs>,
}

/// The memory of a host that is found by its name and by `SERVICES` services. It holds nothing until [`Self::open`].
#[derive(bytemuck::Zeroable)]
#[zeroable(bound = "")]
pub struct Storage<'m, const SERVICES: usize> {
    responder: MaybeUninit<Responder<'m, SERVICES>>,
    between: MaybeUninit<Between<SERVICES>>,
}

impl<const SERVICES: usize> Storage<'_, SERVICES> {
    /// With nobody in it.
    #[must_use]
    pub const fn uninit() -> Self {
        Self {
            responder: MaybeUninit::uninit(),
            between: MaybeUninit::uninit(),
        }
    }
}

impl<const SERVICES: usize> Default for Storage<'_, SERVICES> {
    fn default() -> Self {
        Self::uninit()
    }
}

impl<'m, const SERVICES: usize> Storage<'m, SERVICES> {
    /// The program, for the executor, and the application's handle. `seed` parts this host's times from those of others that
    /// start with it: its station address will do.
    pub fn open(
        &'m mut self,
        found: Found<'m, SERVICES>,
        seed: u64,
    ) -> (Program<'m, SERVICES>, Handle<'m, SERVICES>) {
        self.open_with(found, seed, NoFinder::new())
    }

    /// The same, of a host that `looks` for others too, by the half of a [`FinderStorage`] that is the program's.
    pub fn open_with<L: Looks>(
        &'m mut self,
        found: Found<'m, SERVICES>,
        seed: u64,
        looks: L,
    ) -> (Program<'m, SERVICES, L>, Handle<'m, SERVICES>) {
        let responder = Responder::place(&mut self.responder, found, seed);
        let between = self.between.write(Between {
            names: Latest::new(names_of(&responder, None)),
            ends: Bell::new(),
            runs: Latest::new(Runs::No),
        });
        let between: &'m Between<SERVICES> = between;
        let program = Program {
            told: responder.changes(),
            responder,
            between,
            here: None,
            looks,
        };
        (program, Handle { between })
    }
}

fn names_of<const SERVICES: usize>(
    responder: &Responder<'_, SERVICES>,
    address: Option<Ipv4Address>,
) -> Names<SERVICES> {
    let named = |(name, stands)| Named { name, stands };
    Names {
        address,
        host: named(responder.host()),
        services: Index::array().map(|at| named(responder.service(at))),
    }
}

/// The application's handle: what the host is found by, and the word that ends it.
pub struct Handle<'m, const SERVICES: usize> {
    between: &'m Between<SERVICES>,
}

impl<const SERVICES: usize> Handle<'_, SERVICES> {
    /// What the host is found by now. A program that keeps the host's name gives it to the next [`Found`].
    #[must_use]
    pub fn names(&self) -> Names<SERVICES> {
        self.between.names.read()
    }

    /// Wait until that changed since it was last asked for here.
    pub async fn changed(&mut self) -> Names<SERVICES> {
        poll_fn(|cx| self.between.names.poll_said(cx)).await;
        self.between.names.heard();
        self.between.names.read()
    }

    /// The host goes: it takes back what it told, which takes a second at the most, and is found no more. Wait until it has
    /// gone. Where its program does not run nothing can be told, and it has gone at once. A wait that is let go changes
    /// nothing of that.
    pub async fn end(&mut self) {
        self.between.ends.ring();
        poll_fn(|cx| {
            loop {
                let said = self.between.runs.poll_said(cx);
                if self.between.runs.read() == Runs::No {
                    return Poll::Ready(());
                }
                if said.is_pending() {
                    return Poll::Pending;
                }
                self.between.runs.heard();
            }
        })
        .await;
    }
}

/// Why a run came to its end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunEnd {
    /// The application ended it: another run ends at once.
    Ended,
    /// The network did, or its socket closed: the next run, over the next socket, goes on with the names that it has.
    NetworkGone,
}

/// Where the host is, by its link and its address.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Where {
    here: Here,
    /// The link's: another may be another network's (RFC 6762, 8).
    epoch: u64,
}

impl Where {
    /// `None`: it has no link or no address.
    fn of(configuration: Option<Configuration>) -> Option<Self> {
        let configuration = configuration?;
        let ipv4 = configuration
            .ipv4()
            .filter(|_| configuration.link.state == LinkState::Up)?;
        Some(Self {
            here: Here {
                address: ipv4.address(),
                mask: ipv4.mask(),
            },
            epoch: configuration.link.epoch,
        })
    }
}

/// The program that has the host found. The start gives its [run](Self::run) to the executor.
pub struct Program<'m, const SERVICES: usize, L = NoFinder> {
    responder: Occupied<'m, Responder<'m, SERVICES>>,
    between: &'m Between<SERVICES>,
    here: Option<Where>,
    /// The responder's changes that the application was told of.
    told: u32,
    looks: L,
}

/// Says that the program runs no more, however its run ends.
struct Running<'a, const SERVICES: usize>(&'a Between<SERVICES>);

impl<const SERVICES: usize> Drop for Running<'_, SERVICES> {
    fn drop(&mut self) {
        self.0.runs.say(Runs::No);
    }
}

impl<const SERVICES: usize, L: Looks> Program<'_, SERVICES, L> {
    /// Run over `socket`, which is bound to [`PORT`], is in [`GROUP`], and sends to groups and to hosts with the longest time
    /// to live (RFC 6762, 11); the README has the calls. `watch` is the network's of the same service. It holds one block of
    /// the socket's while it runs, for the next message.
    pub async fn run<B, const SIZE: usize, const RECEIVED: usize, const CREDITS: usize>(
        &mut self,
        socket: &mut Socket<'_, '_, B, SIZE, RECEIVED, CREDITS>,
        watch: &mut Watch<'_>,
        timer: &impl Timer,
    ) -> RunEnd {
        const {
            if SIZE < LONGEST {
                panic!("a block holds the longest message");
            }
        }
        self.between.runs.say(Runs::Yes);
        let running = Running(self.between);
        let end = match self.serves(socket, watch, timer).await {
            Ok(Ended) => RunEnd::Ended,
            Err(SocketClosed) => {
                self.moves(timer, None);
                RunEnd::NetworkGone
            }
        };
        drop(running);
        end
    }

    async fn serves<B, const SIZE: usize, const RECEIVED: usize, const CREDITS: usize>(
        &mut self,
        socket: &mut Socket<'_, '_, B, SIZE, RECEIVED, CREDITS>,
        watch: &mut Watch<'_>,
        timer: &impl Timer,
    ) -> Result<Ended, SocketClosed> {
        loop {
            self.moves(timer, Where::of(watch.read()));
            if self.between.ends.count() != 0 {
                self.responder.end(timer.now());
            }
            // A credit and a block before anything is taken or done: what follows waits for nothing.
            socket.credit().await?;
            let mut block = socket.reserve().await?;
            let now = timer.now();
            let out = self.responder.step(now, block.space());
            self.tells();
            // A block holds the longest message, so there was room.
            if let Ok(Some(out)) = out {
                sends(socket, block, out)?;
                continue;
            }
            if self.responder.is_over() {
                self.looks.ends();
                return Ok(Ended);
            }
            if let Some(out) = self.looks.step(now, &self.responder, block.space()) {
                sends(socket, block, out)?;
                continue;
            }
            let deadlines = [self.responder.deadline(), self.looks.deadline()];
            let deadline = deadlines.into_iter().flatten().min();
            let time = async {
                match deadline {
                    Some(deadline) => timer.wait_until(deadline).await,
                    None => pending().await,
                }
            };
            let ends = poll_fn(|cx| match self.between.ends.poll(cx) {
                // It was heard, and the host says its farewell.
                Poll::Ready(()) if self.responder.is_ending() => Poll::Pending,
                ready => ready,
            });
            let asked = poll_fn(|cx| self.looks.poll_asked(cx));
            let woken = select(
                select4(socket.receive(), time, watch.changed(), ends),
                asked,
            );
            let Either::First(woken) = woken.await else {
                continue;
            };
            match woken {
                Either4::First(arrival) => {
                    if let Some(out) = self.hears(arrival?, timer, block.space()) {
                        sends(socket, block, out)?;
                    }
                }
                // The network ended.
                Either4::Third(None) => return Err(SocketClosed),
                Either4::Second(()) | Either4::Third(Some(_)) | Either4::Fourth(()) => {}
            }
        }
    }

    /// The host is at `place` now.
    fn moves(&mut self, timer: &impl Timer, place: Option<Where>) {
        if place != self.here {
            self.here = place;
            let here = place.map(|place| place.here);
            self.responder.here(timer.now(), here);
            self.looks.here(timer.now(), here);
            self.tells();
        }
    }

    /// Tell the application, if anything of it changed.
    fn tells(&mut self) {
        let changes = self.responder.changes();
        if self.told != changes {
            self.told = changes;
            let address = self.here.map(|place| place.here.address);
            self.between.names.say(names_of(&self.responder, address));
        }
    }

    /// Take an arrival. Its answer may go to its sender alone.
    fn hears<B, const SIZE: usize>(
        &mut self,
        arrival: Arrival<'_, B, SIZE>,
        timer: &impl Timer,
        into: &mut [u8],
    ) -> Option<Out> {
        // A word that something of ours did not arrive says nothing: who did not hear it asks.
        let Arrival::Datagram(datagram) = arrival else {
            return None;
        };
        let came = match datagram.to() {
            SentTo::Us => Came::ToUs,
            SentTo::Group(group) if group == GROUP => Came::ToTheGroup,
            SentTo::Group(_) | SentTo::Everybody => return None,
        };
        let Remote { address, port } = datagram.remote;
        let from = To { address, port };
        let now = timer.now();
        let listens = self.looks.ear();
        let answer =
            self.responder
                .input(now, (from, came), datagram.block.octets(), (into, listens));
        answer.ok().flatten()
    }
}

/// The host has gone by the application's word.
struct Ended;

/// Send what is written to `block`. Nobody waits for its end: what the air loses is asked for again.
fn sends<'m, B, const SIZE: usize, const RECEIVED: usize, const CREDITS: usize>(
    socket: &mut Socket<'_, 'm, B, SIZE, RECEIVED, CREDITS>,
    mut block: Block<'m, B, SIZE>,
    out: Out,
) -> Result<(), SocketClosed> {
    let remote = match out.to {
        Some(To { address, port }) => Remote { address, port },
        None => Remote {
            address: GROUP.address(),
            port: PORT,
        },
    };
    // It was written there, so it has the room.
    if block.set_length(out.length).is_err() {
        return Ok(());
    }
    // A credit was there before the message was: a refusal is that the socket closed.
    socket
        .send(remote, block)
        .map(drop)
        .map_err(|_| SocketClosed)
}
