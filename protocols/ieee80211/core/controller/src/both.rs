//! A station and an access point of one radio: each has its side, as alone, and what one is to know of the
//! other is asked here.
//!
//! The two agree by the arbiter, which keeps the channel. The station has it for a whole attempt, so a network
//! that is wanted meanwhile comes up between two attempts: the first time behind the end of the first one.
//! Joined, the station names the channel; not joined, the network has its own, while the station goes on.

use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_values::Instant;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_lower_mac::{BssChannel, Ieee80211Capabilities, VifRole};
use oer_protocols_ieee80211_core_arbiter::{Arbiter, ArbiterAction, ArbiterEnd, MoveOrder};
use oer_protocols_ieee80211_core_datapath::engine::Readers;
use oer_protocols_ieee80211_core_installation::Unreached;
use oer_protocols_ieee80211_core_roles_ap::machine::{AccessPointTypes, ApDrop};
use oer_protocols_ieee80211_core_roles_ap::profile::{ApProfile, ApServes};
use oer_protocols_ieee80211_core_roles_sta::events::StaEvent;
use oer_protocols_ieee80211_core_roles_sta::machine::{
    StaProfile, StaProfileRefused, StaRxError, StaTypes,
};

use crate::access_point::{AccessPointAlone, AccessPointFailure, AccessPointUnit};
use crate::failing::RadioFailure;
use crate::station::{StationAlone, StationUnit};
use crate::{
    AllHome, Arbitrated, Controller, Lent, On, PortChannel, Roles, Sealed, Stays, Step, Wants,
};

/// Of the station, or of the access point.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Of<S, A> {
    Station(S),
    AccessPoint(A),
}

/// Of each.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Each<S, A> {
    pub station: S,
    pub access_point: A,
}

/// What came for the two.
pub enum BothUnit<'u, M> {
    /// A frame, with who reads it.
    Frame {
        readers: Readers,
        frame: &'u [u8],
        meta: M,
    },
    /// Data to our access point of an address without a link.
    Stranger(IndividualAddress),
}

/// Why a frame changed nothing: who was to read it dropped it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BothDropped<S> {
    Station(StaRxError<S>),
    AccessPoint(ApDrop),
    /// Each of the two.
    Each(StaRxError<S>, ApDrop),
}

/// A radio with a station and an access point.
pub struct Both<
    'r,
    'p,
    'id,
    S: StaTypes,
    T: AccessPointTypes,
    K: Ieee80211Capabilities,
    const CLIENTS: usize,
    const EXCHANGES: usize,
> {
    station: StationAlone<'r, 'id, S, BssChannel<K>>,
    access_point:
        AccessPointAlone<'r, 'p, 'id, T, K, S::RxMeta, S::ArbiterPath, CLIENTS, EXCHANGES>,
}

type Sta<'r, 'id, S, K> = StationAlone<'r, 'id, S, BssChannel<K>>;
type Ap<'r, 'p, 'id, S, T, K, const CLIENTS: usize, const EXCHANGES: usize> = AccessPointAlone<
    'r,
    'p,
    'id,
    T,
    K,
    <S as StaTypes>::RxMeta,
    <S as StaTypes>::ArbiterPath,
    CLIENTS,
    EXCHANGES,
>;

impl<
    S: StaTypes,
    T: AccessPointTypes,
    K: Ieee80211Capabilities,
    const CLIENTS: usize,
    const EXCHANGES: usize,
> Sealed for Both<'_, '_, '_, S, T, K, CLIENTS, EXCHANGES>
{
}

impl<
    'r,
    'p,
    'id,
    S: StaTypes,
    T: AccessPointTypes,
    K: Ieee80211Capabilities,
    const CLIENTS: usize,
    const EXCHANGES: usize,
> Roles<'id> for Both<'r, 'p, 'id, S, T, K, CLIENTS, EXCHANGES>
{
    type Parts = Each<
        <Sta<'r, 'id, S, K> as Roles<'id>>::Parts,
        <Ap<'r, 'p, 'id, S, T, K, CLIENTS, EXCHANGES> as Roles<'id>>::Parts,
    >;
    type Channel = BssChannel<K>;
    type ArbiterPath = S::ArbiterPath;
    type Ask = Of<
        <Sta<'r, 'id, S, K> as Roles<'id>>::Ask,
        <Ap<'r, 'p, 'id, S, T, K, CLIENTS, EXCHANGES> as Roles<'id>>::Ask,
    >;
    type Refused = Of<
        <Sta<'r, 'id, S, K> as Roles<'id>>::Refused,
        <Ap<'r, 'p, 'id, S, T, K, CLIENTS, EXCHANGES> as Roles<'id>>::Refused,
    >;
    type Permissions = Each<
        <Sta<'r, 'id, S, K> as Roles<'id>>::Permissions,
        <Ap<'r, 'p, 'id, S, T, K, CLIENTS, EXCHANGES> as Roles<'id>>::Permissions,
    >;
    type Told = Of<
        <Sta<'r, 'id, S, K> as Roles<'id>>::Told,
        <Ap<'r, 'p, 'id, S, T, K, CLIENTS, EXCHANGES> as Roles<'id>>::Told,
    >;
    type Order = Of<
        <Sta<'r, 'id, S, K> as Roles<'id>>::Order,
        <Ap<'r, 'p, 'id, S, T, K, CLIENTS, EXCHANGES> as Roles<'id>>::Order,
    >;
    type Ended = Of<
        <Sta<'r, 'id, S, K> as Roles<'id>>::Ended,
        <Ap<'r, 'p, 'id, S, T, K, CLIENTS, EXCHANGES> as Roles<'id>>::Ended,
    >;
    type Unit<'u> = BothUnit<'u, S::RxMeta>;
    type Dropped<E> = BothDropped<E>;
    type Operation<'a>
        = Of<
        <Sta<'r, 'id, S, K> as Roles<'id>>::Operation<'a>,
        <Ap<'r, 'p, 'id, S, T, K, CLIENTS, EXCHANGES> as Roles<'id>>::Operation<'a>,
    >
    where
        Self: 'a;
    type Completion = Of<
        <Sta<'r, 'id, S, K> as Roles<'id>>::Completion,
        <Ap<'r, 'p, 'id, S, T, K, CLIENTS, EXCHANGES> as Roles<'id>>::Completion,
    >;
    /// The access point has none.
    type Event = StaEvent;
    type Permits = Each<
        <Sta<'r, 'id, S, K> as Roles<'id>>::Permits,
        <Ap<'r, 'p, 'id, S, T, K, CLIENTS, EXCHANGES> as Roles<'id>>::Permits,
    >;

    fn of(parts: Self::Parts) -> Self {
        Self {
            station: Roles::of(parts.station),
            access_point: Roles::of(parts.access_point),
        }
    }

    fn permissions(&self) -> Self::Permissions {
        Each {
            station: self.station.permissions(),
            access_point: self.access_point.permissions(),
        }
    }

    fn command(&mut self, ask: Self::Ask, life: Stays) -> Result<(), Self::Refused> {
        match ask {
            Of::Station(ask) => self.station.command(ask, life).map_err(Of::Station),
            Of::AccessPoint(ask) => self
                .access_point
                .command(ask, life)
                .map_err(Of::AccessPoint),
        }
    }

    fn goes_down(&mut self) {
        self.station.goes_down();
        self.access_point.goes_down();
    }

    fn ended(&mut self, now: Instant, ended: Self::Ended, events: &mut impl EventSink<StaEvent>) {
        match ended {
            Of::Station(ended) => self.station.ended(now, ended, events),
            Of::AccessPoint(ended) => self.access_point.ended(now, ended, &mut ()),
        }
    }

    fn arbitrated(
        &mut self,
        now: Instant,
        action: ArbiterAction<'id, BssChannel<K>, S::ArbiterPath>,
        arbiter: &mut Arbiter<'id, BssChannel<K>, S::ArbiterPath>,
        events: &mut impl EventSink<StaEvent>,
    ) -> Arbitrated<PortChannel<BssChannel<K>>> {
        match action {
            ArbiterAction::AccessPoint(_) | ArbiterAction::Move(MoveOrder::Bss { .. }) => {
                self.access_point.arbitrated(now, action, arbiter, &mut ())
            }
            ArbiterAction::Station(_)
            | ArbiterAction::Move(
                MoveOrder::Home { .. } | MoveOrder::Widens { .. } | MoveOrder::Absence { .. },
            ) => self.station.arbitrated(now, action, arbiter, events),
        }
    }

    fn receive<E: Engines, R: RandomSource>(
        &mut self,
        now: Instant,
        unit: BothUnit<'_, S::RxMeta>,
        lent: Lent<'_, E, R>,
        events: &mut impl EventSink<StaEvent>,
    ) -> Result<(), BothDropped<E::Stop>> {
        let (readers, frame, meta) = match unit {
            BothUnit::Frame {
                readers,
                frame,
                meta,
            } => (readers, frame, meta),
            BothUnit::Stranger(address) => {
                let stranger = AccessPointUnit::Stranger(address);
                let taken = self.access_point.receive(now, stranger, lent, &mut ());
                return taken.map_err(BothDropped::AccessPoint);
            }
        };
        let Lent { engines, random } = lent;
        let station = StationUnit { frame, meta };
        let access_point = AccessPointUnit::Frame { frame, meta };
        let lent = Lent {
            engines: &mut *engines,
            random: &mut *random,
        };
        if readers == Readers::One(VifRole::AccessPoint) {
            let taken = self.access_point.receive(now, access_point, lent, &mut ());
            return taken.map_err(BothDropped::AccessPoint);
        }
        let heard = self.station.receive(now, station, lent, events);
        if readers == Readers::One(VifRole::Station) {
            return heard.map_err(BothDropped::Station);
        }
        let taken = self
            .access_point
            .receive(now, access_point, Lent { engines, random }, &mut ());
        match (heard, taken) {
            (Err(station), Err(access_point)) => Err(BothDropped::Each(station, access_point)),
            (Ok(()), _) | (_, Ok(())) => Ok(()),
        }
    }

    fn computed<E: Engines, R: RandomSource>(
        &mut self,
        now: Instant,
        completion: Self::Completion,
        lent: Lent<'_, E, R>,
        events: &mut impl EventSink<StaEvent>,
    ) {
        match completion {
            Of::Station(completion) => self.station.computed(now, completion, lent, events),
            Of::AccessPoint(completion) => {
                self.access_point.computed(now, completion, lent, &mut ());
            }
        }
    }

    fn due(&mut self, now: Instant, events: &mut impl EventSink<StaEvent>) {
        self.station.due(now, events);
        self.access_point.due(now, &mut ());
    }

    fn deadline(&self) -> Option<Instant> {
        [self.station.deadline(), self.access_point.deadline()]
            .into_iter()
            .flatten()
            .min()
    }

    fn not_started(&mut self, now: Instant, on: On, why: Unreached) {
        let beside = self.station.attempts();
        self.station.not_started(now, on, why);
        self.access_point
            .radio_failed(now, on, AccessPointFailure::Radio(why), beside);
    }

    fn radio_off(&mut self, why: RadioFailure) {
        self.station.radio_off(why);
        self.access_point.radio_off(why);
    }

    fn run_over(
        &mut self,
        now: Instant,
        on: On,
        by: ArbiterEnd,
        arbiter: &mut Arbiter<'id, BssChannel<K>, S::ArbiterPath>,
    ) {
        let beside = self.station.attempts();
        self.station.run_over(now, on, by, arbiter);
        self.access_point.is_over(now, on, by, beside);
    }

    fn wants(&self) -> Wants<BssChannel<K>> {
        match (self.station.wants(), self.access_point.wants()) {
            // What is out of either is waited for.
            (Wants::Out, _) | (_, Wants::Out) => Wants::Out,
            // The station's network is where both go, or its attempt is first.
            (Wants::Run(on), _) | (_, Wants::Run(on)) => Wants::Run(on),
            (Wants::Enough, _) | (_, Wants::Enough) => Wants::Enough,
            (Wants::Gone(station), Wants::Gone(access_point)) => {
                Wants::Gone(AllHome::of_both(station, access_point))
            }
            (Wants::Nothing, _) | (_, Wants::Nothing) => Wants::Nothing,
        }
    }

    fn step<E: Engines, R: RandomSource>(
        &mut self,
        now: Instant,
        on: On,
        arbiter: &mut Arbiter<'id, BssChannel<K>, S::ArbiterPath>,
        lent: Lent<'_, E, R>,
        events: &mut impl EventSink<StaEvent>,
    ) -> Step<Self::Order, Self::Told, Self::Operation<'_>> {
        let Self {
            station,
            access_point,
        } = self;
        let Lent { engines, random } = lent;
        let lent = Lent {
            engines: &mut *engines,
            random: &mut *random,
        };
        match station.step(now, on, arbiter, lent, events) {
            Step::Orders(order) => return Step::Orders(Of::Station(order)),
            Step::Tells(told) => return Step::Tells(Of::Station(told)),
            Step::Computes(operation) => return Step::Computes(Of::Station(operation)),
            Step::Again => return Step::Again,
            Step::Rests => {}
        }
        match access_point.steps(now, on, arbiter, Lent { engines, random }) {
            Step::Orders(order) => Step::Orders(Of::AccessPoint(order)),
            Step::Tells(told) => Step::Tells(Of::AccessPoint(told)),
            Step::Computes(operation) => Step::Computes(Of::AccessPoint(operation)),
            Step::Again => Step::Again,
            Step::Rests => Step::Rests,
        }
    }

    fn begins_anew(&mut self) {
        self.station.begins_anew();
        self.access_point.begins_anew();
    }

    fn begins_no_more(&mut self) {
        self.station.begins_no_more();
        self.access_point.begins_no_more();
    }

    fn gives(&mut self) -> Option<Self::Permits> {
        // Both are ready: the release was asked by the proof of the two.
        Some(Each {
            station: self.station.gives()?,
            access_point: self.access_point.gives()?,
        })
    }
}

impl<
    'id,
    S: StaTypes,
    T: AccessPointTypes,
    K: Ieee80211Capabilities,
    L,
    D,
    const CLIENTS: usize,
    const EXCHANGES: usize,
> Controller<'_, 'id, Both<'_, '_, 'id, S, T, K, CLIENTS, EXCHANGES>, L, D>
{
    /// Name the network that the station joins next.
    ///
    /// # Errors
    ///
    /// As of a station alone: the profile comes back.
    #[expect(
        clippy::result_large_err,
        reason = "a refused profile returns by value so its secrets stay with their owner"
    )]
    pub fn set_station_profile(
        &mut self,
        profile: StaProfile<K>,
    ) -> Result<(), StaProfileRefused<K>> {
        self.roles.station.names(profile)
    }

    /// Name the network that the access point serves next.
    ///
    /// # Errors
    ///
    /// As of an access point alone.
    pub fn set_access_point_profile(
        &mut self,
        profile: &ApProfile<CLIENTS>,
    ) -> Result<(), ApServes> {
        self.roles.access_point.names(profile)
    }
}
