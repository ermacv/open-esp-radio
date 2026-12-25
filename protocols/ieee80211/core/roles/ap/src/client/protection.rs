//! The protection of an authorized client's robust management frames: their
//! receiver, and the SA Query of each side (IEEE Std 802.11-2020, 11.13).
//!
//! An association request comes open and in anybody's name. A client whose
//! management frames are protected is therefore asked, under its key, whether
//! it holds its association still, and the request is told to come back
//! ([`Protection::passage`]). An answer keeps the client, and so does a frame of
//! it that its key verified meanwhile, and a question that it did not hear.
//! Else the next request goes through.

use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_core_security_rsn::sa_query::{
    RunningSaQuery, SaQueryMatch, SaQueryStep,
};
use oer_protocols_ieee80211_wire::management_protection::{SaQuery, SaQueryTransaction};
use oer_protocols_ieee80211_wire::station_beacon::BufferedTraffic;
use oer_protocols_ieee80211_wire::tsf::ComebackTime;

use super::{Air, ApFrameEnd, Reached};
use crate::policy::ApPolicyValues;

/// Where the SA Query Request that a procedure asks for stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Asking {
    /// It goes, unless the client sleeps, which the holder of its data is asked first.
    Owed,
    /// The client sleeps: it goes when it wakes, or asks by a PS-Poll.
    Sleeps,
    /// It goes, whatever is known of the client's sleep: the client asked by a PS-Poll, or it
    /// is the first of its procedure. Who sends an association request stays awake for the
    /// answer to it (IEEE Std 802.11-2020, 11.2.3.2).
    Goes,
    /// It is on its way: until its end no other is asked for.
    Out,
    Said,
}

/// What an association request of a protected client meets.
enum Query {
    /// No SA Query ran: one is started.
    Idle,
    /// One runs since the moment named.
    ///
    /// DEPARTURE: a procedure of which the client acknowledged no Request ends as if none had
    /// run, and the next association request starts another. IEEE Std 802.11-2020, 11.3.5.3,
    /// e) 4) and 11.3.5.5, e) 4) count its time from its beginning, whatever became of the
    /// Requests. But a client that dozes hears none, and whether it dozes is said by one bit
    /// that anybody can send: two forged association requests would end its association. A
    /// client that has lost it listens, and acknowledges a Request, which takes no key.
    Running {
        query: RunningSaQuery,
        since: Instant,
        asking: Asking,
        reached: Reached,
    },
    /// The one that began at this moment was not answered: the holder of the client's data is
    /// asked whether a frame of it was verified since. One was: the client is there, and the
    /// procedure is as answered (the same clauses, which let an access point refuse then, and
    /// their NOTE 1).
    Unheard(Asked),
    /// The last one was not answered, and nothing of the client was verified since it began, as its
    /// data's holder said a moment ago. An association request goes through while that word is
    /// fresh. One that comes later is told to come back, and the holder is asked again: a frame that
    /// the engine took meanwhile, data or a Block Ack Action, keeps the client.
    ///
    /// DEPARTURE: an SA Query without an answer ends no association by
    /// itself: the association request that follows it does. The client's
    /// answers may have been lost or come late, and anybody can forge the
    /// request that starts one. It is hostapd's
    /// behaviour (`1d20147bd571ca6cc5d9d4a3ba1d5b17ec699d29`
    /// `src/ap/ieee802_11.c`, `check_sa_query`), but for the moment: hostapd
    /// lets the request of any later day through. SOURCE(esp32s31): the vendor
    /// disassociates the client at once (pinned
    /// `libnet80211.a[ieee80211_hostap.o]::ap_sa_query_timeout_process`
    /// +0x70).
    Unanswered {
        asked: Asked,
        /// Until then the holder's word is fresh: for as long as a query runs, whose silence it
        /// ends. A client that is told to come back at once does so as its own timer ends, some
        /// tenths of a second later, and is not to be asked for the word anew each time.
        fresh: Instant,
    },
}

/// A query that ended without an answer.
#[derive(Clone, Copy)]
struct Asked {
    /// When it began.
    since: Instant,
    /// Until then it says that the client may be gone.
    until: Instant,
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
    pub const fn new() -> Self {
        Self {
            query: Query::Idle,
            response: Owing::None,
        }
    }

    /// Do what time does at `now`.
    pub fn settle(&mut self, now: Instant, policy: &ApPolicyValues) {
        let over = match &mut self.query {
            Query::Running {
                query,
                since,
                asking,
                reached,
            } => {
                let ended = match asking {
                    Asking::Said => match query.step(now, &policy.sa_query) {
                        SaQueryStep::Wait => false,
                        SaQueryStep::Request(_) => {
                            *asking = Asking::Owed;
                            false
                        }
                        SaQueryStep::Unanswered => true,
                    },
                    // The Request that waits, or is on its way, is the latest: no
                    // other is asked for.
                    Asking::Owed | Asking::Sleeps | Asking::Goes | Asking::Out => {
                        query.timeout() <= now
                    }
                };
                ended.then_some(match reached {
                    Reached::Yes => Query::Unheard(Asked {
                        since: *since,
                        until: now.saturating_add(policy.association),
                    }),
                    Reached::No => Query::Idle,
                })
            }
            Query::Unanswered { asked, .. } => (asked.until <= now).then_some(Query::Idle),
            Query::Idle | Query::Unheard(_) => None,
        };
        if let Some(next) = over {
            self.query = next;
        }
    }

    /// Whether the holder of the client's data is asked when a frame of it was last verified.
    pub const fn asks_last_heard(&self) -> bool {
        matches!(self.query, Query::Unheard(_))
    }

    /// A frame of the client was last verified at `verified`.
    pub fn last_verified(&mut self, verified: Instant, now: Instant, policy: &ApPolicyValues) {
        if let Query::Unheard(asked) = self.query {
            self.query = if asked.since <= verified {
                Query::Idle
            } else {
                Query::Unanswered {
                    asked,
                    fresh: now.saturating_add(policy.sa_query.timeout),
                }
            };
        }
    }

    /// The client's frame ended: our Request, if it was the one, reached the client that
    /// acknowledged it.
    pub fn frame_ended(&mut self, end: ApFrameEnd) {
        if let Query::Running {
            asking, reached, ..
        } = &mut self.query
            && *asking == Asking::Out
        {
            *asking = Asking::Said;
            match end {
                ApFrameEnd::Acknowledged => *reached = Reached::Yes,
                ApFrameEnd::Unacknowledged | ApFrameEnd::NotSent => {}
            }
        }
    }

    /// When [`Self::settle`] is next due.
    pub const fn deadline(&self) -> Option<Instant> {
        match &self.query {
            // An unheard client is asked after now.
            Query::Idle | Query::Unheard(_) => None,
            Query::Running {
                query,
                asking: Asking::Said,
                ..
            } => Some(query.next_deadline()),
            Query::Running {
                query,
                asking: Asking::Owed | Asking::Sleeps | Asking::Goes | Asking::Out,
                ..
            } => Some(query.timeout()),
            Query::Unanswered { asked, .. } => Some(asked.until),
        }
    }

    /// An association request in the client's name was admitted.
    ///
    /// SOURCE(esp32s31): status 30 and an SA Query, pinned
    /// `libnet80211.a[ieee80211_hostap.o]::hostap_recv_mgmt` +0x97e..0xa0c.
    pub fn passage<R: RandomSource>(
        &mut self,
        now: Instant,
        policy: &ApPolicyValues,
        random: &mut R,
    ) -> Passage {
        self.settle(now, policy);
        let left = match &self.query {
            Query::Unanswered { fresh, .. } if now < *fresh => return Passage::Begins,
            Query::Unanswered { asked, .. } => {
                self.query = Query::Unheard(*asked);
                Duration::ZERO
            }
            Query::Running { query, .. } => query.timeout().saturating_duration_since(now),
            // The request comes back when the holder of its data has answered.
            Query::Unheard(_) => Duration::ZERO,
            Query::Idle => {
                let mut first = [0; 4];
                // Without a random number, or at the end of time, no query
                // begins: the request that comes back asks for one again.
                if let Ok(()) = random.fill(&mut first)
                    && let Ok(query) = RunningSaQuery::begin(now, first, &policy.sa_query)
                {
                    self.query = Query::Running {
                        query,
                        since: now,
                        asking: Asking::Goes,
                        reached: Reached::No,
                    };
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
        let Query::Running { query, asking, .. } = &mut self.query else {
            return None;
        };
        let transaction = query.transaction();
        match asking {
            Asking::Owed => Some(OwedSaQuery::ToAListener(SendRequest {
                transaction,
                asking,
                air,
            })),
            Asking::Goes => {
                let request = SendRequest {
                    transaction,
                    asking,
                    air,
                };
                Some(OwedSaQuery::Goes(request.goes()))
            }
            Asking::Sleeps | Asking::Out | Asking::Said => None,
        }
    }

    /// The client woke: our Request that waited for it goes.
    pub const fn woke(&mut self) {
        if let Query::Running {
            asking: asking @ Asking::Sleeps,
            ..
        } = &mut self.query
        {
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
            (SaQuery::Response { transaction }, Query::Running { query, .. })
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
            Query::Running {
                asking: asking @ (Asking::Owed | Asking::Sleeps | Asking::Goes),
                ..
            } => {
                *asking = Asking::Goes;
                BufferedTraffic::Buffered
            }
            Query::Running {
                asking: Asking::Out | Asking::Said,
                ..
            }
            | Query::Idle
            | Query::Unheard(_)
            | Query::Unanswered { .. } => BufferedTraffic::Clear,
        }
    }

    /// Whether our Request waits for a client that sleeps.
    pub const fn waiting(&self) -> BufferedTraffic {
        match self.query {
            Query::Running {
                asking: Asking::Owed | Asking::Sleeps | Asking::Goes,
                ..
            } => BufferedTraffic::Buffered,
            Query::Running {
                asking: Asking::Out | Asking::Said,
                ..
            }
            | Query::Idle
            | Query::Unheard(_)
            | Query::Unanswered { .. } => BufferedTraffic::Clear,
        }
    }

    /// A frame of the client was opened under its key: the client is there.
    pub const fn heard(&mut self) {
        if let Query::Unheard(_) | Query::Unanswered { .. } = self.query {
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
    /// The client listens, or it goes all the same ([`Asking::Goes`]).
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
            Part::Ours(asking) => *asking = Asking::Out,
            Part::Theirs(response) => *response = Owing::None,
        }
        *self.air = Air::Busy;
    }
}

/// The client's state has no use for the frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct NoUse;
