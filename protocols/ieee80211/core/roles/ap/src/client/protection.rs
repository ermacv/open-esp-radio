//! The protection of an authorized client's robust management frames: their
//! receiver, and the SA Query of each side (IEEE Std 802.11-2020, 11.13).
//!
//! An association request comes open and in anybody's name. A client whose
//! management frames are protected is therefore asked, under its key, whether
//! it holds its association still, and the request is told to come back
//! ([`Protection::passage`]). An answer keeps the client; without one the
//! next request goes through.

use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_core_security_rsn::management_ccmp::ManagementCcmpReceiver;
use oer_protocols_ieee80211_core_security_rsn::sa_query::{
    RunningSaQuery, SaQueryMatch, SaQueryStep,
};
use oer_protocols_ieee80211_wire::management_protection::{SaQuery, SaQueryTransaction};
use oer_protocols_ieee80211_wire::station_beacon::BufferedTraffic;
use oer_protocols_ieee80211_wire::tsf::ComebackTime;

use super::Air;
use crate::policy::ApPolicyValues;

/// Where the SA Query Request that a procedure asks for stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Asking {
    /// It goes, unless the client sleeps, which the holder of its data is asked first.
    Owed,
    /// The client sleeps: it goes when it wakes, or asks by a PS-Poll.
    Sleeps,
    /// The client asked by a PS-Poll: it goes.
    Polled,
    Said,
}

/// What an association request of a protected client meets.
enum Query {
    /// No SA Query ran: one is started.
    Idle,
    Running(RunningSaQuery, Asking),
    /// The last one was not answered. Until this moment, or until the client
    /// is heard under its key, an association request goes through.
    ///
    /// DEPARTURE: an SA Query without an answer ends no association by
    /// itself: the association request that follows it does. A client that
    /// sleeps deeply, or is out of reach for a second, answers none, and
    /// anybody can forge the request that starts one. It is hostapd's
    /// behaviour (`1d20147bd571ca6cc5d9d4a3ba1d5b17ec699d29`
    /// `src/ap/ieee802_11.c`, `check_sa_query`), but for the moment: hostapd
    /// lets the request of any later day through. SOURCE(esp32s31): the vendor
    /// disassociates the client at once (pinned
    /// `libnet80211.a[ieee80211_hostap.o]::ap_sa_query_timeout_process`
    /// +0x70).
    Unanswered(Instant),
}

/// Whether the Response to an SA Query Request of the client is owed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Owing {
    None,
    Owed(SaQueryTransaction),
}

/// The management protection of an authorized client: its receiver, and the
/// SA Query of each side.
pub(crate) struct Protection {
    pub receiver: ManagementCcmpReceiver,
    query: Query,
    response: Owing,
}

/// Whether an authorized client's robust management frames are protected.
pub(crate) enum Management {
    Open,
    Ccmp(Protection),
}

/// How an admitted association request goes on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Passage {
    /// The association begins.
    Begins,
    /// The client is asked first whether it holds its present one: the
    /// request comes back after this time.
    ComesBack(ComebackTime),
}

impl Protection {
    pub const fn new(receiver: ManagementCcmpReceiver) -> Self {
        Self {
            receiver,
            query: Query::Idle,
            response: Owing::None,
        }
    }

    /// Do what time does at `now`.
    pub fn settle(&mut self, now: Instant, policy: &ApPolicyValues) {
        let unanswered = match &mut self.query {
            Query::Running(query, asking @ Asking::Said) => {
                match query.step(now, &policy.sa_query) {
                    SaQueryStep::Wait => false,
                    SaQueryStep::Request(_) => {
                        *asking = Asking::Owed;
                        false
                    }
                    SaQueryStep::Unanswered => true,
                }
            }
            // The Request that waits is the latest: no other is asked for.
            Query::Running(query, Asking::Owed | Asking::Sleeps | Asking::Polled) => {
                query.timeout() <= now
            }
            Query::Unanswered(until) => {
                if *until <= now {
                    self.query = Query::Idle;
                }
                false
            }
            Query::Idle => false,
        };
        if unanswered {
            self.query = Query::Unanswered(now.saturating_add(policy.association));
        }
    }

    /// When [`Self::settle`] is next due.
    pub const fn deadline(&self) -> Option<Instant> {
        match &self.query {
            Query::Idle => None,
            Query::Running(query, Asking::Said) => Some(query.next_deadline()),
            Query::Running(query, Asking::Owed | Asking::Sleeps | Asking::Polled) => {
                Some(query.timeout())
            }
            Query::Unanswered(until) => Some(*until),
        }
    }

    /// An association request in the client's name was admitted.
    ///
    /// SOURCE(esp32s31): status 30 and an SA Query, pinned
    /// `libnet80211.a[ieee80211_hostap.o]::hostap_recv_mgmt` +0x96a..0x9f8.
    pub fn passage<R: RandomSource>(
        &mut self,
        now: Instant,
        policy: &ApPolicyValues,
        random: &mut R,
    ) -> Passage {
        self.settle(now, policy);
        let left = match &self.query {
            Query::Unanswered(_) => return Passage::Begins,
            Query::Running(query, _) => query.timeout().saturating_duration_since(now),
            Query::Idle => {
                let mut first = [0; 4];
                // Without a random number, or at the end of time, no query
                // begins: the request that comes back asks for one again.
                if let Ok(()) = random.fill(&mut first)
                    && let Ok(query) = RunningSaQuery::begin(now, first, &policy.sa_query)
                {
                    self.query = Query::Running(query, Asking::Owed);
                }
                policy.sa_query.timeout
            }
        };
        Passage::ComesBack(ComebackTime::covering(left))
    }

    /// The SA Query frame that is owed to the client, whose `air` is
    /// quiet. A Response does not wait for a client that sleeps: it asked just
    /// now.
    pub const fn owes<'p>(&'p mut self, air: &'p mut Air) -> Option<OwedSaQuery<'p>> {
        if let Owing::Owed(transaction) = self.response {
            return Some(OwedSaQuery::Goes(SendSaQuery {
                query: SaQuery::Response { transaction },
                part: Part::Theirs(&mut self.response),
                air,
            }));
        }
        let Query::Running(query, asking) = &mut self.query else {
            return None;
        };
        let transaction = query.transaction();
        match asking {
            Asking::Owed => Some(OwedSaQuery::ToAListener(SendRequest {
                transaction,
                asking,
                air,
            })),
            Asking::Polled => {
                let request = SendRequest {
                    transaction,
                    asking,
                    air,
                };
                Some(OwedSaQuery::Goes(request.goes()))
            }
            Asking::Sleeps | Asking::Said => None,
        }
    }

    /// The client woke: our Request that waited for it goes.
    pub const fn woke(&mut self) {
        if let Query::Running(_, asking @ Asking::Sleeps) = &mut self.query {
            *asking = Asking::Owed;
        }
    }

    /// Take `query`, opened under the client's key.
    ///
    /// # Errors
    ///
    /// It is no Response to the running procedure.
    pub fn on_sa_query(&mut self, query: SaQuery) -> Result<(), NoUse> {
        match (query, &self.query) {
            // The latest is answered: a repeat asks the same.
            (SaQuery::Request { transaction }, _) => {
                self.response = Owing::Owed(transaction);
                Ok(())
            }
            (SaQuery::Response { transaction }, Query::Running(query, _))
                if query.matches(transaction) == SaQueryMatch::Answered =>
            {
                self.query = Query::Idle;
                Ok(())
            }
            (SaQuery::Response { .. }, _) => Err(NoUse),
        }
    }

    /// The client asked for one frame by a PS-Poll: whether our Request is
    /// it.
    pub const fn polled(&mut self) -> BufferedTraffic {
        match &mut self.query {
            Query::Running(_, asking @ (Asking::Owed | Asking::Sleeps | Asking::Polled)) => {
                *asking = Asking::Polled;
                BufferedTraffic::Buffered
            }
            Query::Running(_, Asking::Said) | Query::Idle | Query::Unanswered(_) => {
                BufferedTraffic::Clear
            }
        }
    }

    /// Whether our Request waits for a client that sleeps.
    pub const fn waiting(&self) -> BufferedTraffic {
        match self.query {
            Query::Running(_, Asking::Owed | Asking::Sleeps | Asking::Polled) => {
                BufferedTraffic::Buffered
            }
            Query::Running(_, Asking::Said) | Query::Idle | Query::Unanswered(_) => {
                BufferedTraffic::Clear
            }
        }
    }

    /// A frame of the client was opened under its key: the client is there.
    pub const fn heard(&mut self) {
        if let Query::Unanswered(_) = self.query {
            self.query = Query::Idle;
        }
    }
}

/// An SA Query frame that is owed.
pub(crate) enum OwedSaQuery<'p> {
    Goes(SendSaQuery<'p>),
    /// It goes to a client that listens, and waits for one that sleeps.
    ToAListener(SendRequest<'p>),
}

/// Our Request, which waits for a client that sleeps.
pub(crate) struct SendRequest<'p> {
    transaction: SaQueryTransaction,
    asking: &'p mut Asking,
    air: &'p mut Air,
}

impl<'p> SendRequest<'p> {
    /// The client listens, or asked for it.
    pub const fn goes(self) -> SendSaQuery<'p> {
        SendSaQuery {
            query: SaQuery::Request {
                transaction: self.transaction,
            },
            part: Part::Ours(self.asking),
            air: self.air,
        }
    }

    /// The client sleeps.
    pub const fn waits(self) {
        *self.asking = Asking::Sleeps;
    }
}

/// An SA Query frame.
pub(crate) struct SendSaQuery<'p> {
    pub query: SaQuery,
    part: Part<'p>,
    air: &'p mut Air,
}

/// Whose procedure an SA Query frame is of.
enum Part<'p> {
    /// Our Request.
    Ours(&'p mut Asking),
    /// Our Response to the client's.
    Theirs(&'p mut Owing),
}

impl SendSaQuery<'_> {
    pub const fn went(self) {
        match self.part {
            Part::Ours(asking) => *asking = Asking::Said,
            Part::Theirs(response) => *response = Owing::None,
        }
        *self.air = Air::Busy;
    }
}

/// The client's state has no use for the frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct NoUse;
