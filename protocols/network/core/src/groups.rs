//! Which socket hears which group of hosts, and what the network's routers are told of it.
//!
//! SOURCE: RFC 1112, 7: a host has for each of its interfaces a list of the groups that are heard there, and a datagram
//! to a group goes to all who joined it. A port has one socket here, so a datagram has one who hears it. RFC 9776, 5, 7.2.1
//! and 8, and RFC 2236, 3, for what is told. Whoever hears a group hears it from every source, so of version 3 two states
//! of a group are left: it is heard from everybody, or it is not.
//!
//! DEPARTURE: RFC 9776, 7.2.1, has a host answer a router of version 1 as one of that version, a MUST. Its queries are not
//! read here: that version is of 1989. The owner's word, 2027-01-02.
//!
//! DEPARTURE: RFC 2236, 3 and 5, a MUST, has a host let its report be suppressed by another host's of the same group: it
//! stops its timer and says nothing. Here another's report is not read, and ours goes too: a frame more for a query, and a
//! switch that looks who is in a group hears each of its hosts. The owner's word, 2027-01-02.

use oer_portable_time_chance::Chance;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::RowIndex;
use oer_portable_values_wire::{Error, Writer};
use oer_protocols_ieee802_wire::GroupAddress;
use oer_protocols_network_wire::address::{Ipv4Address, Ipv4Group};
use oer_protocols_network_wire::igmp::{self, Query, RecordType, Said, Version};

use crate::block::CoreBrand;
use crate::serial::{Serial, Serials};
use crate::tcp::noted::Has;

use sealed::Hears as _;

/// How long the second word of a change may wait behind the first. SOURCE: RFC 9776, 8.11.
const AGAIN_WITHIN: Duration = Duration::from_secs(1);
/// The times between a router's queries, as many as it may lose. SOURCE: RFC 9776, 8.1, 8.2 and 8.12.
const TWO_QUERIES: Duration = Duration::from_secs(2 * 125);
/// The least time for an answer, which a query may not say: none goes at once (RFC 9776, 5.2).
const SOONEST: Duration = Duration::from_millis(100);

/// The most memberships of a network: a report of all goes in a packet of 576 octets, which every host takes.
const MOST: usize = 64;

/// The place of one socket's membership in one group. Two sockets that hear one group take two.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Place(Membership);

/// `Free` is a zero octet, so the boot's zeroes are a place.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
enum Membership {
    #[default]
    Free = 0,
    /// The one membership of `group` that says what the routers are still to be told.
    First {
        group: Ipv4Group,
        socket: RowIndex,
        owes: Owes,
    } = 1,
    /// Another of a group that has its first.
    Also { group: Ipv4Group, socket: RowIndex } = 2,
    /// Nobody hears `group` any more, and the routers are still to be told.
    Left { group: Ipv4Group, times: Times } = 3,
}

/// What a group owes the routers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Owes {
    /// That it is heard now: for so many times.
    change: Option<Times>,
    asked: Asked,
}

impl Owes {
    const NOTHING: Self = Self {
        change: None,
        asked: Asked::No,
    };
}

/// How often a change is still told. SOURCE: RFC 9776, 5.1 and 8.1: twice.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Times {
    Once,
    Twice,
}

impl Times {
    const fn less(self) -> Option<Self> {
        match self {
            Self::Twice => Some(Self::Once),
            Self::Once => None,
        }
    }
}

/// Whether a router asked who hears a group.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Asked {
    No,
    Yes,
}

impl Membership {
    /// A new one: the routers are told of it, if they are told of `group` at all.
    fn first(group: Ipv4Group, socket: RowIndex) -> Self {
        let change = (group != Ipv4Group::ALL_HOSTS).then_some(Times::Twice);
        let owes = Owes {
            change,
            asked: Asked::No,
        };
        Self::First {
            group,
            socket,
            owes,
        }
    }

    const fn heard(&self) -> Option<(Ipv4Group, RowIndex)> {
        match self {
            Self::First { group, socket, .. } | Self::Also { group, socket } => {
                Some((*group, *socket))
            }
            Self::Free | Self::Left { .. } => None,
        }
    }

    /// The change that is still told of a group, and whether it is heard.
    const fn change(&self) -> Option<(Ipv4Group, Times, Said)> {
        match self {
            Self::First {
                group,
                owes:
                    Owes {
                        change: Some(times),
                        ..
                    },
                ..
            } => Some((*group, *times, Said::Hears)),
            Self::Left { group, times } => Some((*group, *times, Said::Leaves)),
            Self::First { .. } | Self::Also { .. } | Self::Free => None,
        }
    }

    const fn asked(&self) -> Option<Ipv4Group> {
        match self {
            Self::First {
                group,
                owes: Owes {
                    asked: Asked::Yes, ..
                },
                ..
            } => Some(*group),
            _ => None,
        }
    }
}

/// The places of a network's memberships, `N` of them: who composes the network says how many.
#[derive(Debug)]
pub struct MembershipStorage<const N: usize>([Place; N]);

impl<const N: usize> MembershipStorage<N> {
    const FITS: () = {
        if N > MOST {
            panic!("a report of all memberships goes in one packet");
        }
    };

    #[must_use]
    pub const fn new() -> Self {
        const { Self::FITS };
        Self([Place(Membership::Free); N])
    }

    pub const fn places(&mut self) -> MembershipPlaces<'_> {
        const { Self::FITS };
        MembershipPlaces(&mut self.0)
    }
}

impl<const N: usize> Default for MembershipStorage<N> {
    fn default() -> Self {
        Self::new()
    }
}

/// The places of a [`MembershipStorage`], for a network's life.
#[derive(Debug)]
pub struct MembershipPlaces<'m>(&'m mut [Place]);

/// When what is owed goes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum When {
    Now,
    At(Instant),
}

impl When {
    fn comes(&mut self, now: Instant) {
        if matches!(self, Self::At(at) if *at <= now) {
            *self = Self::Now;
        }
    }

    /// As it is, or at `at` if that is sooner.
    fn sooner(self, at: Instant) -> Self {
        match self {
            Self::At(before) if at < before => Self::At(at),
            _ => self,
        }
    }

    const fn time(self) -> Option<Instant> {
        match self {
            Self::Now => None,
            Self::At(at) => Some(at),
        }
    }
}

/// What goes to the routers next.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Report {
    /// Of version 3: every change that is owed, or every group that was asked for.
    Changes,
    Answers,
    /// Of version 2, which has a message for each group.
    One {
        group: Ipv4Group,
        said: Said,
    },
}

impl Report {
    /// The group that it goes to. SOURCE: RFC 9776, 4.2.15; RFC 2236, 3.
    pub(crate) const fn to(self) -> Ipv4Group {
        match self {
            Self::Changes | Self::Answers => Ipv4Group::REPORTED_TO,
            Self::One {
                group,
                said: Said::Hears,
            } => group,
            Self::One {
                said: Said::Leaves, ..
            } => Ipv4Group::ALL_ROUTERS,
        }
    }
}

/// Why a router's query is not read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueryDrop {
    /// It is a query of no version, or its checksum is wrong.
    Malformed,
    /// It is of version 1.
    FirstVersion,
    /// It has no option for routers, or asks for every group and is to one: it may have come from another network (RFC
    /// 9776, 9.1).
    Astray,
}

/// A core whose sockets hear no group.
#[derive(Clone, Copy, Debug)]
pub struct NoGroups;

/// Whether the sockets of a core hear groups: [`NoGroups`], with none of the code for it, or the [`Memberships`] that
/// [`CoreBrand::with_groups`] gives it.
pub trait Hears: sealed::Hears {}

impl Hears for NoGroups {}
impl Hears for Memberships<'_> {}

impl<B, N> CoreBrand<B, N> {
    /// The right to a core whose sockets hear groups, and keep their memberships in `places`.
    pub fn with_groups(self, places: MembershipPlaces<'_>) -> CoreBrand<B, N, Memberships<'_>> {
        let Self {
            brand,
            serial,
            names,
            groups: NoGroups,
        } = self;
        CoreBrand {
            brand,
            serial,
            names,
            groups: Memberships::of(places),
        }
    }
}

/// The groups that the sockets of a core hear.
#[derive(Debug)]
pub struct Memberships<'m> {
    places: &'m mut [Place],
    /// When the changes that are owed go, and when the answers do. Of no meaning while none is owed.
    changes: When,
    answers: When,
    /// A router of version 2 was heard: until then it may be there.
    second: Option<Instant>,
    /// Of what is owed now: what was granted before a change is another's.
    serial: Option<Serial>,
    random: Chance,
}

/// No place is free.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Full;

impl<'m> Memberships<'m> {
    fn of(MembershipPlaces(places): MembershipPlaces<'m>) -> Self {
        let mut made = Self {
            places,
            changes: When::Now,
            answers: When::Now,
            second: None,
            serial: None,
            random: Chance::of(0),
        };
        made.forget();
        made
    }

    fn memberships(&self) -> impl Iterator<Item = &Membership> + Clone {
        self.places.iter().map(|Place(membership)| membership)
    }

    /// Each group that is heard, with who hears it.
    fn heard(&self) -> impl Iterator<Item = (Ipv4Group, RowIndex)> {
        self.memberships().filter_map(Membership::heard)
    }

    fn is_in(&self, socket: RowIndex, group: Ipv4Group) -> bool {
        self.heard().any(|heard| heard == (group, socket))
    }

    fn at(&self, is: impl Fn(&Membership) -> bool) -> Option<usize> {
        self.memberships().position(is)
    }

    /// The change of a group goes at once, with what else is owed (RFC 9776, 5.1).
    fn changed(&mut self, serials: &mut Serials) {
        self.changes = When::Now;
        self.serial = Some(serials.next());
    }

    /// `socket` hears `group` from here on, if it did not before.
    ///
    /// # Errors
    /// [`Full`]: nothing changed.
    pub(crate) fn join(
        &mut self,
        socket: RowIndex,
        group: Ipv4Group,
        serials: &mut Serials,
    ) -> Result<(), Full> {
        if self.is_in(socket, group) {
            return Ok(());
        }
        let another = self.heard().any(|(heard, _)| heard == group);
        // A group that was left and is heard again tells that alone, in the place of the leave. Where no other place is free
        // the second word of a leave gives its own.
        let at = self
            .at(|place| matches!(place, Membership::Left { group: left, .. } if *left == group))
            .or_else(|| self.at(|place| matches!(place, Membership::Free)))
            .or_else(|| self.at(|place| matches!(place, Membership::Left { .. })));
        let place = at.and_then(|at| self.places.get_mut(at)).ok_or(Full)?;
        if another {
            *place = Place(Membership::Also { group, socket });
        } else {
            *place = Place(Membership::first(group, socket));
            self.changed(serials);
        }
        Ok(())
    }

    /// `socket` hears `group` no more.
    pub(crate) fn leave(&mut self, socket: RowIndex, group: Ipv4Group, serials: &mut Serials) {
        let of_it = Some((group, socket));
        let found = self
            .places
            .iter_mut()
            .find(|Place(membership)| membership.heard() == of_it);
        let Some(Place(place)) = found else { return };
        let was = core::mem::take(place);
        let Membership::First { owes, .. } = was else {
            return;
        };
        let heir = self
            .places
            .iter_mut()
            .find_map(|Place(membership)| match membership {
                Membership::Also {
                    group: also,
                    socket,
                } if *also == group => Some((*socket, membership)),
                _ => None,
            });
        if let Some((socket, place)) = heir {
            *place = Membership::First {
                group,
                socket,
                owes,
            };
            return;
        }
        if group != Ipv4Group::ALL_HOSTS
            && let Some(Place(free)) = self
                .places
                .iter_mut()
                .find(|Place(membership)| matches!(membership, Membership::Free))
        {
            *free = Membership::Left {
                group,
                times: Times::Twice,
            };
            self.changed(serials);
        }
    }

    /// Whom the routers are to hear is of another version: nothing that was owed is (RFC 9776, 7.2.1).
    fn cancels(&mut self) {
        for Place(membership) in &mut *self.places {
            match membership {
                Membership::First { owes, .. } => *owes = Owes::NOTHING,
                Membership::Left { .. } => *membership = Membership::Free,
                Membership::Also { .. } | Membership::Free => {}
            }
        }
    }

    /// The records of `report`, one of version 3; none of another.
    ///
    /// SOURCE: RFC 9776, 5.1, Table 3, and 5.2: with no source, a group is heard from everybody or from nobody.
    pub(crate) fn records(
        &self,
        report: Report,
    ) -> impl Iterator<Item = (RecordType, Ipv4Group)> + Clone {
        self.memberships()
            .filter_map(move |membership| match report {
                Report::Changes => membership.change().map(|(group, _, said)| match said {
                    Said::Hears => (RecordType::ToExclude, group),
                    Said::Leaves => (RecordType::ToInclude, group),
                }),
                Report::Answers => Some((RecordType::IsExclude, membership.asked()?)),
                Report::One { .. } => None,
            })
    }
}

pub(crate) mod sealed {
    use super::*;

    /// What the core asks of them. The names in it are public in private modules, so nobody outside this crate can call
    /// it.
    pub trait Hears {
        /// A core begins with them, and nobody draws alike whose `seed` is another.
        fn begins(&mut self, seed: u64);
        /// Nobody is in a group from here on, and nobody is told.
        fn forget(&mut self);
        /// `socket` is closed: it hears no group.
        fn leave_all(&mut self, closed: RowIndex, serials: &mut Serials);
        fn hears(&self, socket: RowIndex, group: Ipv4Group) -> Has;
        /// Whether a datagram to `heard` is for somebody here: where anybody hears a group, the host hears the routers' queries.
        fn any_hears(&self, heard: Ipv4Group) -> Has;
        /// Whether a frame to `station` may be for a group that is heard: 32 groups have one such address (RFC 1112, 6.4), so
        /// the datagram in it says which it is.
        fn listens_at(&self, station: GroupAddress) -> Has;
        /// The link may be another network's, whose routers know nothing of us: every group that is heard is told anew.
        fn on_another_link(&mut self, serials: &mut Serials);
        /// Take a router's `message`, which came to `destination` with an option for routers or without one.
        ///
        /// # Errors
        /// [`QueryDrop`]: nothing changed.
        fn input(
            &mut self,
            now: Instant,
            destination: Ipv4Address,
            alert: Alert,
            message: &[u8],
            serials: &mut Serials,
        ) -> Result<(), QueryDrop>;
        /// Advance to `now`.
        fn tick(&mut self, now: Instant);
        /// When [`Self::tick`] has something to do.
        fn deadline(&self) -> Option<Instant>;
        /// What goes now, and the number that it has until it changes.
        fn owed(&self) -> Option<(Serial, Report)>;
        /// How many octets `report` has.
        fn length(&self, report: Report) -> usize;
        /// Write `report` at the front of `into`.
        ///
        /// # Errors
        /// There is no room for it.
        fn write(&self, report: Report, into: &mut [u8]) -> Result<(), Error>;
        /// The report of `serial` went, or cannot: the air may lose one too, and a second follows.
        fn went(&mut self, now: Instant, serial: Serial, serials: &mut Serials);
    }

    fn something<T>(mut found: impl Iterator<Item = T>) -> Has {
        found.next().map_or(Has::Nothing, |_| Has::Something)
    }

    impl Hears for NoGroups {
        fn begins(&mut self, _: u64) {}
        fn forget(&mut self) {}
        fn leave_all(&mut self, _: RowIndex, _: &mut Serials) {}
        fn hears(&self, _: RowIndex, _: Ipv4Group) -> Has {
            Has::Nothing
        }
        fn any_hears(&self, _: Ipv4Group) -> Has {
            Has::Nothing
        }
        fn listens_at(&self, _: GroupAddress) -> Has {
            Has::Nothing
        }
        fn on_another_link(&mut self, _: &mut Serials) {}
        fn input(
            &mut self,
            _: Instant,
            _: Ipv4Address,
            _: Alert,
            _: &[u8],
            _: &mut Serials,
        ) -> Result<(), QueryDrop> {
            Ok(())
        }
        fn tick(&mut self, _: Instant) {}
        fn deadline(&self) -> Option<Instant> {
            None
        }
        fn owed(&self) -> Option<(Serial, Report)> {
            None
        }
        fn length(&self, _: Report) -> usize {
            0
        }
        fn write(&self, _: Report, _: &mut [u8]) -> Result<(), Error> {
            Ok(())
        }
        fn went(&mut self, _: Instant, _: Serial, _: &mut Serials) {}
    }

    impl Hears for Memberships<'_> {
        fn begins(&mut self, seed: u64) {
            self.random = Chance::of(seed);
        }

        fn forget(&mut self) {
            self.places.fill(Place(Membership::Free));
            self.second = None;
            self.serial = None;
        }

        fn leave_all(&mut self, closed: RowIndex, serials: &mut Serials) {
            // Each turn leaves one.
            loop {
                let heard = self.heard().find(|(_, socket)| *socket == closed);
                let Some((group, _)) = heard else { return };
                self.leave(closed, group, serials);
            }
        }

        fn hears(&self, socket: RowIndex, group: Ipv4Group) -> Has {
            something(self.heard().filter(|heard| *heard == (group, socket)))
        }

        fn any_hears(&self, heard: Ipv4Group) -> Has {
            let to_all = heard == Ipv4Group::ALL_HOSTS;
            something(self.heard().filter(|(group, _)| to_all || *group == heard))
        }

        fn listens_at(&self, station: GroupAddress) -> Has {
            let to_all = station == Ipv4Group::ALL_HOSTS.station();
            something(
                self.heard()
                    .filter(|(group, _)| to_all || group.station() == station),
            )
        }

        fn on_another_link(&mut self, serials: &mut Serials) {
            self.second = None;
            self.cancels();
            for Place(membership) in &mut *self.places {
                if let Membership::First { group, socket, .. } = *membership {
                    *membership = Membership::first(group, socket);
                }
            }
            self.changed(serials);
        }

        fn input(
            &mut self,
            now: Instant,
            destination: Ipv4Address,
            alert: Alert,
            message: &[u8],
            serials: &mut Serials,
        ) -> Result<(), QueryDrop> {
            let query = Query::parse(message).map_err(|_| QueryDrop::Malformed)?;
            let Some(Query { version, group }) = query else {
                return Ok(());
            };
            let to_another =
                Ipv4Group::new(destination).is_some_and(|to| to != Ipv4Group::ALL_HOSTS);
            if alert == Alert::Missing || (group.is_none() && to_another) {
                return Err(QueryDrop::Astray);
            }
            let most = match version {
                Version::One => return Err(QueryDrop::FirstVersion),
                Version::Two(most) => {
                    let most: Duration = most.span();
                    if group.is_none() {
                        if self.second.is_none() {
                            self.cancels();
                        }
                        let ten = most.saturating_mul(10);
                        let there = TWO_QUERIES.saturating_add(ten);
                        self.second = Some(now.saturating_add(there));
                    }
                    most
                }
                Version::Three(most) => most.span(),
            };
            let waiting = self.memberships().any(|place| place.asked().is_some());
            let mut asks = false;
            for Place(membership) in &mut *self.places {
                if let Membership::First {
                    group: heard, owes, ..
                } = membership
                    && *heard != Ipv4Group::ALL_HOSTS
                    && group.is_none_or(|group| group == *heard)
                {
                    owes.asked = Asked::Yes;
                    asks = true;
                }
            }
            if asks {
                let at = now.saturating_add(self.random.within(most.max(SOONEST)));
                self.answers = if waiting {
                    self.answers.sooner(at)
                } else {
                    When::At(at)
                };
                self.serial = Some(serials.next());
            }
            Ok(())
        }

        fn tick(&mut self, now: Instant) {
            if self.second.is_some_and(|until| until <= now) {
                self.second = None;
                self.cancels();
            }
            self.changes.comes(now);
            self.answers.comes(now);
        }

        fn deadline(&self) -> Option<Instant> {
            let of = |owed: bool, when: When| owed.then(|| when.time()).flatten();
            let changes = self.memberships().any(|place| place.change().is_some());
            let answers = self.memberships().any(|place| place.asked().is_some());
            let times = [
                of(changes, self.changes),
                of(answers, self.answers),
                self.second,
            ];
            times.into_iter().flatten().min()
        }

        fn owed(&self) -> Option<(Serial, Report)> {
            let serial = self.serial?;
            // The one that is told the most often yet goes first, so each has its first word before one has its second.
            let change = self
                .memberships()
                .filter(|_| self.changes == When::Now)
                .filter_map(Membership::change)
                .max_by_key(|(_, times, _)| *times);
            let answer = self
                .memberships()
                .filter(|_| self.answers == When::Now)
                .find_map(Membership::asked);
            let report = match (change, answer, self.second) {
                (Some(_), _, None) => Report::Changes,
                (None, Some(_), None) => Report::Answers,
                (Some((group, _, said)), _, Some(_)) => Report::One { group, said },
                (None, Some(group), Some(_)) => Report::One {
                    group,
                    said: Said::Hears,
                },
                (None, None, _) => return None,
            };
            Some((serial, report))
        }

        fn length(&self, report: Report) -> usize {
            match report {
                Report::Changes | Report::Answers => {
                    igmp::report_length(self.records(report).count())
                }
                Report::One { .. } => igmp::MESSAGE_LEN,
            }
        }

        fn write(&self, report: Report, into: &mut [u8]) -> Result<(), Error> {
            match report {
                Report::Changes | Report::Answers => igmp::write_report(into, self.records(report)),
                Report::One { group, said } => Writer::new(into).write(&igmp::second(said, group)),
            }
        }

        fn went(&mut self, now: Instant, serial: Serial, serials: &mut Serials) {
            let Some((_, report)) = self.owed().filter(|(owed, _)| *owed == serial) else {
                return;
            };
            let mut told = None;
            for Place(membership) in &mut *self.places {
                let of_it = match report {
                    Report::Changes | Report::Answers => true,
                    Report::One { group, .. } => match membership {
                        Membership::First { group: of, .. }
                        | Membership::Left { group: of, .. } => *of == group,
                        Membership::Also { .. } | Membership::Free => false,
                    },
                };
                if !of_it {
                    continue;
                }
                let change = membership.change().map(|(_, times, _)| times);
                match membership {
                    Membership::First { owes, .. } => {
                        if change.is_some() && report != Report::Answers {
                            owes.change = change.and_then(Times::less);
                            told = told.max(change);
                        }
                        if report != Report::Changes {
                            owes.asked = Asked::No;
                        }
                    }
                    Membership::Left { times, .. } if report != Report::Answers => {
                        told = told.max(change);
                        // A leave of version 2 is told once (RFC 2236, 3).
                        let less = match report {
                            Report::One { .. } => None,
                            Report::Changes | Report::Answers => times.less(),
                        };
                        match less {
                            Some(less) => *times = less,
                            None => *membership = Membership::Free,
                        }
                    }
                    Membership::Left { .. } | Membership::Also { .. } | Membership::Free => {}
                }
            }
            // Behind the last of a round the next one waits.
            let left = self
                .memberships()
                .filter_map(Membership::change)
                .map(|(_, times, _)| times)
                .max();
            if told.is_some() && left < told {
                self.changes = When::At(now.saturating_add(self.random.within(AGAIN_WITHIN)));
            }
            self.serial = Some(serials.next());
        }
    }
}

/// Whether a packet has the option by which routers look at it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Alert {
    Given,
    Missing,
}
