//! `drive`: the one carrier of the installation machine's steps, for every
//! role and every test.
//!
//! A step of the machine yields one thing at a time; `drive` answers each
//! ask on the port, or on the data plane, at once, passes each message and
//! end on to its party, and makes the machine's own rounds, until it waits. It holds nothing:
//! a loop of one `match` with no field. It is the only caller of the
//! port's life transitions in the repository, by type: each takes a right
//! only the machine holds, and the stop takes the stop's right the step
//! lends.
//!
//! A begun start, retune, close, waking or stop is polled in the same turn: the port's
//! answer to the poll is the machine's. A release's right goes to the controller
//! with its end ([`Ended::Released`]), and the installation's scope returns with it.
//!
//! The data's stop answers at once, and the radio's stop is asked in the
//! same step. The data's places stay with the data for the installation's
//! life: at each stop's end they are lent the radio's `Stopped` and rest
//! ([`Parties::rest`]). For both the data plane is lent the port, which it works
//! through and which `drive` holds for the step. Between the retirement and the release it ends
//! ([`Parties::rooms_home`]): the port releases nothing without the right that comes of it.

use core::task::{Context, Poll};

use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::{
    RadioPort, Retired, RoomsHome, Running, StopFrom, Stopped,
};
use oer_protocols_ieee80211_core_datapath::engine::Rest as DataRest;
use oer_protocols_ieee80211_core_installation::{
    CloseAsk, Ended, Input, Live, Machine, Permit, Rest, RetuneAsk, StartAsk, Step, StopAsk, Tell,
    Waited, WakeAsk,
};

/// The installation machine of port `P`.
pub type MachineOf<'id, P> = Machine<'id, <P as RadioPort<'id>>::Channel>;

/// The parties a step speaks to beside the port: the data plane, the
/// controller and the network, as the composition binds them.
pub trait Parties<'id, P: RadioPort<'id>> {
    /// The data plane: stop the data on `port`, answered at once (intake closed,
    /// each frame in flight reported lost of unknown fate), with what that leaves to do.
    fn stop_data(&mut self, port: &mut P) -> DataRest;
    /// The data plane: each place writes its rest by the radio's
    /// `Stopped`, lent, the gate's shut. What the port's chains held came up
    /// inside the radio's stop, and is settled on `port`. It comes also after a start that was
    /// given up, with no stop of the data before it: data that never flowed rests already, and
    /// nothing is to be done for it.
    fn rest(&mut self, stopped: &Stopped<'id>, port: &mut P);
    /// The data plane, behind the installation's retirement: it ends. It gives back every room that
    /// crossed to it and the end of every command that was not asked for, and its gate makes the
    /// release's right.
    fn rooms_home(&mut self, retired: Retired<'id>) -> RoomsHome<'id>;
    /// A message to its party: the controller's tokens' end, the network's
    /// stop or the binding's end. None says that the radio runs: that is [`Self::ended`]'s, which
    /// brings the proof.
    fn tell(&mut self, tell: Tell<'id>);
    /// The controller: the one end of its open request, or the release's.
    ///
    /// The end of a start or a retune comes with the proof that the radio runs, lent, and with the
    /// port: who receives it lets the data flow and opens the gate by it, here or later by
    /// [`Machine::live`]. No other end has one.
    fn ended(&mut self, ended: Ended<'id>, running: Option<&Running<'id>>, port: &mut P);
    /// The controller: the run was interrupted, since the port needs a stop.
    fn interrupted(&mut self);
    /// The controller: what the machine waits for changed.
    fn held(&mut self, waiting: Waited);
}

/// What a carried step leaves to do. The machine itself waits: a round of its own is made in the
/// step ([`drive`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use = "what a step leaves to do is its caller's to have done"]
pub struct Carried {
    /// The instant at which the machine has its turn though nobody woke: its open request's
    /// deadline.
    pub until: Option<Instant>,
    /// The data plane's, when the step stopped it: a round it owes is the next pass's
    /// ([`crate::data::turn`]).
    pub data: DataRest,
}

/// Carry one step of `machine` out, from `input` at `now`, to where it waits for somebody. A
/// round that it asks for itself (a retired installation goes on to its release) is made here.
pub fn drive<'id, P: RadioPort<'id>>(
    machine: &mut MachineOf<'id, P>,
    input: Input<'id, P::Channel>,
    port: &mut P,
    parties: &mut impl Parties<'id, P>,
    cx: &mut Context<'_>,
    now: Instant,
) -> Carried {
    let mut data = DataRest::Event;
    let mut step = machine.step(input, now);
    loop {
        step = match step {
            Step::Start(ask, resume) => {
                let starting = match ask {
                    StartAsk::Begin(stopped, channel) => port.start(stopped, channel, now),
                    StartAsk::Going(starting) => starting,
                };
                resume.answer(port.poll_start(starting, cx, now))
            }
            Step::Retune(ask, resume) => {
                let retuning = match ask {
                    RetuneAsk::Begin(running, channel) => port.retune(running, channel, now),
                    RetuneAsk::Going(retuning) => retuning,
                };
                resume.answer(port.poll_retune(retuning, cx, now))
            }
            Step::Close(ask, resume) => {
                let closing = match ask {
                    CloseAsk::Begin(running) => port.sleep(running, now),
                    CloseAsk::Going(closing) => closing,
                };
                resume.answer(port.poll_sleep(closing, cx, now))
            }
            Step::Wake(ask, resume) => {
                let waking = match ask {
                    WakeAsk::Begin(asleep) => port.wake(asleep, now),
                    WakeAsk::Going(waking) => waking,
                };
                resume.answer(port.poll_wake(waking, cx, now))
            }
            Step::Stop(ask, mut resume) => {
                let stopping = match ask {
                    StopAsk::Starting(starting) => {
                        port.stop(resume.right(), StopFrom::Starting(starting))
                    }
                    StopAsk::Running(running) => {
                        port.stop(resume.right(), StopFrom::Running(running))
                    }
                    StopAsk::Retuning(retuning) => {
                        port.stop(resume.right(), StopFrom::Retuning(retuning))
                    }
                    StopAsk::RetuneFailed(failed) => {
                        port.stop(resume.right(), StopFrom::RetuneFailed(failed))
                    }
                    StopAsk::Closing(closing) => {
                        port.stop(resume.right(), StopFrom::Closing(closing))
                    }
                    StopAsk::Asleep(asleep) => port.stop(resume.right(), StopFrom::Asleep(asleep)),
                    StopAsk::Waking(waking) => port.stop(resume.right(), StopFrom::Waking(waking)),
                    StopAsk::Going(stopping) => stopping,
                };
                resume.answer(port.poll_stop(stopping, cx, now))
            }
            Step::StopData(resume) => {
                data = data.and(parties.stop_data(port));
                resume.answer()
            }
            Step::PlacesRest(resume) => {
                parties.rest(resume.stopped(), port);
                resume.go()
            }
            Step::MemoryHome(resume) => match port.poll_units_home(cx) {
                Poll::Ready(units) => resume.home(units),
                Poll::Pending => resume.pending(),
            },
            Step::Retire(stopped, units, resume) => resume.answer(port.retire(stopped, units)),
            Step::Release(retired, right, releasing) => {
                let rooms = parties.rooms_home(retired);
                releasing.answer(port.release(rooms, right))
            }
            Step::Released(ended, rest) => {
                parties.ended(ended, None, port);
                Step::Rest(rest)
            }
            Step::Tell(tell, resume) => {
                parties.tell(tell);
                resume.go()
            }
            Step::Ended(ended, resume) => {
                let running = match &ended {
                    Ended::Request(_, Permit::Live(Live::Running(permit))) => resume.live(permit),
                    Ended::Request(
                        _,
                        Permit::Live(Live::Stopped(_) | Live::Asleep(_)) | Permit::Spent(_),
                    )
                    | Ended::Released(_) => None,
                };
                parties.ended(ended, running, port);
                resume.go()
            }
            Step::Interrupted(resume) => {
                parties.interrupted();
                resume.go()
            }
            Step::Held(resume) => {
                parties.held(resume.waiting());
                resume.go()
            }
            // The port moved and the machine goes on by itself: nobody would wake it.
            Step::Rest(Rest::Round) => machine.step(Input::Turn, now),
            Step::Rest(Rest::Wake(until)) => return Carried { until, data },
        };
    }
}
