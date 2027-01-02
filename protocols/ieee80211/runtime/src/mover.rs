//! `walk`: the carrier of the machine that walks a move of the radio, over the engine's gate.
//!
//! It asks the gate, closes it and opens it at once, by the proof that the installation's machine lends.
//! What rests goes back to its caller: the retune, the close or the waking,
//! which [`crate::installation::drive`] carries, whose end comes back as an input, and the move's
//! end.
//!
//! [`crate::radio::pass`] alone calls it: a move has its turn behind each pass over the data, which is
//! what shuts a closing gate, and at the instant of its rest.

use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_core_datapath::engine::{Engine, EngineGate, EnginePort, Parts, Rest};
use oer_protocols_ieee80211_core_installation::Machine;
use oer_protocols_ieee80211_core_installation::mover::{Input, Mover, Rests, Step};

/// Carry one step of `mover` out over `engine`, from `input` at `now`, to where it rests; and the
/// round that the engine is owed behind it.
pub(crate) fn walk<
    'r,
    'id: 'r,
    C: Copy,
    P,
    S,
    const PEERS: usize,
    const LENT: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
>(
    mover: &mut Mover<'id, C>,
    input: Input<'id, C>,
    machine: &Machine<'id, C>,
    engine: &mut Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>,
    port: &mut P,
    now: Instant,
) -> (Rests<'id, C>, Rest)
where
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>,
{
    let mut owed = Rest::Event;
    let mut step = mover.step(input, now);
    loop {
        step = match step {
            Step::Shut(ask) => {
                let waits = engine.waits(port);
                match engine.gate_now() {
                    EngineGate::Shut(shut) => ask.shut(shut.gate(), waits),
                    EngineGate::Open(open) => {
                        let left = open.leaves(ask.leaves(), port, now);
                        ask.open(left.map(|rest| owed = owed.and(rest)))
                    }
                    EngineGate::Closing => ask.closing(),
                }
            }
            Step::Sleeps(ask) => ask.answer(engine.waits(port)),
            Step::Open(ask) => match engine.gate_now() {
                EngineGate::Shut(shut) => ask.shut(|arrival, permit| {
                    let running = machine.live(permit)?;
                    let (arrived, rest) = shut.arrives(arrival, running, port, now);
                    owed = owed.and(rest);
                    Some(arrived)
                }),
                EngineGate::Open(_) | EngineGate::Closing => ask.later(),
            },
            Step::Rests(rests) => return (rests, owed),
        };
    }
}
