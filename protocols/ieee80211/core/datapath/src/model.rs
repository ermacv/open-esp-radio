//! The model port of one running installation, for the engine's tests.

extern crate std;

use core::task::{Context, Waker};

use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::life::left_as_it_stands;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, Channel, ChannelWidth, GateNow, InterfaceRights, LiveRunning, PortPools,
    RadioPort, RegulatedChannel, Running as RadioRunning, StartPoll, StopFrom, StopPoll, StopRight,
    Stopped, SupportedChannel, TransmitGate, TxQueue,
};
use oer_protocols_ieee80211_testing_model::{
    AccessPointModel, MODEL_AGREEMENTS, MODEL_GROUPS, MODEL_PLACES, ModelCaps, ModelPort,
    ModelRights, ModelRoom, Served, StationAccessPointModel, StationModel,
};
use oer_protocols_radio_contracts_installation::Mint;

use crate::engine::MSDU;
use crate::network::Grant;
use crate::queues::TxList;
use crate::record::Frame;

/// A station's model port, carrying the engine's records.
pub(crate) type StationPort<'id, const P: usize = MODEL_PLACES> =
    ModelPort<'id, StationModel, P, Frame, TxList<1>>;

/// A layout's queues: the engine's, of its peers.
pub(crate) trait Queues: Served {
    /// The engine's logical queues over the layout.
    type Queue: TxQueue + core::fmt::Debug;
    /// A buffer an engine over the layout grants its network.
    type Grant;
}

impl Queues for StationModel {
    type Queue = TxList<1>;
    type Grant = Grant<ModelRoom, 1, MSDU>;
}

/// The queues of an access point's layout, or of both interfaces', of so many peers: their
/// number is not computed of the clients' in a type.
macro_rules! queues {
    ($layout:ty, $peers:expr) => {
        impl Queues for $layout {
            type Queue = TxList<{ $peers }>;
            type Grant = Grant<ModelRoom, { $peers }, MSDU>;
        }
    };
}

/// The layout of an access point of `CLIENTS` clients, its rights by the engine's names.
pub(crate) trait Clients<const CLIENTS: usize>: Queues {
    fn rights(
        rights: ModelRights<'_, Self>,
    ) -> InterfaceRights<'_, AccessPoint, CLIENTS, MODEL_GROUPS, MODEL_AGREEMENTS>;
}

macro_rules! clients {
    ($clients:expr) => {
        queues!(AccessPointModel<{ $clients }>, $clients + 1);
        impl Clients<{ $clients }> for AccessPointModel<{ $clients }> {
            fn rights(
                rights: ModelRights<'_, Self>,
            ) -> InterfaceRights<'_, AccessPoint, { $clients }, MODEL_GROUPS, MODEL_AGREEMENTS>
            {
                rights
            }
        }
    };
}

clients!(2);
clients!(5);
clients!(9);
queues!(StationAccessPointModel<2>, 4);

/// A model installation, its radio running and its gate open.
pub(crate) struct Installed<'id> {
    pub port: StationPort<'id>,
    /// The gate's place, open.
    pub gate: TransmitGate<'id>,
}

fn channel(number: u8, width: ChannelWidth) -> SupportedChannel<ModelCaps> {
    SupportedChannel::new(
        oer_protocols_radio_regulatory::TEST_DOMAIN
            .permit(RegulatedChannel::from(
                Channel::ghz2_4(number, width).unwrap(),
            ))
            .unwrap(),
    )
    .unwrap()
}

/// Run `body` over a fresh model installation, running, its gate open.
pub(crate) fn installed<R>(body: impl for<'id> FnOnce(Installed<'id>) -> R) -> R {
    installed_on(ChannelWidth::Mhz20, body)
}

/// The same on a channel of `width`.
pub(crate) fn installed_on<R>(
    width: ChannelWidth,
    body: impl for<'id> FnOnce(Installed<'id>) -> R,
) -> R {
    let future = core::pin::pin!(left_as_it_stands(
        async |mint: Mint<'_, PortPools<StationModel>>| {
            let install = mint.into_pools();
            let mut port = StationPort::new(install.key, channel(1, ChannelWidth::Mhz20));
            let mut cx = Context::from_waker(Waker::noop());
            let starting = port.start(install.stopped, channel(6, width), Instant::EPOCH);
            let Ok(StartPoll::Running(_running, live)) =
                port.poll_start(starting, &mut cx, Instant::EPOCH)
            else {
                panic!("the model starts at once");
            };
            let mut gate = install.gate;
            if let GateNow::Shut(shut) = gate.now() {
                let _open = shut.open(&mut port, &live);
            }
            body(Installed { port, gate })
        }
    ));
    let mut cx = Context::from_waker(Waker::noop());
    match core::future::Future::poll(future, &mut cx) {
        core::task::Poll::Ready(result) => result,
        core::task::Poll::Pending => panic!("an installation's mint performs no async operation"),
    }
}

/// A model installation of the layout `L`, its radio running and its gate
/// shut, its port carrying the layout's records.
pub(crate) struct Running<'id, L: Queues, const P: usize = MODEL_PLACES> {
    pub port: ModelPort<'id, L, P, Frame, L::Queue>,
    pub data: ModelRights<'id, L>,
    pub gate: TransmitGate<'id>,
    /// The radio runs: the machine's half and the controller's.
    pub running: RadioRunning<'id>,
    pub live: LiveRunning<'id>,
    /// The right to stop it.
    pub right: StopRight<'id>,
}

/// The radio stopped, its places resting by `rest` with the radio's
/// `Stopped` lent, then started again: the running radio, as an
/// installation's stop and its next run make it, and the controller's half
/// of the new run.
pub(crate) fn cycle<'id, L: Queues, const P: usize>(
    port: &mut ModelPort<'id, L, P, Frame, L::Queue>,
    running: RadioRunning<'id>,
    right: &mut StopRight<'id>,
    rest: impl FnOnce(&mut ModelPort<'id, L, P, Frame, L::Queue>, &Stopped<'id>),
) -> (RadioRunning<'id>, LiveRunning<'id>) {
    let mut cx = Context::from_waker(Waker::noop());
    let mut stopping = port.stop(right, StopFrom::Running(running));
    let stopped = loop {
        match port.poll_stop(stopping, &mut cx, Instant::EPOCH) {
            StopPoll::Stopped(stopped) => break stopped,
            StopPoll::Pending(again) => stopping = again,
        }
    };
    rest(port, &stopped);
    let starting = port.start(stopped, channel(6, ChannelWidth::Mhz20), Instant::EPOCH);
    let Ok(StartPoll::Running(running, live)) = port.poll_start(starting, &mut cx, Instant::EPOCH)
    else {
        panic!("the model starts at once");
    };
    (running, live)
}

/// Run `body` over a fresh model installation of the layout `L`, running,
/// its gate shut.
pub(crate) fn running<L: Queues, T>(body: impl for<'id> FnOnce(Running<'id, L>) -> T) -> T {
    running_on::<L, MODEL_PLACES, T>(body)
}

/// The same over a model port of `P` staging places.
pub(crate) fn running_on<L: Queues, const P: usize, T>(
    body: impl for<'id> FnOnce(Running<'id, L, P>) -> T,
) -> T {
    let future = core::pin::pin!(left_as_it_stands(async |mint: Mint<'_, PortPools<L>>| {
        let install = mint.into_pools();
        let mut port = ModelPort::<'_, L, P, Frame, L::Queue>::new(
            install.key,
            channel(1, ChannelWidth::Mhz20),
        );
        let mut cx = Context::from_waker(Waker::noop());
        let starting = port.start(
            install.stopped,
            channel(6, ChannelWidth::Mhz20),
            Instant::EPOCH,
        );
        let Ok(StartPoll::Running(running, live)) =
            port.poll_start(starting, &mut cx, Instant::EPOCH)
        else {
            panic!("the model starts at once");
        };
        body(Running {
            port,
            data: install.data,
            gate: install.gate,
            running,
            live,
            right: install.right,
        })
    }));
    let mut cx = Context::from_waker(Waker::noop());
    match core::future::Future::poll(future, &mut cx) {
        core::task::Poll::Ready(result) => result,
        core::task::Poll::Pending => panic!("an installation's mint performs no async operation"),
    }
}

/// The tests' source of the backoff draws: every draw has every bit set,
/// so each start's backoff is its window's whole CW (2^e - 1), which shows
/// the window the start contended in.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct FixedDraws;

impl oer_protocols_ieee80211_contracts_lower_mac::BackoffSource for FixedDraws {
    fn draw(&mut self) -> oer_protocols_ieee80211_contracts_lower_mac::BackoffDraw {
        oer_protocols_ieee80211_contracts_lower_mac::BackoffDraw(u32::MAX)
    }
}
