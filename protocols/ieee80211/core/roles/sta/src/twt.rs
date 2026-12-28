//! The individual TWT agreements that a station asks its access point for.
//!
//! The owner performs no I/O and reads no clock. Its caller gives it monotonic time for the
//! negotiation, and the TSF of its network for the wake plan, as [`TsfInstant`]s: a plan is computed
//! within one TSF generation, which the caller tracks. A TSF that crosses 2^64 jumps and begins a new
//! generation, so planning never wraps: a service window past 2^64 is refused
//! ([`IndividualTwtWakePlanError::BeyondTsfRange`]). Whether the chip can hold a schedule its code
//! proves before it lets the first setup be asked for.
//!
//! **What went out comes back as what it was.** A frame that is sent, an agreement that the hardware
//! takes and one that it lets go are each a value that nobody can copy
//! ([`IndividualTwtTransmission`], [`IndividualTwtInstall`], [`IndividualTwtRemoval`]). Its flow is
//! busy until the value is given back, which is never refused: a teardown of the peer and the end of
//! the association ([`IndividualTwtRequester::leaves`]) say of a busy flow that it ends, and it does
//! as its value comes back. So a flow is free only when neither the air nor the hardware has
//! anything of it, and no late answer meets a flow that began anew. The access point's answer may be
//! read before the setup that it answers comes back: the flow keeps it, and it counts as that does. A value given to another
//! requester changes nothing there.
//!
//! The requester lies in a room that it borrows, and each value of its borrows that room as long:
//! another requester is made there only when the last value of this one is gone.

use core::marker::PhantomData;
use core::mem::{MaybeUninit, replace};
use core::num::NonZeroU8;

use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::{Instant, NonZeroDuration};
use oer_protocols_ieee80211_core_upper_mac::rate_control::MpduOutcome;
use oer_protocols_ieee80211_wire::management::DialogToken;
use oer_protocols_ieee80211_wire::tsf::{TsfDuration, TsfInstant};
use oer_protocols_ieee80211_wire::twt::{
    INDIVIDUAL_TWT_FLOW_CAPACITY, INDIVIDUAL_TWT_SETUP_BODY_LEN, INDIVIDUAL_TWT_TEARDOWN_BODY_LEN,
    IndividualTwtAction, IndividualTwtFlowId, IndividualTwtFlowType, IndividualTwtImplicit,
    IndividualTwtParameterSet, IndividualTwtProtection, IndividualTwtSetup,
    IndividualTwtSetupCommand, IndividualTwtTeardown, IndividualTwtTrigger, TwtControlFields,
    TwtWakeSchedule, TwtWireError,
};

const FLOWS: [IndividualTwtFlowId; INDIVIDUAL_TWT_FLOW_CAPACITY] = IndividualTwtFlowId::ALL;

/// How long an answer is waited for, and how often and how soon again a frame is sent: the
/// application's policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IndividualTwtPolicy {
    pub response_timeout: NonZeroDuration,
    /// From an attempt that failed to the next.
    pub retry_interval: NonZeroDuration,
    pub setup_attempts: NonZeroU8,
    pub teardown_attempts: NonZeroU8,
}

/// What an agreement is asked for with. Its flow is that of the place it is asked in
/// ([`IndividualTwtIdleFlow::queue_setup`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IndividualTwtProposal(IndividualTwtSetup);

impl IndividualTwtProposal {
    /// A proposal of these fields.
    ///
    /// # Errors
    ///
    /// They are no request, or ask for an explicit agreement.
    pub const fn new(
        control: TwtControlFields,
        parameters: IndividualTwtParameterSet,
    ) -> Result<Self, IndividualTwtProposalError> {
        if !parameters.requesting_sta() {
            return Err(IndividualTwtProposalError::Wire(
                TwtWireError::RequestCommandFromResponder,
            ));
        }
        // Its token is given as it goes.
        let setup = match IndividualTwtSetup::new(DialogToken::ZERO, control, parameters) {
            Ok(setup) => setup,
            Err(error) => return Err(IndividualTwtProposalError::Wire(error)),
        };
        match parameters.implicit() {
            IndividualTwtImplicit::Implicit => Ok(Self(setup)),
            IndividualTwtImplicit::Explicit => Err(IndividualTwtProposalError::Explicit),
        }
    }
}

/// Why fields are no proposal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IndividualTwtProposalError {
    Wire(TwtWireError),
    /// Each wake of an explicit agreement is announced by a TWT Information frame, which this
    /// requester does not read: it asks for periodic ones alone.
    Explicit,
}

/// An individual TWT agreement as the access point named it, in its TSF.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IndividualTwtAgreement {
    pub flow_id: IndividualTwtFlowId,
    pub control: TwtControlFields,
    pub trigger: IndividualTwtTrigger,
    pub implicit: IndividualTwtImplicit,
    pub flow_type: IndividualTwtFlowType,
    pub protection: IndividualTwtProtection,
    pub target_wake_time: TsfInstant,
    pub schedule: TwtWakeSchedule,
}

impl IndividualTwtAgreement {
    const fn of(setup: IndividualTwtSetup, schedule: TwtWakeSchedule) -> Self {
        let parameters = setup.parameters();
        Self {
            flow_id: parameters.flow_id(),
            control: setup.control(),
            trigger: parameters.trigger(),
            implicit: parameters.implicit(),
            flow_type: parameters.flow_type(),
            protection: parameters.protection(),
            target_wake_time: parameters.target_wake_time,
            schedule,
        }
    }
}

/// An Action body to send.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IndividualTwtBody {
    Setup([u8; INDIVIDUAL_TWT_SETUP_BODY_LEN]),
    Teardown([u8; INDIVIDUAL_TWT_TEARDOWN_BODY_LEN]),
}

impl IndividualTwtBody {
    pub const fn as_slice(&self) -> &[u8] {
        match self {
            Self::Setup(body) => body,
            Self::Teardown(body) => body,
        }
    }
}

/// A value of a requester whose room is borrowed for `'r`: it borrows that room as long.
type Of<'r> = PhantomData<fn(&'r ()) -> &'r ()>;

/// A frame of a flow, to be sent. It is given back with what came of it
/// ([`IndividualTwtRequester::complete`]), or unsent ([`IndividualTwtRequester::not_sent`]).
#[must_use = "its flow is busy until it is given back"]
#[derive(Debug)]
pub struct IndividualTwtTransmission<'r> {
    flow: IndividualTwtFlowId,
    body: IndividualTwtBody,
    of: Of<'r>,
}

impl IndividualTwtTransmission<'_> {
    pub const fn flow(&self) -> IndividualTwtFlowId {
        self.flow
    }

    pub const fn body(&self) -> &IndividualTwtBody {
        &self.body
    }
}

/// An agreement that the access point accepted, for the hardware to take. It is given back as it
/// did ([`IndividualTwtRequester::installed`]) or did not
/// ([`IndividualTwtRequester::not_installed`]).
#[must_use = "its flow is busy until it is given back"]
#[derive(Debug)]
pub struct IndividualTwtInstall<'r> {
    agreement: IndividualTwtAgreement,
    of: Of<'r>,
}

impl IndividualTwtInstall<'_> {
    pub const fn agreement(&self) -> &IndividualTwtAgreement {
        &self.agreement
    }
}

/// A flow whose agreement the hardware is to let go. It is given back when it did
/// ([`IndividualTwtRequester::removed`]).
#[must_use = "its flow is busy until it is given back"]
#[derive(Debug)]
pub struct IndividualTwtRemoval<'r> {
    flow: IndividualTwtFlowId,
    of: Of<'r>,
}

impl IndividualTwtRemoval<'_> {
    pub const fn flow(&self) -> IndividualTwtFlowId {
        self.flow
    }
}

/// What came of a frame, or of the wait for its answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IndividualTwtRequesterEvent {
    SetupPublished {
        flow_id: IndividualTwtFlowId,
        response_deadline: Instant,
    },
    SetupRetryScheduled {
        flow_id: IndividualTwtFlowId,
        retry_at: Instant,
    },
    SetupTimedOut {
        flow_id: IndividualTwtFlowId,
    },
    SetupTxFailed {
        flow_id: IndividualTwtFlowId,
    },
    TeardownComplete {
        flow_id: IndividualTwtFlowId,
    },
    TeardownRetryScheduled {
        flow_id: IndividualTwtFlowId,
        retry_at: Instant,
    },
    TeardownTxFailed {
        flow_id: IndividualTwtFlowId,
    },
}

/// What the requester owes now.
#[derive(Debug)]
pub enum IndividualTwtService<'r> {
    /// Nothing, until [`IndividualTwtRequester::next_deadline`] or an input.
    Idle,
    /// The hardware is to let an agreement go.
    Remove(IndividualTwtRemoval<'r>),
    Transmit(IndividualTwtTransmission<'r>),
    Event(IndividualTwtRequesterEvent),
    /// What an answer came to that was read before its setup came back
    /// ([`IndividualTwtAnswer::Early`]).
    Answer(IndividualTwtAnswer<'r>),
}

/// What an Action frame of the access point came to.
#[derive(Debug)]
pub enum IndividualTwtAnswer<'r> {
    /// It answers nothing that is asked.
    Stale,
    /// It answers a setup that did not come back yet. What it came to is owed as that does
    /// ([`IndividualTwtService::Answer`]).
    Early,
    /// It ended these flows, each at once or as its value comes back.
    TornDown(IndividualTwtTeardown),
    Rejected {
        flow_id: IndividualTwtFlowId,
    },
    /// It would agree to this.
    Alternative {
        command: IndividualTwtSetupCommand,
        proposed: IndividualTwtAgreement,
    },
    /// It accepted, and the hardware is to take the agreement.
    Install(IndividualTwtInstall<'r>),
    /// It accepted an explicit agreement, which this requester cannot follow: a teardown is queued.
    ExplicitUnsupported(IndividualTwtAgreement),
    /// It accepted a Demand with other parameters than the demanded, and believes in an agreement: a
    /// teardown is queued.
    DemandNotMet {
        flow_id: IndividualTwtFlowId,
    },
}

/// What a busy flow does as its value comes back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Then {
    GoesOn,
    /// The access point tore it down, or the association ended.
    Ends,
}

/// What a flow does once the hardware let its agreement go.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Freed {
    /// It is idle: the access point knows of the end.
    Idle,
    /// The access point is told.
    Teardown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Flow {
    Idle,
    /// A setup goes at this time, one of so many.
    SetupQueued(IndividualTwtSetup, NonZeroU8, Instant),
    /// Its [`IndividualTwtTransmission`] is out, and so many attempts are left.
    SetupSent(IndividualTwtSetup, u8, Then),
    /// It is out still, and this answers it: so it went, whatever comes back.
    SentAnswered(IndividualTwtSetup, IndividualTwtSetup),
    /// It came back, and what its answer came to is owed.
    Answered(IndividualTwtSetup, IndividualTwtSetup),
    /// It was delivered, and is answered until this time.
    AwaitsResponse(IndividualTwtSetup, u8, Instant),
    /// Its [`IndividualTwtInstall`] is out.
    Installs(IndividualTwtAgreement, Then),
    Active(IndividualTwtAgreement),
    /// Its [`IndividualTwtRemoval`] is owed.
    Leaves(Freed),
    /// It is out.
    Removes(Freed),
    /// A teardown goes at this time, one of so many.
    TeardownQueued(NonZeroU8, Instant),
    /// Its [`IndividualTwtTransmission`] is out, and so many attempts are left.
    TeardownSent(u8, Then),
}

impl Flow {
    /// The access point has no agreement of it any more.
    fn ends(&mut self) {
        *self = match *self {
            Self::Idle
            | Self::SetupQueued(..)
            | Self::Answered(..)
            | Self::AwaitsResponse(..)
            | Self::TeardownQueued(..) => Self::Idle,
            Self::SetupSent(setup, left, _) => Self::SetupSent(setup, left, Then::Ends),
            Self::SentAnswered(setup, _) => Self::SetupSent(setup, 0, Then::Ends),
            Self::Installs(agreement, _) => Self::Installs(agreement, Then::Ends),
            Self::Active(_) | Self::Leaves(_) => Self::Leaves(Freed::Idle),
            Self::Removes(_) => Self::Removes(Freed::Idle),
            Self::TeardownSent(left, _) => Self::TeardownSent(left, Then::Ends),
        };
    }
}

/// What a requester is, in its room.
struct Flows {
    policy: IndividualTwtPolicy,
    flows: [Flow; INDIVIDUAL_TWT_FLOW_CAPACITY],
    next_dialog_token: DialogToken,
}

/// The place of an [`IndividualTwtRequester`].
pub struct IndividualTwtRoom(MaybeUninit<Flows>);

impl IndividualTwtRoom {
    /// Nothing lies in it.
    pub const EMPTY: Self = Self(MaybeUninit::uninit());
}

/// The eight flows of a station with its access point.
///
/// Another is made in its room only when each of its values is gone:
///
/// ```compile_fail,E0499
/// use oer_portable_time_values::Instant;
/// use oer_protocols_ieee80211_core_roles_sta::twt::{
///     IndividualTwtPolicy, IndividualTwtRequester, IndividualTwtRoom,
/// };
/// fn anew(room: &mut IndividualTwtRoom, policy: IndividualTwtPolicy, now: Instant) {
///     let owed = IndividualTwtRequester::new(room, policy).service(now);
///     let _ = IndividualTwtRequester::new(room, policy);
///     drop(owed);
/// }
/// ```
pub struct IndividualTwtRequester<'r> {
    room: Occupied<'r, Flows>,
}

/// What may be asked of a flow now.
pub enum IndividualTwtFlow<'a> {
    Idle(IndividualTwtIdleFlow<'a>),
    /// It has an agreement, asks for one or ends one.
    Held(IndividualTwtHeldFlow<'a>),
    /// A value of it is out, or owed ([`IndividualTwtRequester::service`]): nothing, until that
    /// comes back.
    Busy,
}

/// A flow that is free. Its loan is consumed by the one setup.
///
/// ```compile_fail,E0382
/// use oer_protocols_ieee80211_core_roles_sta::twt::{IndividualTwtIdleFlow, IndividualTwtProposal};
/// fn twice(idle: IndividualTwtIdleFlow<'_>, proposal: IndividualTwtProposal,
///          now: oer_portable_time_values::Instant) {
///     idle.queue_setup(proposal, now);
///     idle.queue_setup(proposal, now);
/// }
/// ```
pub struct IndividualTwtIdleFlow<'a> {
    flow: &'a mut Flow,
    id: IndividualTwtFlowId,
    attempts: NonZeroU8,
}

impl IndividualTwtIdleFlow<'_> {
    /// Ask for the agreement of `proposal` in this flow, from `now` on.
    pub fn queue_setup(self, proposal: IndividualTwtProposal, now: Instant) {
        let IndividualTwtProposal(setup) = proposal;
        let setup = setup.of_flow(self.id, setup.dialog_token());
        *self.flow = Flow::SetupQueued(setup, self.attempts, now);
    }
}

/// A flow that is not free, and nothing of which is out.
pub struct IndividualTwtHeldFlow<'a> {
    flow: &'a mut Flow,
    attempts: NonZeroU8,
}

impl IndividualTwtHeldFlow<'_> {
    /// End it: the hardware lets its agreement go, if it has one, and then the access point is told.
    pub fn queue_teardown(self, now: Instant) {
        *self.flow = match self.flow {
            Flow::Active(_) => Flow::Leaves(Freed::Teardown),
            _ => Flow::TeardownQueued(self.attempts, now),
        };
    }
}

impl<'r> IndividualTwtRequester<'r> {
    /// A requester without an agreement, made in `room`.
    pub fn new(
        IndividualTwtRoom(room): &'r mut IndividualTwtRoom,
        policy: IndividualTwtPolicy,
    ) -> Self {
        let flows = Flows {
            policy,
            flows: [Flow::Idle; INDIVIDUAL_TWT_FLOW_CAPACITY],
            next_dialog_token: FIRST_TOKEN,
        };
        Self {
            room: Occupied::fill(room, flows),
        }
    }

    /// The agreement of `flow` that the hardware holds.
    pub fn agreement(&self, flow: IndividualTwtFlowId) -> Option<IndividualTwtAgreement> {
        match flow.select(&self.room.flows) {
            Flow::Active(agreement) => Some(*agreement),
            _ => None,
        }
    }

    /// What may be asked of `flow` now.
    ///
    /// ```compile_fail,E0499
    /// use oer_protocols_ieee80211_core_roles_sta::twt::IndividualTwtRequester;
    /// use oer_protocols_ieee80211_wire::twt::IndividualTwtFlowId;
    /// fn overlap(owner: &mut IndividualTwtRequester<'_>, flow: IndividualTwtFlowId) {
    ///     let first = owner.flow(flow);
    ///     let second = owner.flow(flow);
    ///     drop((first, second));
    /// }
    /// ```
    pub fn flow(&mut self, id: IndividualTwtFlowId) -> IndividualTwtFlow<'_> {
        let Flows { policy, flows, .. } = &mut *self.room;
        let flow = id.select_mut(flows);
        match flow {
            Flow::Idle => IndividualTwtFlow::Idle(IndividualTwtIdleFlow {
                flow,
                id,
                attempts: policy.setup_attempts,
            }),
            Flow::SetupQueued(..)
            | Flow::AwaitsResponse(..)
            | Flow::Active(_)
            | Flow::TeardownQueued(..) => IndividualTwtFlow::Held(IndividualTwtHeldFlow {
                flow,
                attempts: policy.teardown_attempts,
            }),
            Flow::SetupSent(..)
            | Flow::SentAnswered(..)
            | Flow::Answered(..)
            | Flow::Installs(..)
            | Flow::Leaves(_)
            | Flow::Removes(_)
            | Flow::TeardownSent(..) => IndividualTwtFlow::Busy,
        }
    }

    /// What is owed at `now`: what the hardware is to let go first, then the answers that were read
    /// early, then the ends of the waits for one, then the frames that are due. One is given a call.
    pub fn service(&mut self, now: Instant) -> IndividualTwtService<'r> {
        FLOWS
            .into_iter()
            .find_map(|flow| self.removal(flow))
            .or_else(|| FLOWS.into_iter().find_map(|flow| self.answered(flow, now)))
            .or_else(|| {
                FLOWS
                    .into_iter()
                    .find_map(|flow| self.unanswered(flow, now))
            })
            .or_else(|| FLOWS.into_iter().find_map(|flow| self.due(flow, now)))
            .unwrap_or(IndividualTwtService::Idle)
    }

    fn removal(&mut self, id: IndividualTwtFlowId) -> Option<IndividualTwtService<'r>> {
        let flow = id.select_mut(&mut self.room.flows);
        let Flow::Leaves(freed) = *flow else {
            return None;
        };
        *flow = Flow::Removes(freed);
        Some(IndividualTwtService::Remove(IndividualTwtRemoval {
            flow: id,
            of: PhantomData,
        }))
    }

    fn answered(
        &mut self,
        id: IndividualTwtFlowId,
        now: Instant,
    ) -> Option<IndividualTwtService<'r>> {
        let Flow::Answered(asked, response) = *id.select(&self.room.flows) else {
            return None;
        };
        let answer = self.answers(asked, response, now);
        Some(IndividualTwtService::Answer(answer))
    }

    fn unanswered(
        &mut self,
        id: IndividualTwtFlowId,
        now: Instant,
    ) -> Option<IndividualTwtService<'r>> {
        let Flow::AwaitsResponse(setup, left, until) = *id.select(&self.room.flows) else {
            return None;
        };
        (until <= now).then(|| {
            let failed = IndividualTwtRequesterEvent::SetupTimedOut { flow_id: id };
            IndividualTwtService::Event(self.setup_again(setup, left, now, failed))
        })
    }

    fn due(&mut self, id: IndividualTwtFlowId, now: Instant) -> Option<IndividualTwtService<'r>> {
        let Flows {
            flows,
            next_dialog_token,
            ..
        } = &mut *self.room;
        let flow = id.select_mut(flows);
        let left = |attempts: NonZeroU8| attempts.get().saturating_sub(1);
        let body = match *flow {
            Flow::SetupQueued(setup, attempts, at) if at <= now => {
                let token = replace(next_dialog_token, next_dialog_token.next_nonzero());
                let setup = setup.of_flow(id, token);
                *flow = Flow::SetupSent(setup, left(attempts), Then::GoesOn);
                IndividualTwtBody::Setup(setup.body())
            }
            Flow::TeardownQueued(attempts, at) if at <= now => {
                *flow = Flow::TeardownSent(left(attempts), Then::GoesOn);
                IndividualTwtBody::Teardown(IndividualTwtTeardown::One(id).body())
            }
            _ => return None,
        };
        Some(IndividualTwtService::Transmit(IndividualTwtTransmission {
            flow: id,
            body,
            of: PhantomData,
        }))
    }

    /// A setup that failed at `now` goes again, or was `failed` without an attempt left.
    fn setup_again(
        &mut self,
        setup: IndividualTwtSetup,
        left: u8,
        now: Instant,
        failed: IndividualTwtRequesterEvent,
    ) -> IndividualTwtRequesterEvent {
        let flow_id = setup.parameters().flow_id();
        let retry_at = now.saturating_add(self.room.policy.retry_interval.get());
        let (flow, event) = match NonZeroU8::new(left) {
            Some(left) => (
                Flow::SetupQueued(setup, left, retry_at),
                IndividualTwtRequesterEvent::SetupRetryScheduled { flow_id, retry_at },
            ),
            None => (Flow::Idle, failed),
        };
        *flow_id.select_mut(&mut self.room.flows) = flow;
        event
    }

    /// The frame `sent` came to `outcome` at `now`. `None`: its flow ended meanwhile and is idle, or
    /// its answer was read before, and what that came to is owed ([`IndividualTwtService::Answer`]).
    pub fn complete(
        &mut self,
        sent: IndividualTwtTransmission<'r>,
        outcome: MpduOutcome,
        now: Instant,
    ) -> Option<IndividualTwtRequesterEvent> {
        let flow_id = sent.flow;
        let delivered = outcome == MpduOutcome::Acknowledged;
        let policy = self.room.policy;
        let flow = flow_id.select_mut(&mut self.room.flows);
        let retry_at = now.saturating_add(policy.retry_interval.get());
        let (next, event) = match *flow {
            Flow::SetupSent(setup, left, Then::GoesOn) if delivered => {
                let response_deadline = now.saturating_add(policy.response_timeout.get());
                (
                    Flow::AwaitsResponse(setup, left, response_deadline),
                    IndividualTwtRequesterEvent::SetupPublished {
                        flow_id,
                        response_deadline,
                    },
                )
            }
            Flow::SetupSent(setup, left, Then::GoesOn) => {
                let failed = IndividualTwtRequesterEvent::SetupTxFailed { flow_id };
                return Some(self.setup_again(setup, left, now, failed));
            }
            Flow::TeardownSent(_, Then::GoesOn) if delivered => (
                Flow::Idle,
                IndividualTwtRequesterEvent::TeardownComplete { flow_id },
            ),
            Flow::TeardownSent(left, Then::GoesOn) => match NonZeroU8::new(left) {
                Some(left) => (
                    Flow::TeardownQueued(left, retry_at),
                    IndividualTwtRequesterEvent::TeardownRetryScheduled { flow_id, retry_at },
                ),
                None => (
                    Flow::Idle,
                    IndividualTwtRequesterEvent::TeardownTxFailed { flow_id },
                ),
            },
            Flow::SetupSent(_, _, Then::Ends) | Flow::TeardownSent(_, Then::Ends) => {
                *flow = Flow::Idle;
                return None;
            }
            Flow::SentAnswered(asked, response) => {
                *flow = Flow::Answered(asked, response);
                return None;
            }
            // No frame of it is out: `sent` is another requester's.
            _ => return None,
        };
        *flow = next;
        Some(event)
    }

    /// The frame `unsent` never went, and does not: the hardware takes no such agreement, or
    /// the radio left. Its flow is idle. One that was answered did go, and its answer counts.
    pub fn not_sent(&mut self, unsent: IndividualTwtTransmission<'r>) {
        let flow = unsent.flow.select_mut(&mut self.room.flows);
        *flow = match *flow {
            Flow::SetupSent(..) | Flow::TeardownSent(..) => Flow::Idle,
            Flow::SentAnswered(asked, response) => Flow::Answered(asked, response),
            other => other,
        };
    }

    /// The hardware holds the agreement of `install`. A flow that ended meanwhile lets it go again
    /// ([`IndividualTwtService::Remove`]).
    pub fn installed(&mut self, install: IndividualTwtInstall<'r>) {
        let flow = install.agreement.flow_id.select_mut(&mut self.room.flows);
        *flow = match *flow {
            Flow::Installs(agreement, Then::GoesOn) => Flow::Active(agreement),
            Flow::Installs(_, Then::Ends) => Flow::Leaves(Freed::Idle),
            other => other,
        };
    }

    /// The hardware did not take the agreement of `install`: the access point, which accepted it, is
    /// told from `now` on.
    pub fn not_installed(&mut self, install: IndividualTwtInstall<'r>, now: Instant) {
        let attempts = self.room.policy.teardown_attempts;
        let flow = install.agreement.flow_id.select_mut(&mut self.room.flows);
        *flow = match *flow {
            Flow::Installs(_, Then::GoesOn) => Flow::TeardownQueued(attempts, now),
            Flow::Installs(_, Then::Ends) => Flow::Idle,
            other => other,
        };
    }

    /// The hardware let the agreement of `removal` go at `now`.
    pub fn removed(&mut self, removal: IndividualTwtRemoval<'r>, now: Instant) {
        let attempts = self.room.policy.teardown_attempts;
        let flow = removal.flow.select_mut(&mut self.room.flows);
        *flow = match *flow {
            Flow::Removes(Freed::Teardown) => Flow::TeardownQueued(attempts, now),
            Flow::Removes(Freed::Idle) => Flow::Idle,
            other => other,
        };
    }

    /// The access point sent `action`, read at `now`.
    pub fn on_action(
        &mut self,
        action: IndividualTwtAction,
        now: Instant,
    ) -> IndividualTwtAnswer<'r> {
        match action {
            IndividualTwtAction::Setup(setup) => self.on_response(setup, now),
            IndividualTwtAction::Teardown(teardown) => {
                self.ends(teardown);
                IndividualTwtAnswer::TornDown(teardown)
            }
        }
    }

    fn on_response(
        &mut self,
        response: IndividualTwtSetup,
        now: Instant,
    ) -> IndividualTwtAnswer<'r> {
        let parameters = response.parameters();
        let flow = parameters.flow_id().select_mut(&mut self.room.flows);
        let (Flow::AwaitsResponse(asked, ..) | Flow::SetupSent(asked, _, Then::GoesOn)) = *flow
        else {
            return IndividualTwtAnswer::Stale;
        };
        if response.dialog_token() != asked.dialog_token() || parameters.requesting_sta() {
            return IndividualTwtAnswer::Stale;
        }
        if let Flow::SetupSent(..) = *flow {
            *flow = Flow::SentAnswered(asked, response);
            return IndividualTwtAnswer::Early;
        }
        self.answers(asked, response, now)
    }

    /// What the `response` to the setup `asked`, which came back, came to at `now`.
    fn answers(
        &mut self,
        asked: IndividualTwtSetup,
        response: IndividualTwtSetup,
        now: Instant,
    ) -> IndividualTwtAnswer<'r> {
        let parameters = response.parameters();
        let flow_id = parameters.flow_id();
        let attempts = self.room.policy.teardown_attempts;
        let flow = flow_id.select_mut(&mut self.room.flows);
        // A response is an Accept, an Alternate, a Dictate or a Reject, which alone may have no
        // schedule.
        let agreement = match (parameters.setup_command(), response.schedule()) {
            (IndividualTwtSetupCommand::Reject, _) | (_, None) => {
                *flow = Flow::Idle;
                return IndividualTwtAnswer::Rejected { flow_id };
            }
            (_, Some(schedule)) => IndividualTwtAgreement::of(response, schedule),
        };
        let command = parameters.setup_command();
        if command != IndividualTwtSetupCommand::Accept {
            *flow = Flow::Idle;
            return IndividualTwtAnswer::Alternative {
                command,
                proposed: agreement,
            };
        }
        if agreement.implicit == IndividualTwtImplicit::Explicit {
            *flow = Flow::TeardownQueued(attempts, now);
            return IndividualTwtAnswer::ExplicitUnsupported(agreement);
        }
        if asked.parameters().setup_command() == IndividualTwtSetupCommand::Demand
            && !meets(asked, response)
        {
            *flow = Flow::TeardownQueued(attempts, now);
            return IndividualTwtAnswer::DemandNotMet { flow_id };
        }
        *flow = Flow::Installs(agreement, Then::GoesOn);
        // COPY: once an agreement. The hardware's owner writes from it while the requester goes on.
        IndividualTwtAnswer::Install(IndividualTwtInstall {
            agreement,
            of: PhantomData,
        })
    }

    fn ends(&mut self, teardown: IndividualTwtTeardown) {
        for (id, flow) in FLOWS.into_iter().zip(&mut self.room.flows) {
            if teardown.ends(id) {
                flow.ends();
            }
        }
    }

    /// The association ends, and with it every agreement: no frame tells the access point. A flow
    /// whose agreement the hardware holds lets it go ([`IndividualTwtService::Remove`]), and one
    /// that is busy ends as its value comes back. The Dialog Tokens begin anew.
    pub fn leaves(&mut self) {
        self.ends(IndividualTwtTeardown::All);
        self.room.next_dialog_token = FIRST_TOKEN;
    }

    /// When [`Self::service`] is due by the clock. What is owed now is no deadline: it is taken
    /// first.
    pub fn next_deadline(&self) -> Option<Instant> {
        let at = |flow: &Flow| match *flow {
            Flow::SetupQueued(.., at)
            | Flow::AwaitsResponse(.., at)
            | Flow::TeardownQueued(_, at) => Some(at),
            _ => None,
        };
        self.room.flows.iter().filter_map(at).min()
    }

    /// The first service window, open or to come, of the agreements that the hardware holds, at the
    /// TSF `now`, with a wake `wake_guard` before it. `now` and the plan are of one TSF generation.
    ///
    /// # Errors
    ///
    /// The window of one ends past that generation, or the guard is as long as its interval.
    pub fn plan_next_wake(
        &self,
        now: TsfInstant,
        wake_guard: TsfDuration,
    ) -> Result<Option<IndividualTwtWakePlan>, IndividualTwtWakePlanError> {
        let mut best: Option<IndividualTwtWakePlan> = None;
        for flow in &self.room.flows {
            let Flow::Active(agreement) = flow else {
                continue;
            };
            let plan = plan_agreement_wake(agreement, now, wake_guard)?;
            best = Some(best.map_or(plan, |best| best.merge_or_earlier(plan)));
        }
        Ok(best)
    }
}

/// The Dialog Token of an association's first setup.
const FIRST_TOKEN: DialogToken = DialogToken::new(1);

/// Whether `response` accepts every field that the Demand `asked` names, unchanged.
fn meets(asked: IndividualTwtSetup, response: IndividualTwtSetup) -> bool {
    let requested = asked.parameters();
    let accepted = response.parameters();
    asked.control().wake_duration_unit() == response.control().wake_duration_unit()
        && requested.trigger() == accepted.trigger()
        && requested.implicit() == accepted.implicit()
        && requested.flow_type() == accepted.flow_type()
        && requested.protection() == accepted.protection()
        && requested.target_wake_time == accepted.target_wake_time
        && requested.nominal_minimum_wake_duration == accepted.nominal_minimum_wake_duration
        && requested.wake_interval_mantissa == accepted.wake_interval_mantissa
        && requested.request.wake_interval_exponent() == accepted.request.wake_interval_exponent()
        && requested.twt_channel == accepted.twt_channel
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IndividualTwtWakePlanError {
    WakeGuardOutsideInterval {
        flow_id: IndividualTwtFlowId,
        wake_guard: TsfDuration,
        interval: TsfDuration,
    },
    /// The service window ends past 2^64: beyond the TSF generation the plan
    /// is computed in.
    BeyondTsfRange,
}

/// Some of an association's eight flows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IndividualTwtFlows([bool; INDIVIDUAL_TWT_FLOW_CAPACITY]);

impl IndividualTwtFlows {
    /// The one flow.
    pub fn of(flow: IndividualTwtFlowId) -> Self {
        Self(FLOWS.map(|other| other == flow))
    }

    /// The flows of either.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        Self(FLOWS.map(|flow| self.contains(flow) || other.contains(flow)))
    }

    /// Whether `flow` is one of them.
    pub const fn contains(self, flow: IndividualTwtFlowId) -> bool {
        *flow.select(&self.0)
    }
}

/// Earliest active or upcoming service window across all installed flows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IndividualTwtWakePlan {
    /// The flows whose service window it is.
    pub flows: IndividualTwtFlows,
    pub wake: TsfInstant,
    pub service_start: TsfInstant,
    pub service_end: TsfInstant,
    pub service_open: bool,
}

impl IndividualTwtWakePlan {
    fn merge_or_earlier(self, other: Self) -> Self {
        if self.service_open && other.service_open {
            return Self {
                flows: self.flows.union(other.flows),
                wake: self.wake,
                service_start: self.service_start.min(other.service_start),
                service_end: self.service_end.max(other.service_end),
                service_open: true,
            };
        }
        if other.service_open || (!self.service_open && other.wake < self.wake) {
            other
        } else if self.service_open || self.wake < other.wake {
            self
        } else {
            Self {
                flows: self.flows.union(other.flows),
                service_end: self.service_end.max(other.service_end),
                ..self
            }
        }
    }
}

fn plan_agreement_wake(
    agreement: &IndividualTwtAgreement,
    now: TsfInstant,
    wake_guard: TsfDuration,
) -> Result<IndividualTwtWakePlan, IndividualTwtWakePlanError> {
    let interval = agreement.schedule.interval();
    let duration = agreement.schedule.duration().get();
    if wake_guard >= interval.get() {
        return Err(IndividualTwtWakePlanError::WakeGuardOutsideInterval {
            flow_id: agreement.flow_id,
            wake_guard,
            interval: interval.get(),
        });
    }
    let beyond = IndividualTwtWakePlanError::BeyondTsfRange;
    let first = agreement.target_wake_time;
    // The windows that began, the last of which may be open: none before the first.
    let began = now
        .checked_duration_since(first)
        .map(|since| since.whole(interval));
    let starts = |window: u64| {
        let since = interval.get().checked_mul(window)?;
        first.checked_add(since)
    };
    let last = began.and_then(starts);
    let open = last.filter(|start| {
        now.checked_duration_since(*start)
            .is_some_and(|since| since < duration)
    });
    let service_start = match (open, began) {
        (Some(open), _) => open,
        (None, Some(began)) => began.checked_add(1).and_then(starts).ok_or(beyond)?,
        (None, None) => first,
    };
    Ok(IndividualTwtWakePlan {
        flows: IndividualTwtFlows::of(agreement.flow_id),
        // A guard that reaches behind now, or behind the TSF's beginning, is now.
        wake: match (open, service_start.checked_sub(wake_guard)) {
            (None, Some(wake)) => wake.max(now),
            (Some(_), _) | (None, None) => now,
        },
        service_start,
        service_end: service_start.checked_add(duration).ok_or(beyond)?,
        service_open: open.is_some(),
    })
}

#[cfg(test)]
mod tests;
