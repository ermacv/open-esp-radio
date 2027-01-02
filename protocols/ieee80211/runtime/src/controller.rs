//! The pump of the radio's controller: what lies in its lanes goes to it one input at a time, and what
//! it decides is carried out one step at a time.
//!
//! **The order in which a turn reads is said here and nowhere else** ([`turn`]). The data's level comes
//! between any two reads, and what a role's command achieved in a run is given before that run's end:
//!
//! 1. the radio's lane, all that lies in it;
//! 2. the other lanes' ends;
//! 3. a run's end that was read in the first step is acted on, and behind it the curve engine's answer and the end of
//!    a taking down;
//! 4. the received frames, as many as their lane has tickets at the most, each behind what the controller
//!    owes of the one before it;
//! 5. the deadlines;
//! 6. one command of the application's;
//! 7. what the controller owes then, until nothing is left.
//!
//! **A turn is bounded by the lanes' tickets.** A command takes its own with it, and none comes back but by the reads
//! of the first two steps: so a turn gives a lane as many commands at the most as it has tickets. What it tells the
//! application is an end a permission, a word a role, and what became of each client.
//!
//! An end that comes behind the first step waits for the next turn. Frames come from the air, and anybody
//! sends them: with their bound every turn comes to the deadlines and to the application.

use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::{
    Ieee80211Capabilities, InstanceChannel, Signal, SignalMetadata, SupportedChannel, VifRole,
};
use oer_protocols_ieee80211_core_controller::access_point::{
    AccessPointAlone, AccessPointEnded, AccessPointOrder, AccessPointUnit,
};
use oer_protocols_ieee80211_core_controller::both::{Both, BothUnit, Of};
use oer_protocols_ieee80211_core_controller::station::{StationAlone, StationUnit};
use oer_protocols_ieee80211_core_controller::{
    Action, Command, Controller, Lent, PortChannel, Retired, Roles,
};
use oer_protocols_ieee80211_core_datapath::engine::{FrameOf, Readers, Whose};
use oer_protocols_ieee80211_core_datapath::heard::Given;
use oer_protocols_ieee80211_core_installation::keeper::{RadioCommand, RadioEnded};
use oer_protocols_ieee80211_core_roles_ap::machine::AccessPointTypes;
use oer_protocols_ieee80211_core_roles_sta::machine::StaTypes;
use oer_protocols_radio_contracts_installation::PoolPath;

use crate::access_point::{self, LaneTickets};
use crate::heard::ControllerUnits;
use crate::radio::{self, RadioTicket};
use crate::station::{self, StationTicket};

/// The controller's ends of all its lanes, over tickets `T` of the radio's. None of them can refuse,
/// and nobody waits here.
pub trait Lanes<'id, R: Roles<'id>, T> {
    /// How many received frames may lie in their lane.
    const UNITS: usize;

    fn radio_ended(&mut self) -> Option<RadioEnded<T>>;
    fn role_ended(&mut self) -> Option<R::Ended>;
    /// Lend the next received frame to `read`; it goes home then.
    fn unit(&mut self, read: impl FnOnce(R::Unit<'_>)) -> UnitLane;
    fn ask_radio(&mut self, command: RadioCommand<T, PortChannel<R::Channel>>);
    fn order(&mut self, order: R::Order);
}

/// What the lane of received frames had.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UnitLane {
    /// One, which was read.
    WasRead,
    Empty,
}

/// The application's level around the controller, whose engines stop with `S`.
pub trait Above<'id, R: Roles<'id>, T, S> {
    /// The right to have all that is under the port taken down.
    type Down;

    /// Give the application's next command to `takes`, if it has one: what the controller said of it. What the command is
    /// lent lies where the application asked.
    fn command(
        &mut self,
        takes: impl FnOnce(Command<'id, R::Ask<'_>>) -> Result<(), R::Refused>,
    ) -> Option<Result<(), R::Refused>>;
    /// The controller did not take it.
    fn refused(&mut self, refused: R::Refused);
    fn told(&mut self, told: R::Told);
    /// A received frame was dropped, for the diagnostics.
    fn dropped(&mut self, why: R::Dropped<S>);
    /// The curve engine is to compute this, which comes with the right to ask it; [`Self::completion`] brings
    /// the answer and the right, in a later turn, also of an engine whose owner is gone.
    fn compute(&mut self, operation: R::Operation<'_>);
    fn completion(&mut self) -> Option<R::Completion>;
    /// The radio failed: whoever owns what is under the port is asked by `right` to take all of it down, and
    /// [`Self::is_down`] brings that back as it is done, in a later turn. An owner that is gone took all of it
    /// down as it went, and the right comes back too.
    fn take_down(&mut self, right: Self::Down);
    fn is_down(&mut self) -> Option<Self::Down>;
    /// The installation is released, and nothing comes behind it.
    fn retired(&mut self, retired: Retired<'id, T, R::Permits, Self::Down>);
}

/// What a turn is lent beside the controller, its lanes and the application.
pub struct Beside<'t, E, N, V> {
    pub engines: &'t mut E,
    pub random: &'t mut N,
    pub events: &'t mut V,
    pub now: Instant,
}

/// What a turn leaves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use = "who has something to do is to be woken"]
pub struct Turned {
    /// When the controller wants its turn though nothing came.
    pub until: Option<Instant>,
    /// Raised when a command was given, or a frame went home: the data's level is to be woken.
    pub radio: Signal,
    /// Raised when frames or commands of the application's may be left: the next turn is owed at once.
    pub again: Signal,
}

/// A turn of the controller.
///
/// Longest run: a computation of a handshake in software a received frame, of as many as their lane has
/// tickets, and what the machines owe behind it.
pub fn turn<'id, R, T, L, A, E, N, V>(
    controller: &mut Controller<'_, 'id, R, T, A::Down>,
    lanes: &mut L,
    above: &mut A,
    beside: &mut Beside<'_, E, N, V>,
) -> Turned
where
    R: Roles<'id>,
    L: Lanes<'id, R, T>,
    A: Above<'id, R, T, E::Stop>,
    E: Engines,
    N: RandomSource,
    V: EventSink<R::Event>,
{
    let now = beside.now;
    let mut radio = Signal::Quiet;
    while let Some(ended) = lanes.radio_ended() {
        controller.radio_ended(now, ended);
    }
    while let Some(ended) = lanes.role_ended() {
        controller.role_ended(now, ended, beside.events);
    }
    controller.ends_read(now);
    // One of each role at the most. Each is asked until it has none, for what wakes this task for the next one is left there
    // by the asking alone.
    while let Some(completion) = above.completion() {
        let lent = Lent {
            engines: &mut *beside.engines,
            random: &mut *beside.random,
        };
        controller.computed(now, completion, lent, beside.events);
    }
    if let Some(right) = above.is_down() {
        controller.is_down(now, right);
    }
    let mut again = Signal::Raised;
    for _ in 0..L::UNITS {
        // What came before this one is done first, that of the last frame with it: a frame is judged by
        // what the one before it made of the station.
        radio = either(radio, carries_out(controller, lanes, above, beside));
        let was_read = lanes.unit(|unit| {
            let lent = Lent {
                engines: &mut *beside.engines,
                random: &mut *beside.random,
            };
            if let Err(why) = controller.receive(now, unit, lent, beside.events) {
                above.dropped(why);
            }
        });
        if was_read == UnitLane::Empty {
            again = Signal::Quiet;
            break;
        }
        radio = Signal::Raised;
    }
    controller.due(now, beside.events);
    if let Some(taken) = above.command(|command| controller.command(command)) {
        // Another may lie behind it, which nobody will tell of again.
        again = Signal::Raised;
        if let Err(refused) = taken {
            above.refused(refused);
        }
    }
    radio = either(radio, carries_out(controller, lanes, above, beside));
    Turned {
        until: controller.deadline(),
        radio,
        again,
    }
}

const fn either(one: Signal, other: Signal) -> Signal {
    match (one, other) {
        (Signal::Quiet, Signal::Quiet) => Signal::Quiet,
        (Signal::Raised, _) | (_, Signal::Raised) => Signal::Raised,
    }
}

/// Carry out what the controller owes, until nothing is left: raised when a lane was given a command.
fn carries_out<'id, R, T, L, A, E, N, V>(
    controller: &mut Controller<'_, 'id, R, T, A::Down>,
    lanes: &mut L,
    above: &mut A,
    beside: &mut Beside<'_, E, N, V>,
) -> Signal
where
    R: Roles<'id>,
    L: Lanes<'id, R, T>,
    A: Above<'id, R, T, E::Stop>,
    E: Engines,
    N: RandomSource,
    V: EventSink<R::Event>,
{
    let mut radio = Signal::Quiet;
    loop {
        let lent = Lent {
            engines: &mut *beside.engines,
            random: &mut *beside.random,
        };
        match controller.step(beside.now, lent, beside.events) {
            None => return radio,
            Some(Action::Again) => {}
            Some(Action::Radio(command)) => {
                lanes.ask_radio(command);
                radio = Signal::Raised;
            }
            Some(Action::Role(order)) => {
                lanes.order(order);
                radio = Signal::Raised;
            }
            Some(Action::Compute(operation)) => above.compute(operation),
            Some(Action::TakeDown(right)) => above.take_down(right),
            Some(Action::Tell(told)) => above.told(told),
            Some(Action::Retired(retired)) => above.retired(retired),
        }
    }
}

/// The controller's ends of the three lanes of a station alone.
pub struct StationLanes<
    'x,
    'place,
    OfRadio,
    OfStation,
    OfUnits,
    B,
    K: 'static,
    L,
    M,
    const UNITS: usize,
> {
    pub radio: &'x mut radio::ControllerEnd<'place, OfRadio, SupportedChannel<K>>,
    pub station: &'x mut station::ControllerEnd<'place, OfStation, B, K>,
    pub units: &'x mut ControllerUnits<'place, OfUnits, L, M, 1, UNITS>,
}

impl<'r, 'id, OfRadio, OfStation, OfUnits, T, C, L, const UNITS: usize>
    Lanes<'id, StationAlone<'r, 'id, T, C>, RadioTicket<OfRadio>>
    for StationLanes<'_, '_, OfRadio, OfStation, OfUnits, T::Block, C::Caps, L, T::RxMeta, UNITS>
where
    T: StaTypes<Ticket = StationTicket<OfStation>>,
    C: InstanceChannel,
    L: AsRef<[u8]>,
{
    const UNITS: usize = UNITS;

    fn radio_ended(&mut self) -> Option<RadioEnded<RadioTicket<OfRadio>>> {
        self.radio.take()
    }

    fn role_ended(&mut self) -> Option<<StationAlone<'r, 'id, T, C> as Roles<'id>>::Ended> {
        self.station.take()
    }

    fn unit(&mut self, read: impl FnOnce(StationUnit<'_, T::RxMeta>)) -> UnitLane {
        let Some(unit) = self.units.next_unit() else {
            return UnitLane::Empty;
        };
        // Of a station's engine no word of a stranger comes.
        if let Given::Frame(unit) = &unit {
            let frame = unit.frame();
            read(StationUnit {
                frame: frame.bytes,
                meta: *frame.meta,
            });
        }
        self.units.was_read(unit);
        UnitLane::WasRead
    }

    fn ask_radio(&mut self, command: RadioCommand<RadioTicket<OfRadio>, PortChannel<C>>) {
        self.radio.send(command);
    }

    fn order(&mut self, order: <StationAlone<'r, 'id, T, C> as Roles<'id>>::Order) {
        self.station.send(order);
    }
}

/// The controller's ends of the lanes of an access point alone: the radio's, its own three and the received
/// frames'.
pub struct AccessPointLanes<
    'x,
    'place,
    OfRadio,
    OfBss,
    OfClients,
    OfQueries,
    OfWatches,
    OfUnits,
    B,
    K: 'static,
    L,
    M,
    const PEERS: usize,
    const CLIENTS: usize,
    const UNITS: usize,
> {
    pub radio: &'x mut radio::ControllerEnd<'place, OfRadio, SupportedChannel<K>>,
    pub access_point: &'x mut access_point::ControllerEnd<
        'place,
        OfBss,
        OfClients,
        OfQueries,
        OfWatches,
        B,
        K,
        CLIENTS,
    >,
    pub units: &'x mut ControllerUnits<'place, OfUnits, L, M, PEERS, UNITS>,
}

/// The next end of an access point's four lanes, the BSS's last: its stop is told behind all others.
fn access_point_ended<OfBss, OfClients, OfQueries, OfWatches, T, K, const CLIENTS: usize>(
    lanes: &mut access_point::ControllerEnd<
        '_,
        OfBss,
        OfClients,
        OfQueries,
        OfWatches,
        T::Block,
        K,
        CLIENTS,
    >,
) -> Option<AccessPointEnded<T, K, CLIENTS>>
where
    T: AccessPointTypes<Tickets = LaneTickets<OfBss, OfClients, OfQueries, OfWatches, CLIENTS>>,
{
    if let Some(end) = lanes.take_client() {
        return Some(AccessPointEnded::Client(end));
    }
    if let Some(end) = lanes.take_query() {
        return Some(AccessPointEnded::Query(end));
    }
    if let Some(end) = lanes.take_watch() {
        return Some(AccessPointEnded::Watch(end));
    }
    lanes.take_bss().map(AccessPointEnded::Bss)
}

fn give_access_point<OfBss, OfClients, OfQueries, OfWatches, T, K, const CLIENTS: usize>(
    lanes: &mut access_point::ControllerEnd<
        '_,
        OfBss,
        OfClients,
        OfQueries,
        OfWatches,
        T::Block,
        K,
        CLIENTS,
    >,
    order: AccessPointOrder<T, K, CLIENTS>,
) where
    T: AccessPointTypes<Tickets = LaneTickets<OfBss, OfClients, OfQueries, OfWatches, CLIENTS>>,
{
    match order {
        AccessPointOrder::Bss(command) => lanes.send_bss(command),
        AccessPointOrder::Client(command) => lanes.send_client(command),
        AccessPointOrder::Query(command) => lanes.send_query(command),
        AccessPointOrder::Watch(command) => lanes.send_watch(command),
    }
}

impl<
    'r,
    'p,
    'id,
    OfRadio,
    OfBss,
    OfClients,
    OfQueries,
    OfWatches,
    OfUnits,
    T,
    K,
    L,
    M,
    Path,
    const PEERS: usize,
    const CLIENTS: usize,
    const EXCHANGES: usize,
    const UNITS: usize,
> Lanes<'id, AccessPointAlone<'r, 'p, 'id, T, K, M, Path, CLIENTS, EXCHANGES>, RadioTicket<OfRadio>>
    for AccessPointLanes<
        '_,
        '_,
        OfRadio,
        OfBss,
        OfClients,
        OfQueries,
        OfWatches,
        OfUnits,
        T::Block,
        K,
        L,
        M,
        PEERS,
        CLIENTS,
        UNITS,
    >
where
    T: AccessPointTypes<Tickets = LaneTickets<OfBss, OfClients, OfQueries, OfWatches, CLIENTS>>,
    K: Ieee80211Capabilities,
    L: AsRef<[u8]>,
    M: SignalMetadata,
    Path: PoolPath,
{
    const UNITS: usize = UNITS;

    fn radio_ended(&mut self) -> Option<RadioEnded<RadioTicket<OfRadio>>> {
        self.radio.take()
    }

    fn role_ended(&mut self) -> Option<AccessPointEnded<T, K, CLIENTS>> {
        access_point_ended(self.access_point)
    }

    fn unit(&mut self, read: impl FnOnce(AccessPointUnit<'_, M>)) -> UnitLane {
        let Some(unit) = self.units.next_unit() else {
            return UnitLane::Empty;
        };
        read(match &unit {
            Given::Frame(unit) => {
                let frame = unit.frame();
                AccessPointUnit::Frame {
                    frame: frame.bytes,
                    meta: *frame.meta,
                }
            }
            Given::Stranger(stranger) => AccessPointUnit::Stranger(stranger.address()),
        });
        self.units.was_read(unit);
        UnitLane::WasRead
    }

    fn ask_radio(&mut self, command: RadioCommand<RadioTicket<OfRadio>, SupportedChannel<K>>) {
        self.radio.send(command);
    }

    fn order(&mut self, order: AccessPointOrder<T, K, CLIENTS>) {
        give_access_point(self.access_point, order);
    }
}

/// The controller's ends of the lanes of a station and an access point: both controllers stand on one
/// level, so they read one lane of received frames.
pub struct BothLanes<
    'x,
    'place,
    OfRadio,
    OfStation,
    OfBss,
    OfClients,
    OfQueries,
    OfWatches,
    OfUnits,
    B,
    K: 'static,
    L,
    M,
    const PEERS: usize,
    const CLIENTS: usize,
    const UNITS: usize,
> {
    pub radio: &'x mut radio::ControllerEnd<'place, OfRadio, SupportedChannel<K>>,
    pub station: &'x mut station::ControllerEnd<'place, OfStation, B, K>,
    pub access_point: &'x mut access_point::ControllerEnd<
        'place,
        OfBss,
        OfClients,
        OfQueries,
        OfWatches,
        B,
        K,
        CLIENTS,
    >,
    pub units: &'x mut ControllerUnits<'place, OfUnits, L, M, PEERS, UNITS>,
}

impl<
    'r,
    'p,
    'id,
    OfRadio,
    OfStation,
    OfBss,
    OfClients,
    OfQueries,
    OfWatches,
    OfUnits,
    S,
    T,
    K,
    L,
    const PEERS: usize,
    const CLIENTS: usize,
    const EXCHANGES: usize,
    const UNITS: usize,
> Lanes<'id, Both<'r, 'p, 'id, S, T, K, CLIENTS, EXCHANGES>, RadioTicket<OfRadio>>
    for BothLanes<
        '_,
        '_,
        OfRadio,
        OfStation,
        OfBss,
        OfClients,
        OfQueries,
        OfWatches,
        OfUnits,
        S::Block,
        K,
        L,
        S::RxMeta,
        PEERS,
        CLIENTS,
        UNITS,
    >
where
    S: StaTypes<Ticket = StationTicket<OfStation>>,
    T: AccessPointTypes<
            Tickets = LaneTickets<OfBss, OfClients, OfQueries, OfWatches, CLIENTS>,
            Block = S::Block,
        >,
    K: Ieee80211Capabilities,
    L: AsRef<[u8]>,
{
    const UNITS: usize = UNITS;

    fn radio_ended(&mut self) -> Option<RadioEnded<RadioTicket<OfRadio>>> {
        self.radio.take()
    }

    fn role_ended(
        &mut self,
    ) -> Option<<Both<'r, 'p, 'id, S, T, K, CLIENTS, EXCHANGES> as Roles<'id>>::Ended> {
        if let Some(end) = self.station.take() {
            return Some(Of::Station(end));
        }
        access_point_ended(self.access_point).map(Of::AccessPoint)
    }

    fn unit(&mut self, read: impl FnOnce(BothUnit<'_, S::RxMeta>)) -> UnitLane {
        let Some(unit) = self.units.next_unit() else {
            return UnitLane::Empty;
        };
        read(match &unit {
            Given::Frame(unit) => {
                let frame = unit.frame();
                BothUnit::Frame {
                    readers: match unit.of() {
                        FrameOf::Stranger(readers) => readers,
                        FrameOf::Peer(peer) => Readers::One(match Whose::<CLIENTS>::of(peer) {
                            Whose::Station(_) => VifRole::Station,
                            Whose::AccessPoint(_) => VifRole::AccessPoint,
                        }),
                    },
                    frame: frame.bytes,
                    meta: *frame.meta,
                }
            }
            Given::Stranger(stranger) => BothUnit::Stranger(stranger.address()),
        });
        self.units.was_read(unit);
        UnitLane::WasRead
    }

    fn ask_radio(&mut self, command: RadioCommand<RadioTicket<OfRadio>, SupportedChannel<K>>) {
        self.radio.send(command);
    }

    fn order(
        &mut self,
        order: <Both<'r, 'p, 'id, S, T, K, CLIENTS, EXCHANGES> as Roles<'id>>::Order,
    ) {
        match order {
            Of::Station(order) => self.station.send(order),
            Of::AccessPoint(order) => give_access_point(self.access_point, order),
        }
    }
}
