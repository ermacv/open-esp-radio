//! `drive`: the one carrier of the installation machine's steps, for every
//! role and every test.
//!
//! A step of the machine yields one thing at a time; `drive` answers each
//! ask on the port, or on the data plane, at once, passes each message and
//! end on to its party, and returns the step's [`Rest`]. It holds nothing:
//! a loop of one `match` with no field. It is the only caller of the
//! port's life transitions in the repository, by type: each takes a right
//! only the machine holds, and the stop takes the stop's right the step
//! lends.
//!
//! A begun start, retune or stop is polled in the same turn: the port's
//! answer to the poll is the machine's. A release's hardware stays with the
//! binding that holds the port.
//!
//! The data's stop answers at once, and the radio's stop is asked in the
//! same step. The data's places stay with the data for the installation's
//! life: at each stop's end they are lent the radio's `Stopped` and rest
//! ([`Parties::rest`]).

use core::task::{Context, Poll};

use oer_portable_time::Instant;
use oer_protocols_ieee80211_contracts_port::{DataPlanePort, RadioPort, StopFrom, Stopped};
use oer_protocols_ieee80211_core_installation::{
    Ended, Input, Machine, Rest, RetuneAsk, StartAsk, Step, StopAsk, Tell, Waited,
};

/// The installation machine of port `P`.
pub type MachineOf<'id, P> = Machine<'id, <P as RadioPort<'id>>::Channel>;

/// The parties a step speaks to beside the port: the data plane, the
/// controller and the network, as the composition binds them.
pub trait Parties<'id, P: DataPlanePort<'id>> {
    /// The data plane: stop the data, answered at once (intake closed,
    /// each frame in flight reported lost of unknown fate).
    fn stop_data(&mut self);
    /// The data plane: each place writes its rest by the radio's
    /// `Stopped`, lent; a gate open or closing at the stop comes back
    /// closed to the controller. What the port's chains held came up
    /// inside the radio's stop.
    fn rest(&mut self, stopped: &Stopped<'id>);
    /// A message to its party: the controller's tokens' end or its closed
    /// gate back, the network's stop, the binding's end, or the data
    /// plane's flow.
    fn tell(&mut self, tell: Tell<'id>);
    /// The controller: the one end of its open request, or the release's.
    fn ended(&mut self, ended: Ended<'id>);
    /// The controller: the run was interrupted, since the port needs a stop.
    fn interrupted(&mut self);
    /// The controller: what the machine waits for changed.
    fn held(&mut self, waiting: Waited);
}

/// Carry one step of `machine` out, from `input` at `now`, to its rest.
pub fn drive<'id, P: DataPlanePort<'id>>(
    machine: &mut MachineOf<'id, P>,
    input: Input<'id, P::Channel>,
    port: &mut P,
    parties: &mut impl Parties<'id, P>,
    cx: &mut Context<'_>,
    now: Instant,
) -> Rest {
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
                    RetuneAsk::Begin(running, channel) => {
                        port.retune(running, channel, resume.gate(), now)
                    }
                    RetuneAsk::Going(retuning) => retuning,
                };
                resume.answer(port.poll_retune(retuning, cx, now))
            }
            Step::Stop(ask, mut resume) => {
                let stopping = match ask {
                    StopAsk::Starting(starting) => {
                        port.stop(resume.right(), StopFrom::Starting(starting))
                    }
                    StopAsk::Running(running) => {
                        port.stop(resume.right(), StopFrom::Running(running))
                    }
                    StopAsk::Retuning(retuning, gate) => {
                        let stopping = port.stop(resume.right(), StopFrom::Retuning(retuning));
                        parties.tell(Tell::Gate(gate));
                        stopping
                    }
                    StopAsk::RetuneFailed(failed, gate) => {
                        let stopping = port.stop(resume.right(), StopFrom::RetuneFailed(failed));
                        parties.tell(Tell::Gate(gate));
                        stopping
                    }
                    StopAsk::Going(stopping) => stopping,
                };
                resume.answer(port.poll_stop(stopping, cx, now))
            }
            Step::StopData(resume) => {
                parties.stop_data();
                resume.answer()
            }
            Step::PlacesRest(resume) => {
                parties.rest(resume.stopped());
                resume.go()
            }
            Step::MemoryHome(resume) => match port.poll_units_home(cx) {
                Poll::Ready(units) => resume.home(units),
                Poll::Pending => resume.pending(),
            },
            Step::Retire(stopped, units, resume) => resume.answer(port.retire(stopped, units)),
            Step::Release(retired, right, releasing) => {
                // What the binding needs to give the radio up is the port's:
                // the binding holds the port and reaches it there.
                let _released = port.release(retired, right);
                releasing.answer()
            }
            Step::Released(ended, rest) => {
                parties.ended(ended);
                return rest;
            }
            Step::Tell(tell, resume) => {
                parties.tell(tell);
                resume.go()
            }
            Step::Ended(ended, resume) => {
                parties.ended(ended);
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
            Step::Rest(rest) => return rest,
        };
    }
}
