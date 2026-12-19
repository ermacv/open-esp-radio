//! The model port of one running installation, for the engine's tests.

extern crate std;

use core::task::{Context, Waker};

use oer_portable_time::Instant;
use oer_protocols_ieee80211_contracts_port::{
    ByCategory, Channel, ChannelWidth, DataPlanePort, First, GateClosed, GateNow, LongChain,
    PortPools, Queue, RadioPort, RegulatedChannel, Running as RadioRunning, Second, StartPoll,
    StopFrom, StopPoll, StopRight, Stopped, SupportedChannel, TransmitGate,
};
use oer_protocols_ieee80211_testing_model::{
    MODEL_CHAIN_SLOTS, MODEL_PLACES, ModelCaps, ModelDown, ModelMemories, ModelNetwork, ModelPort,
    ModelQueueIdle, ModelQueueRight, ModelRights, Served, StationModel, model_memory,
};
use oer_protocols_radio_port::{Mint, branded};

/// A model installation, its radio running and its gate open.
pub(crate) struct Installed<'id> {
    pub port: ModelPort<'id, StationModel>,
    /// The network's side of the transmit memory: the plane takes MSDUs
    /// in hand, never from the down queue.
    pub network: ModelNetwork<'id>,
    /// The two long chains of the radio's rights.
    pub arenas: (
        LongChain<'id, First, MODEL_CHAIN_SLOTS>,
        LongChain<'id, Second, MODEL_CHAIN_SLOTS>,
    ),
    /// The four queues.
    pub queues: ByCategory<Queue<'id>>,
    /// Their rights, idle, lent from the start's opening.
    pub idle: ByCategory<ModelQueueIdle>,
    /// The gate's place, open.
    pub gate: TransmitGate<'id>,
}

fn channel(number: u8) -> SupportedChannel<ModelCaps> {
    SupportedChannel::new(
        oer_protocols_radio_regulatory::TEST_DOMAIN
            .permit(RegulatedChannel::from(
                Channel::ghz2_4(number, ChannelWidth::Mhz20).unwrap(),
            ))
            .unwrap(),
    )
    .unwrap()
}

/// Run `body` over a fresh model installation, running, its gate open.
pub(crate) fn installed<R>(body: impl for<'id> FnOnce(Installed<'id>) -> R) -> R {
    let future = core::pin::pin!(branded(
        async |mint: Mint<'_, PortPools<StationModel>>, grant| {
            let install = mint.into_pools();
            let ModelMemories { network, up, .. } = model_memory(grant);
            let mut port = ModelPort::new(install.key, channel(1), up);
            let mut cx = Context::from_waker(Waker::noop());
            let starting = port.start(install.stopped, channel(6), Instant::EPOCH);
            let Ok(StartPoll::Running(_running, opened)) =
                port.poll_start(starting, &mut cx, Instant::EPOCH)
            else {
                panic!("the model starts at once");
            };
            let idle = port.lend(opened);
            let mut gate = TransmitGate::shut();
            if let GateNow::Shut(shut) = gate.now() {
                let _open = shut.open(&mut port, install.gate);
            }
            let (radio, _station) = install.data;
            body(Installed {
                port,
                network,
                arenas: radio.chains,
                queues: radio.queues,
                idle,
                gate,
            })
        }
    ));
    let mut cx = Context::from_waker(Waker::noop());
    match core::future::Future::poll(future, &mut cx) {
        core::task::Poll::Ready(result) => result,
        core::task::Poll::Pending => panic!("an installation's mint performs no async operation"),
    }
}

/// A model installation of the layout `L`, its radio running and its gate
/// closed, as the controller holds it.
pub(crate) struct Running<'id, L: Served, const P: usize = MODEL_PLACES> {
    pub port: ModelPort<'id, L, P>,
    /// The network's side of the transmit memory.
    pub network: ModelNetwork<'id>,
    /// The data plane's end of the transmit memory.
    pub down: ModelDown<'id>,
    pub data: ModelRights<'id, L>,
    /// The queue rights, idle, lent from the start's opening.
    pub idle: ByCategory<ModelQueueIdle>,
    pub gate: GateClosed<'id>,
    /// The radio runs.
    pub running: RadioRunning<'id>,
    /// The right to stop it.
    pub right: StopRight<'id>,
}

/// The radio stopped with the port's closing the data's stop gave back,
/// its places resting by `rest` with the radio's `Stopped` lent, then
/// started again: the running radio and the new opening's idle queue
/// rights, as an installation's stop and its next run make them.
pub(crate) fn cycle<'id, L: Served, const P: usize>(
    port: &mut ModelPort<'id, L, P>,
    running: RadioRunning<'id>,
    right: &mut StopRight<'id>,
    closing: ByCategory<Option<ModelQueueRight>>,
    rest: impl FnOnce(&Stopped<'id>),
) -> (RadioRunning<'id>, ByCategory<ModelQueueIdle>) {
    let mut cx = Context::from_waker(Waker::noop());
    let mut stopping = port.stop(right, StopFrom::Running(running, closing));
    let stopped = loop {
        match port.poll_stop(stopping, &mut cx, Instant::EPOCH) {
            StopPoll::Stopped(stopped) => break stopped,
            StopPoll::Pending(again) => stopping = again,
        }
    };
    rest(&stopped);
    let starting = port.start(stopped, channel(6), Instant::EPOCH);
    let Ok(StartPoll::Running(running, opened)) =
        port.poll_start(starting, &mut cx, Instant::EPOCH)
    else {
        panic!("the model starts at once");
    };
    (running, port.lend(opened))
}

/// Run `body` over a fresh model installation of the layout `L`, running,
/// its gate closed.
pub(crate) fn running<L: Served, R>(body: impl for<'id> FnOnce(Running<'id, L>) -> R) -> R {
    running_on::<L, MODEL_PLACES, R>(body)
}

/// The same over a model port of `P` staging places.
pub(crate) fn running_on<L: Served, const P: usize, R>(
    body: impl for<'id> FnOnce(Running<'id, L, P>) -> R,
) -> R {
    let future = core::pin::pin!(branded(async |mint: Mint<'_, PortPools<L>>, grant| {
        let install = mint.into_pools();
        let ModelMemories { network, down, up } = model_memory(grant);
        let mut port = ModelPort::<'_, L, P>::new(install.key, channel(1), up);
        let mut cx = Context::from_waker(Waker::noop());
        let starting = port.start(install.stopped, channel(6), Instant::EPOCH);
        let Ok(StartPoll::Running(running, opened)) =
            port.poll_start(starting, &mut cx, Instant::EPOCH)
        else {
            panic!("the model starts at once");
        };
        let idle = port.lend(opened);
        body(Running {
            port,
            network,
            down,
            data: install.data,
            idle,
            gate: install.gate,
            running,
            right: install.right,
        })
    }));
    let mut cx = Context::from_waker(Waker::noop());
    match core::future::Future::poll(future, &mut cx) {
        core::task::Poll::Ready(result) => result,
        core::task::Poll::Pending => panic!("an installation's mint performs no async operation"),
    }
}
