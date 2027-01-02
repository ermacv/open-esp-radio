//! The station's side: what the application wants of it, its attempts by the policy, and what is asked of
//! its machine for that.
//!
//! The application's Connect is not the machine's: it ends once, as a link stands, as the policy has no
//! attempt left, or as another command replaces it, and each attempt between is a Connect of the
//! machine's.

use oer_portable_crypto_contracts_engine::curve::{Completion, Operation};
use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_portable_memory_placement::Occupied;
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_contracts_lower_mac::InstanceChannel;
use oer_protocols_ieee80211_core_arbiter::{
    Arbiter, ArbiterAction, ArbiterEnd, LeaveReason, MoveDone, MoveOrder,
};
use oer_protocols_ieee80211_core_datapath::engine::{StationCommand, StationEnd};
use oer_protocols_ieee80211_core_installation::Unreached;
use oer_protocols_ieee80211_core_installation::mover::{Move, Window};
use oer_protocols_ieee80211_core_roles_sta::association::HeDemand;
use oer_protocols_ieee80211_core_roles_sta::events::StaEvent;
use oer_protocols_ieee80211_core_roles_sta::machine::{
    AirStands, BackgroundScanEnd, BeaconsStand, CommandRefusal, ConnectCommand, DisconnectCommand,
    GivenNetwork, OfALink, PermitsAt, ScanCommand, StaAction, StaCommandCredit, StaCommandCredits,
    StaCommandOutcome, StaCommandPermission, StaCommandTerminal, StaDisconnectReason,
    StaFinalOutput, StaInput, StaLent, StaNotice, StaProfile, StaRxError, StaTypes, Station,
    StationPermits,
};
use oer_protocols_ieee80211_core_security_rsn::sae::station::StationAsker;
use oer_protocols_ieee80211_core_upper_mac::phy_mode::PhyMode;
use oer_protocols_ieee80211_wire::address::Bssid;
use oer_protocols_ieee80211_wire::channel::Channel;
use oer_protocols_ieee80211_wire::security::LinkSecurity;

use crate::access_point::Beside;
use crate::failing::RadioFailure;
use crate::permission::{Asked, Permission, kind};
use crate::retry::{Failed, RetryPolicy, Tries, Wish};
use crate::{
    AllHome, Arbitrated, Lent, On, PortChannel, Roles, Sealed, Stays, Step, Wants, stays, widens,
};

/// The application's policy of a station's attempts.
#[derive(Clone, Copy, Debug)]
pub struct StationPolicy {
    /// What failed, and what follows a failure.
    pub retry: &'static RetryPolicy,
    /// The pause behind a link that stood and is over.
    pub behind_a_link: Duration,
}

/// What the application asks of a station.
#[must_use = "a command holds its permission"]
#[derive(Debug)]
pub enum StationAsk<'a, 'id, K> {
    /// It is to be linked to this network. What it has is a copy.
    Connect(Permission<'id, kind::Connect>, &'a StaProfile<K>),
    /// It is to have no link and to seek none. It is taken in every state.
    Disconnect(Permission<'id, kind::Disconnect>),
    /// A linked one is to look at every channel of its list.
    Scan(Permission<'id, kind::Scan>),
}

/// A command of a station by its kind, with the permission that it was asked by.
#[must_use = "it holds a permission"]
#[derive(Debug)]
pub enum StationAsked<'id> {
    Connect(Permission<'id, kind::Connect>),
    Disconnect(Permission<'id, kind::Disconnect>),
    Scan(Permission<'id, kind::Scan>),
}

/// Its permissions, as its controller is made.
#[must_use = "the application asks by them alone"]
#[derive(Debug)]
pub struct StationPermissions<'id> {
    pub connect: Permission<'id, kind::Connect>,
    pub disconnect: Permission<'id, kind::Disconnect>,
    pub scan: Permission<'id, kind::Scan>,
}

/// A command that was not taken: it comes back, and nothing changed.
#[must_use = "the refused command holds its permission"]
#[derive(Debug)]
pub struct StationRefused<'id> {
    pub ask: StationAsked<'id>,
    pub why: StationRefusal,
}

/// Why it was not.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StationRefusal {
    /// The station is linked already.
    Linked,
    /// It has no link to scan beside.
    NotLinked,
    /// The controller shuts down.
    ShutsDown,
}

/// A frame that is the station's, with what the port says of it.
pub struct StationUnit<'u, M> {
    pub frame: &'u [u8],
    pub meta: M,
}

/// A link that stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Link {
    pub bssid: Bssid,
    pub channel: Channel,
    pub phy: PhyMode,
    /// Whether the station meets what the network asks of its members with HE.
    pub demand: HeDemand,
    /// How it is protected: by which of the two a network of WPA2 and WPA3 was joined.
    pub security: LinkSecurity,
}

/// Why an attempt failed, or a link is over.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StationFailure {
    /// The radio did not start.
    Radio(Unreached),
    /// The radio failed so often that it is off; the last time so. The next Connect makes its whole start.
    RadioOff(RadioFailure),
    /// What the station's machine said. A run that ended by itself is
    /// [`StaDisconnectReason::Arbiter`]`(`[`LeaveReason::PortFailed`]`)`.
    Station(StaDisconnectReason),
    /// The machine did not take the attempt.
    NotTaken(CommandRefusal),
}

/// What a Connect came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Connected {
    /// A link stands.
    Linked(Link),
    /// The policy has no attempt left; the last one ended so.
    GivenUp(StationFailure),
    /// Another command took its place.
    Replaced,
}

/// What the application is told of a station.
#[must_use = "an end holds a permission"]
#[derive(Debug)]
pub enum StationTold<'id> {
    /// Its Connect ended.
    Connected(Permission<'id, kind::Connect>, Connected),
    /// Its Disconnect ended: the station has no link.
    Disconnected(Permission<'id, kind::Disconnect>),
    /// Its scan ended: at its last channel, or why before it.
    Scanned(Permission<'id, kind::Scan>, Option<BackgroundScanEnd>),
    /// The policy brought a link back.
    Linked(Link),
    /// The link is over, and the policy makes another from then on.
    Interrupted { why: StationFailure, again: Instant },
    /// An attempt to make a link failed, and the policy makes another from then on.
    Failed { why: StationFailure, again: Instant },
    /// The network of the link says that each of its access points has WPA3: the station takes its
    /// pre-shared key there no more, whoever connects to the same network again. Who keeps the network keeps
    /// `StaSecurity::Wpa3` of it from now on.
    TransitionOver,
    /// The station goes to another network, of which that was not said.
    TransitionUnsaid,
    /// The beacons of the link are read so from now on ([`BeaconsStand`]); a new link's are open until it is said.
    Beacons(BeaconsStand),
    /// The link's network has its channel so from now on ([`AirStands`]); a new link's is open until it is said.
    Air(AirStands),
    /// The station is given up, and no command waited for it.
    Down { why: StationFailure },
}

/// The machine's credit of a kind: here while the machine is asked nothing of it.
enum Credit<C> {
    Home(C),
    Asked,
}

impl<C> Credit<C> {
    fn take(&mut self) -> Option<C> {
        match core::mem::replace(self, Self::Asked) {
            Self::Home(credit) => Some(credit),
            Self::Asked => None,
        }
    }
}

/// Where the machine stands, with the credit of its Connect, which is out while it joins alone.
enum Stands<C> {
    /// It has no link and seeks none.
    Idle(C),
    /// An attempt is out.
    Joins,
    /// The attempt failed, and the machine leaves.
    Fails(C),
    Linked(C),
    /// The link is over, and the machine leaves.
    Leaves(C),
    /// Taken out for one step, which puts the next.
    Out,
}

/// The machine from one run of the radio to the next.
enum Life<T: StaTypes, K: 'static> {
    /// It serves the present run or is ready for the next one.
    Lives,
    /// Its run is over, and what it owes of it is told.
    Ends,
    /// Nothing of that run is left, and its permits are here: it begins anew by them, or never again.
    Rests(StationPermits<T, K>),
}

/// What failed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Was {
    Attempt,
    /// A link that stood.
    Link,
}

/// What is told next beside the ends of commands.
enum Owes {
    Nothing,
    Tells(News),
}

/// What was said of the transition of the station's network, and told.
#[derive(Clone, Copy)]
enum Transition {
    /// Nothing, as the application knows.
    Unsaid,
    /// It is over, which is yet to be told.
    OverOwed,
    /// It is, and that was told.
    Over,
    /// Another network took the place of one that the application was told that of.
    UnsaidOwed,
}

/// Whether the application is yet to be told how something of the link stands.
enum NewsOf<T> {
    Owed(T),
    Told,
}

impl<T> NewsOf<T> {
    /// It is told now.
    fn told(&mut self) -> Option<T> {
        match core::mem::replace(self, Self::Told) {
            Self::Owed(stands) => Some(stands),
            Self::Told => None,
        }
    }
}

enum News {
    Linked(Link),
    Interrupted { why: StationFailure, again: Instant },
    Failed { why: StationFailure, again: Instant },
    Down { why: StationFailure },
}

type ConnectCredit<'id, T> =
    StaCommandCredit<'id, <T as StaTypes>::ConfigurationPath, ConnectCommand>;
type DisconnectCredit<'id, T> =
    StaCommandCredit<'id, <T as StaTypes>::ConfigurationPath, DisconnectCommand>;
type ScanCredit<'id, T> = StaCommandCredit<'id, <T as StaTypes>::ConfigurationPath, ScanCommand>;

/// What a station's side is made of.
pub struct StationParts<'r, 'id, T: StaTypes, C: InstanceChannel> {
    pub machine: Occupied<'r, Station<'r, 'id, T, C>>,
    /// Those that the machine was built with.
    pub credits: StaCommandCredits<'id, T::ConfigurationPath>,
    pub policy: StationPolicy,
}

/// A radio with a station alone.
pub struct StationAlone<'r, 'id, T: StaTypes, C: InstanceChannel> {
    machine: Occupied<'r, Station<'r, 'id, T, C>>,
    side: Side<'id, T, C>,
}

/// What the controller holds of a station beside its machine.
struct Side<'id, T: StaTypes, C: InstanceChannel> {
    policy: StationPolicy,
    wish: Wish<StaProfile<C::Caps>>,
    stands: Stands<ConnectCredit<'id, T>>,
    disconnects: Credit<DisconnectCredit<'id, T>>,
    scans: Credit<ScanCredit<'id, T>>,
    life: Life<T, C::Caps>,
    connect: Asked<'id, kind::Connect, Connected>,
    disconnect: Asked<'id, kind::Disconnect, ()>,
    scan: Asked<'id, kind::Scan, Option<BackgroundScanEnd>>,
    owes: Owes,
    transition: Transition,
    /// How its beacons are read.
    beacons: NewsOf<BeaconsStand>,
    /// How its network has the channel.
    air: NewsOf<AirStands>,
}

impl<'r, 'id, T: StaTypes, C: InstanceChannel> StationAlone<'r, 'id, T, C> {
    /// Whether it is at an attempt, for an access point beside it.
    pub(crate) const fn attempts(&self) -> Beside {
        match (&self.side.stands, &self.side.wish) {
            (Stands::Joins, _) | (Stands::Idle(_), Wish::Up { at: Tries::Now, .. }) => {
                Beside::Attempts
            }
            (
                Stands::Idle(_)
                | Stands::Fails(_)
                | Stands::Linked(_)
                | Stands::Leaves(_)
                | Stands::Out,
                Wish::Down | Wish::Up { .. },
            ) => Beside::Rests,
        }
    }

    /// What a finished machine owes of its run, one at a time.
    fn over(&mut self, now: Instant, on: On) -> bool {
        match self.machine.poll_output() {
            Some(StaFinalOutput::CommandCompleted(terminal)) => self.side.completed(terminal),
            Some(StaFinalOutput::Notify(notice)) => self.side.noticed(now, on, notice),
            Some(StaFinalOutput::Permits(permits)) => self.side.life = Life::Rests(permits),
            None => return false,
        }
        true
    }

    /// Ask the machine for what the wish needs now, and end what needs nothing of it. Whether anything
    /// changed.
    fn asks(&mut self, now: Instant, on: On) -> bool {
        // What the station has no link for ends with it.
        if self.side.scan.awaits()
            && let Credit::Home(_) = self.side.scans
            && !matches!(self.side.stands, Stands::Linked(_))
        {
            let why = BackgroundScanEnd::LinkEnded(StaDisconnectReason::Requested);
            self.side.scan.ends(Some(why));
            return true;
        }
        if self.side.disconnect.awaits() && matches!(self.side.stands, Stands::Idle(_)) {
            self.side.disconnect.ends(());
            return true;
        }
        let (On::Runs, Life::Lives) = (on, &self.side.life) else {
            return false;
        };
        match (&self.side.stands, &self.side.wish) {
            (Stands::Joins | Stands::Linked(_), Wish::Down) => self.asks_to_leave(now),
            (Stands::Idle(_), Wish::Up { at: Tries::Now, .. }) => {
                self.asks_to_join(now, on);
                true
            }
            (Stands::Linked(_), Wish::Up { .. }) if self.side.scan.awaits() => {
                self.asks_to_scan(now)
            }
            (
                Stands::Idle(_)
                | Stands::Joins
                | Stands::Fails(_)
                | Stands::Linked(_)
                | Stands::Leaves(_)
                | Stands::Out,
                Wish::Down | Wish::Up { .. },
            ) => false,
        }
    }

    fn asks_to_join(&mut self, now: Instant, on: On) {
        let Self { machine, side } = self;
        let Wish::Up { network, .. } = &side.wish else {
            return;
        };
        let Stands::Idle(credit) = core::mem::replace(&mut side.stands, Stands::Out) else {
            return;
        };
        side.stands = match machine.connect(now, 0, credit, network) {
            Ok(GivenNetwork::TheSame) => Stands::Joins,
            Ok(GivenNetwork::Another) => {
                side.transition = match side.transition {
                    Transition::Over | Transition::UnsaidOwed => Transition::UnsaidOwed,
                    Transition::Unsaid | Transition::OverOwed => Transition::Unsaid,
                };
                Stands::Joins
            }
            Err(refused) => {
                let (_, StaCommandPermission::Connect(credit)) = refused.request.into_parts()
                else {
                    return;
                };
                side.stands = Stands::Idle(credit);
                side.failed(
                    now,
                    on,
                    StationFailure::NotTaken(refused.reason),
                    Was::Attempt,
                );
                return;
            }
        };
    }

    /// Whether it was asked: a machine that leaves by itself is not.
    fn asks_to_leave(&mut self, now: Instant) -> bool {
        let Some(credit) = self.side.disconnects.take() else {
            return false;
        };
        let Err(refused) = self.machine.command(now, 0, OfALink::Disconnect(credit)) else {
            return true;
        };
        if let (_, StaCommandPermission::Disconnect(credit)) = refused.request.into_parts() {
            self.side.disconnects = Credit::Home(credit);
        }
        if let Stands::Linked(credit) = core::mem::replace(&mut self.side.stands, Stands::Out) {
            self.side.stands = Stands::Leaves(credit);
            true
        } else {
            self.side.stands = Stands::Joins;
            false
        }
    }

    fn asks_to_scan(&mut self, now: Instant) -> bool {
        let Some(credit) = self.side.scans.take() else {
            return false;
        };
        if let Err(refused) = self
            .machine
            .command(now, 0, OfALink::BackgroundScan(credit))
        {
            if let (_, StaCommandPermission::BackgroundScan(credit)) = refused.request.into_parts()
            {
                self.side.scans = Credit::Home(credit);
            }
            let why = BackgroundScanEnd::LinkEnded(StaDisconnectReason::Requested);
            self.side.scan.ends(Some(why));
        }
        true
    }
}

impl<'id, T: StaTypes, C: InstanceChannel> Side<'id, T, C> {
    /// An attempt failed, or the link that stood is over.
    fn failed(&mut self, now: Instant, on: On, why: StationFailure, was: Was) {
        let own = match was {
            Was::Attempt => None,
            Was::Link => Some(self.policy.behind_a_link),
        };
        match self.wish.failed(now, on, self.policy.retry, own) {
            Failed::Again(again) if was == Was::Link => {
                self.owes = Owes::Tells(News::Interrupted { why, again });
            }
            Failed::Again(again) => self.owes = Owes::Tells(News::Failed { why, again }),
            Failed::GivenUp => self.given_up(why),
            Failed::Counted => {}
        }
    }

    /// Nobody wants the station any more, and that is told: as the end of a Connect that waits, or by itself.
    fn given_up(&mut self, why: StationFailure) {
        if self.connect.awaits() {
            self.connect.ends(Connected::GivenUp(why));
        } else {
            self.owes = Owes::Tells(News::Down { why });
        }
    }

    /// The end of a command of the machine's.
    fn completed(&mut self, terminal: StaCommandTerminal<'id, T::ConfigurationPath>) {
        let StaCommandTerminal { request, outcome } = terminal;
        let (_, permission) = request.into_parts();
        match permission {
            StaCommandPermission::Connect(credit) => {
                self.stands = match outcome {
                    StaCommandOutcome::Connected {
                        bssid,
                        channel,
                        phy,
                        demand,
                        security,
                    } => {
                        let link = Link {
                            bssid,
                            channel,
                            phy,
                            demand,
                            security,
                        };
                        self.wish.runs();
                        if self.connect.awaits() {
                            self.connect.ends(Connected::Linked(link));
                        } else if !self.wish.is_down() {
                            self.owes = Owes::Tells(News::Linked(link));
                        } else {
                            // It is to go: nobody is told of a link that nobody wants.
                        }
                        Stands::Linked(credit)
                    }
                    StaCommandOutcome::ConnectFailed(_)
                    | StaCommandOutcome::Disconnected(_)
                    | StaCommandOutcome::BackgroundScan { .. } => Stands::Fails(credit),
                };
            }
            StaCommandPermission::BackgroundScan(credit) => {
                self.scans = Credit::Home(credit);
                let end = match outcome {
                    StaCommandOutcome::BackgroundScan { interrupted } => interrupted,
                    StaCommandOutcome::ConnectFailed(why)
                    | StaCommandOutcome::Disconnected(why) => {
                        Some(BackgroundScanEnd::LinkEnded(why))
                    }
                    StaCommandOutcome::Connected { .. } => None,
                };
                self.scan.ends(end);
            }
            StaCommandPermission::Disconnect(credit) => {
                self.disconnects = Credit::Home(credit);
            }
        }
    }

    /// The machine said what became of its network.
    fn noticed(&mut self, now: Instant, on: On, notice: StaNotice) {
        let why = match notice {
            StaNotice::Disconnected(why) => why,
            // The end of the Connect says it, behind this.
            StaNotice::Connected { .. } => return,
            StaNotice::TransitionOver => {
                self.transition = Transition::OverOwed;
                return;
            }
            StaNotice::Beacons(stand) => {
                self.beacons = NewsOf::Owed(stand);
                return;
            }
            StaNotice::Air(stands) => {
                self.air = NewsOf::Owed(stands);
                return;
            }
        };
        let was = match core::mem::replace(&mut self.stands, Stands::Out) {
            Stands::Linked(credit) | Stands::Leaves(credit) => {
                self.stands = Stands::Idle(credit);
                Was::Link
            }
            Stands::Fails(credit) | Stands::Idle(credit) => {
                self.stands = Stands::Idle(credit);
                Was::Attempt
            }
            other @ (Stands::Joins | Stands::Out) => {
                self.stands = other;
                return;
            }
        };
        // What was not told yet of a link that is over is no news.
        self.beacons = NewsOf::Told;
        self.air = NewsOf::Told;
        // What the application asked for is no failure, though it may want another link by now.
        if why != StaDisconnectReason::Requested {
            self.failed(now, on, StationFailure::Station(why), was);
        }
    }

    /// Whatever is told next.
    fn tells(&mut self) -> Option<StationTold<'id>> {
        if let Some((permission, end)) = self.connect.told() {
            return Some(StationTold::Connected(permission, end));
        }
        if let Some((permission, end)) = self.scan.told() {
            return Some(StationTold::Scanned(permission, end));
        }
        if let Some((permission, ())) = self.disconnect.told() {
            return Some(StationTold::Disconnected(permission));
        }
        match core::mem::replace(&mut self.owes, Owes::Nothing) {
            // Behind the link that it came by.
            Owes::Nothing => match self.transition {
                Transition::OverOwed => {
                    self.transition = Transition::Over;
                    Some(StationTold::TransitionOver)
                }
                Transition::UnsaidOwed => {
                    self.transition = Transition::Unsaid;
                    Some(StationTold::TransitionUnsaid)
                }
                Transition::Unsaid | Transition::Over => {
                    let beacons = self.beacons.told().map(StationTold::Beacons);
                    beacons.or_else(|| self.air.told().map(StationTold::Air))
                }
            },
            Owes::Tells(News::Linked(link)) => Some(StationTold::Linked(link)),
            Owes::Tells(News::Interrupted { why, again }) => {
                Some(StationTold::Interrupted { why, again })
            }
            Owes::Tells(News::Failed { why, again }) => Some(StationTold::Failed { why, again }),
            Owes::Tells(News::Down { why }) => Some(StationTold::Down { why }),
        }
    }
}

impl<T: StaTypes, C: InstanceChannel> Sealed for StationAlone<'_, '_, T, C> {}

impl<'r, 'id, T: StaTypes, C: InstanceChannel> Roles<'id> for StationAlone<'r, 'id, T, C> {
    type Parts = StationParts<'r, 'id, T, C>;
    type Channel = C;
    type ArbiterPath = T::ArbiterPath;
    type Ask<'a> = StationAsk<'a, 'id, C::Caps>;
    type Refused = StationRefused<'id>;
    type Permissions = StationPermissions<'id>;
    type Told = StationTold<'id>;
    type Order = StationCommand<T::Ticket, T::Block, C::Caps>;
    type Ended = StationEnd<T::Ticket, T::Block, C::Caps>;
    type Unit<'u> = StationUnit<'u, T::RxMeta>;
    type Dropped<S> = StaRxError<S>;
    type Operation<'a>
        = (Operation<'a, StationAsker>, T::Curve)
    where
        Self: 'a;
    type Completion = (Completion<StationAsker>, T::Curve);
    type Event = StaEvent;
    type Permits = StationPermits<T, C::Caps>;

    fn of(parts: Self::Parts) -> Self {
        let StationParts {
            machine,
            credits,
            policy,
        } = parts;
        Self {
            machine,
            side: Side {
                policy,
                wish: Wish::Down,
                stands: Stands::Idle(credits.connect),
                disconnects: Credit::Home(credits.disconnect),
                scans: Credit::Home(credits.scan),
                life: Life::Lives,
                connect: Asked::Nothing,
                disconnect: Asked::Nothing,
                scan: Asked::Nothing,
                owes: Owes::Nothing,
                transition: Transition::Unsaid,
                beacons: NewsOf::Told,
                air: NewsOf::Told,
            },
        }
    }

    fn permissions(&self) -> StationPermissions<'id> {
        StationPermissions {
            connect: Permission::new(),
            disconnect: Permission::new(),
            scan: Permission::new(),
        }
    }

    fn command(&mut self, ask: Self::Ask<'_>, life: Stays) -> Result<(), StationRefused<'id>> {
        let linked = matches!(self.side.stands, Stands::Linked(_)) && !self.side.wish.is_down();
        let why = match &ask {
            _ if life == Stays::ShutsDown => Some(StationRefusal::ShutsDown),
            StationAsk::Connect(..) if linked => Some(StationRefusal::Linked),
            StationAsk::Scan(_) if !linked => Some(StationRefusal::NotLinked),
            StationAsk::Connect(..) | StationAsk::Disconnect(_) | StationAsk::Scan(_) => None,
        };
        if let Some(why) = why {
            let ask = match ask {
                StationAsk::Connect(permission, _) => StationAsked::Connect(permission),
                StationAsk::Disconnect(permission) => StationAsked::Disconnect(permission),
                StationAsk::Scan(permission) => StationAsked::Scan(permission),
            };
            return Err(StationRefused { ask, why });
        }
        match ask {
            StationAsk::Connect(permission, network) => {
                self.side.connect.asks(permission);
                self.side.wish = Wish::up(network.duplicate());
            }
            StationAsk::Disconnect(permission) => {
                self.side.disconnect.asks(permission);
                self.goes_down();
            }
            StationAsk::Scan(permission) => self.side.scan.asks(permission),
        }
        Ok(())
    }

    fn goes_down(&mut self) {
        self.side.connect.ends(Connected::Replaced);
        self.side.wish = Wish::Down;
    }

    fn ended(&mut self, now: Instant, ended: Self::Ended, events: &mut impl EventSink<StaEvent>) {
        self.machine.input(now, StaInput::Ended(ended), events);
    }

    fn arbitrated(
        &mut self,
        now: Instant,
        action: ArbiterAction<'id, C, T::ArbiterPath>,
        _: &mut Arbiter<'id, C, T::ArbiterPath>,
        events: &mut impl EventSink<StaEvent>,
    ) -> Arbitrated<PortChannel<C>> {
        match action {
            ArbiterAction::Station(notice) => {
                self.machine.input(now, StaInput::Arbiter(notice), events);
                Arbitrated::Taken
            }
            // The arbiter of a station alone knows no access point: it commands none, and moves none.
            ArbiterAction::AccessPoint(_) => Arbitrated::Taken,
            ArbiterAction::Move(MoveOrder::Bss { .. }) => Arbitrated::StaysHere,
            ArbiterAction::Move(MoveOrder::Home { to, from }) => Arbitrated::Moves(stays(to, from)),
            ArbiterAction::Move(MoveOrder::Widens { to, from }) => {
                Arbitrated::Moves(widens(to, from))
            }
            ArbiterAction::Move(MoveOrder::Sleep { from, latest, back }) => {
                Arbitrated::Moves(Move::Sleep {
                    window: Window {
                        not_before: from,
                        not_after: latest,
                    },
                    back,
                })
            }
            ArbiterAction::Move(MoveOrder::Absence {
                to,
                from,
                latest,
                back,
            }) => Arbitrated::Moves(Move::Station {
                to: to.supported(),
                window: Window {
                    not_before: from,
                    not_after: latest,
                },
                back,
            }),
        }
    }

    fn receive<E: Engines, R: RandomSource>(
        &mut self,
        now: Instant,
        unit: StationUnit<'_, T::RxMeta>,
        lent: Lent<'_, E, R>,
        events: &mut impl EventSink<StaEvent>,
    ) -> Result<(), StaRxError<E::Stop>> {
        let StationUnit { frame, meta } = unit;
        let Lent { engines, random } = lent;
        self.machine
            .receive(now, frame, meta, StaLent { engines, random }, events)
    }

    fn computed<E: Engines, R: RandomSource>(
        &mut self,
        now: Instant,
        completion: Self::Completion,
        lent: Lent<'_, E, R>,
        events: &mut impl EventSink<StaEvent>,
    ) {
        let Lent { engines, random } = lent;
        self.machine
            .computed(now, completion, StaLent { engines, random }, events);
    }

    fn due(&mut self, now: Instant, events: &mut impl EventSink<StaEvent>) {
        self.side.wish.is_due(now);
        if self.machine.poll_deadline().is_some_and(|at| at <= now) {
            self.machine.input(now, StaInput::Tick, events);
        }
    }

    fn deadline(&self) -> Option<Instant> {
        [self.side.wish.deadline(), self.machine.poll_deadline()]
            .into_iter()
            .flatten()
            .min()
    }

    /// Its link names its own channel.
    fn moved(&mut self, _: MoveDone) {}

    fn not_started(&mut self, now: Instant, on: On, why: Unreached) {
        self.side
            .failed(now, on, StationFailure::Radio(why), Was::Attempt);
    }

    fn radio_off(&mut self, why: RadioFailure) {
        if self.side.wish.is_down() {
            return;
        }
        self.side.wish = Wish::Down;
        self.side.given_up(StationFailure::RadioOff(why));
    }

    fn run_over(
        &mut self,
        now: Instant,
        on: On,
        by: ArbiterEnd,
        arbiter: &mut Arbiter<'id, C, T::ArbiterPath>,
    ) {
        // Its last run is over, and it serves no other: an access point beside it has yet to end.
        if let Life::Rests(_) = self.side.life {
            return;
        }
        let why = StaDisconnectReason::Arbiter(match by {
            ArbiterEnd::Stopped => LeaveReason::Stopped,
            ArbiterEnd::PortFailed => LeaveReason::PortFailed,
        });
        self.machine.finish(why, arbiter);
        self.side.life = Life::Ends;
        // One that was to join by this run lost its attempt with it. Any other says so by itself.
        if by == ArbiterEnd::PortFailed && matches!(self.side.stands, Stands::Idle(_)) {
            self.side
                .failed(now, on, StationFailure::Station(why), Was::Attempt);
        }
    }

    fn wants(&self) -> Wants<C> {
        let home = self.machine.permits_at() != PermitsAt::Out;
        match (&self.side.stands, &self.side.wish, &self.side.life) {
            (Stands::Idle(_), Wish::Up { at: Tries::Now, .. }, Life::Lives) if home => {
                Wants::Run(self.machine.begins_on())
            }
            (Stands::Idle(_), Wish::Down, Life::Lives) if home => Wants::Nothing,
            (Stands::Idle(_), Wish::Down, Life::Rests(_)) => Wants::Gone(AllHome(())),
            // It pauses, or the present run serves it.
            (
                Stands::Idle(_),
                Wish::Up {
                    at: Tries::From(_), ..
                },
                Life::Lives,
            ) if home => Wants::Enough,
            (
                Stands::Joins | Stands::Fails(_) | Stands::Linked(_) | Stands::Leaves(_),
                Wish::Up { .. },
                Life::Lives,
            ) => Wants::Enough,
            (
                Stands::Idle(_)
                | Stands::Joins
                | Stands::Fails(_)
                | Stands::Linked(_)
                | Stands::Leaves(_)
                | Stands::Out,
                Wish::Down | Wish::Up { .. },
                Life::Lives | Life::Ends | Life::Rests(_),
            ) => Wants::Out,
        }
    }

    fn step<E: Engines, R: RandomSource>(
        &mut self,
        now: Instant,
        on: On,
        arbiter: &mut Arbiter<'id, C, T::ArbiterPath>,
        lent: Lent<'_, E, R>,
        events: &mut impl EventSink<StaEvent>,
    ) -> Step<Self::Order, Self::Told, Self::Operation<'_>> {
        if let Some(told) = self.side.tells() {
            return Step::Tells(told);
        }
        if let Life::Ends = self.side.life {
            return if self.over(now, on) {
                Step::Again
            } else {
                Step::Rests
            };
        }
        if self.asks(now, on) {
            return Step::Again;
        }
        if let Life::Rests(_) = self.side.life {
            return Step::Rests;
        }
        let Lent { engines, random } = lent;
        let Self { machine, side } = self;
        match machine.poll_action(now, arbiter, StaLent { engines, random }, events) {
            None => Step::Rests,
            Some(StaAction::Command(order)) => Step::Orders(order),
            Some(StaAction::Compute(operation, right)) => Step::Computes((operation, right)),
            // The link's facts go to the engine with the link itself.
            Some(StaAction::Associated(_)) => Step::Again,
            Some(StaAction::Notify(notice)) => {
                side.noticed(now, on, notice);
                Step::Again
            }
            Some(StaAction::CommandCompleted(terminal)) => {
                side.completed(terminal);
                Step::Again
            }
        }
    }

    fn begins_anew(&mut self) {
        if !matches!(self.side.life, Life::Rests(_)) {
            return;
        }
        self.side.life = match core::mem::replace(&mut self.side.life, Life::Ends) {
            Life::Rests(permits) => match self.machine.rested() {
                Ok(rested) => {
                    rested.restart(permits);
                    Life::Lives
                }
                // A place of the arbiter's comes home yet, with its notice.
                Err(_) => Life::Rests(permits),
            },
            other @ (Life::Lives | Life::Ends) => other,
        };
    }

    /// Its permits are here as its last run is over.
    fn begins_no_more(&mut self) {}

    fn gives(&mut self) -> Option<Self::Permits> {
        match core::mem::replace(&mut self.side.life, Life::Ends) {
            Life::Rests(permits) => Some(permits),
            other @ (Life::Lives | Life::Ends) => {
                self.side.life = other;
                None
            }
        }
    }
}
