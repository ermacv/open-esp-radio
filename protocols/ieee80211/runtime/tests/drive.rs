//! `drive` over the model port: a release's memory step, in both orders of
//! its two answers (the network's units home, the transmit memory whole).
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::indexing_slicing,
        reason = "a test: it polls with a no-op waker and fails by panicking"
    )
)]

use core::mem::MaybeUninit;
use core::task::{Context, Poll, Waker};

use oer_portable_time::Instant;
use oer_protocols_ieee80211_contracts_port::{
    ByCategory, Channel, ChannelWidth, MemoryWhole, PortPools, QueueRight, RegulatedChannel, Round,
    Stopped, SupportedChannel, TransmitPort, UnitsHome,
};
use oer_protocols_ieee80211_core_installation::{
    End, Ended, Input, Live, Network, Order, Permit, Request, Rest, Tell, Waited,
};
use oer_protocols_ieee80211_runtime::installation::{IdleOf, MachineOf, Parties, drive};
use oer_protocols_ieee80211_testing_conformance::data_mpdu;
use oer_protocols_ieee80211_testing_model::{
    ModelCaps, ModelDown, ModelEnded, ModelMemories, ModelMemory, ModelMsdu, ModelNetwork,
    ModelPort, StationModel, model_memory,
};
use oer_protocols_radio_port::{Mint, branded};

const NOW: Instant = Instant::from_micros(0);

type Port<'id> = ModelPort<'id, StationModel>;

/// The binding's side of the transmit memory.
enum Binding<'id> {
    Bound(ModelNetwork<'id>, ModelDown<'id>),
    Ended(ModelEnded<'id>),
    /// The memory whole went into the binding's answer.
    Whole,
}

/// What the step told and answered, by name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Heard {
    EndBinding,
    EndTokens,
    MemoryAsked,
    Held(Waited),
    Started,
    Released,
}

/// The parties beside the port: the data plane, the controller and the
/// binding, as a test holds them.
struct Party<'id> {
    idle: Option<IdleOf<'id, Port<'id>>>,
    order: Option<Order<'id>>,
    permit: Option<Permit<'id>>,
    binding: Binding<'id>,
    heard: Vec<Heard>,
}

impl<'id> Parties<'id, Port<'id>> for Party<'id> {
    fn stop_data(
        &mut self,
    ) -> <Port<'id> as oer_protocols_ieee80211_contracts_port::RadioPort<'id>>::Closing {
        match self.idle.take() {
            Some(idle) => idle.map(|_, idle| Some(QueueRight::Idle(idle))),
            None => ByCategory::from_fn(|_| None),
        }
    }
    fn rest(&mut self, _stopped: &Stopped<'id>) {}
    fn tell(&mut self, tell: Tell<'id, IdleOf<'id, Port<'id>>>) {
        match tell {
            Tell::DataFlows(idle) => self.idle = Some(idle),
            Tell::EndTokens(order) => {
                self.heard.push(Heard::EndTokens);
                self.order = Some(order);
            }
            Tell::EndBinding => {
                self.heard.push(Heard::EndBinding);
                self.binding = match core::mem::replace(&mut self.binding, Binding::Whole) {
                    Binding::Bound(network, down) => Binding::Ended(network.end(down)),
                    ended @ (Binding::Ended(_) | Binding::Whole) => ended,
                };
            }
            Tell::StopNetwork | Tell::Gate(_) => {}
        }
    }
    fn memory_whole(
        &mut self,
        units: UnitsHome<'id>,
        _cx: &mut Context<'_>,
    ) -> Poll<MemoryWhole<'id>> {
        self.heard.push(Heard::MemoryAsked);
        match core::mem::replace(&mut self.binding, Binding::Whole) {
            Binding::Ended(ended) => match ended.whole() {
                Ok(whole) => Poll::Ready(MemoryWhole::new(units, whole)),
                Err(ended) => {
                    self.binding = Binding::Ended(ended);
                    Poll::Pending
                }
            },
            kept @ (Binding::Bound(..) | Binding::Whole) => {
                self.binding = kept;
                Poll::Pending
            }
        }
    }
    fn ended(&mut self, ended: Ended<'id>) {
        match ended {
            Ended::Request(Ok(End::Started), permit) => {
                self.heard.push(Heard::Started);
                self.permit = Some(permit);
            }
            Ended::Request(_, permit) => self.permit = Some(permit),
            Ended::Released => self.heard.push(Heard::Released),
        }
    }
    fn interrupted(&mut self) {}
    fn held(&mut self, waiting: Waited) {
        self.heard.push(Heard::Held(waiting));
    }
}

/// Channel 1, as the test domain permits it and the model supports it.
fn channel() -> Option<SupportedChannel<ModelCaps>> {
    let channel = Channel::ghz2_4(1, ChannelWidth::Mhz20).ok()?;
    let permitted = oer_protocols_radio_regulatory::TEST_DOMAIN
        .permit(RegulatedChannel::from(channel))
        .ok()?;
    SupportedChannel::new(permitted)
}

/// A step and every round it asks for, from `input`.
fn step<'id>(
    machine: &mut MachineOf<'id, Port<'id>>,
    input: Input<'id, SupportedChannel<ModelCaps>>,
    port: &mut Port<'id>,
    party: &mut Party<'id>,
) {
    let mut cx = Context::from_waker(Waker::noop());
    let mut rest = drive(machine, input, port, party, &mut cx, NOW);
    while rest == Rest::Round {
        rest = drive(machine, Input::Turn, port, party, &mut cx, NOW);
    }
}

/// Run `body` with a fresh installation of the model, its machine placed,
/// the controller's first permit and the network's side of the memory.
fn installed(
    channel: SupportedChannel<ModelCaps>,
    body: impl for<'id> FnOnce(&mut MachineOf<'id, Port<'id>>, Port<'id>, Party<'id>, Live<'id>),
) {
    let future = core::pin::pin!(branded(
        async |mint: Mint<'_, PortPools<StationModel>>, grant| {
            let install = mint.into_pools();
            let ModelMemories { network, down, up } = model_memory(grant);
            let port = ModelPort::new(install.key, channel, up);
            let mut place = MaybeUninit::uninit();
            let (machine, live) =
                MachineOf::<Port<'_>>::place(&mut place, install.stopped, install.right);
            let party = Party {
                idle: None,
                order: None,
                permit: None,
                binding: Binding::Bound(network, down),
                heard: Vec::new(),
            };
            body(machine, port, party, Live::Stopped(live));
        }
    ));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(core::future::Future::poll(future, &mut cx).is_ready());
}

/// The units come home last: a unit lent at the release keeps them out.
/// The binding is not asked while they are out, and its memory is whole
/// once they come: the retirement is asked and the port released.
#[test]
fn the_units_home_last_find_the_binding_whole() {
    let channel = channel().expect("channel 1 is supported");
    installed(channel, |machine, mut port, mut party, live| {
        let Live::Stopped(stopped) = live else {
            panic!("the first permit is of a stopped radio");
        };
        step(
            machine,
            Input::Request(Request::run(stopped, channel, None)),
            &mut port,
            &mut party,
        );
        assert_eq!(party.heard, [Heard::Started]);
        port.land(
            &data_mpdu(40),
            oer_protocols_ieee80211_contracts_port::RxMeta::unavailable(channel.channel()),
        );
        let mut round = Round::open(&mut port, NOW);
        let handle = round.staged().expect("the ring holds the unit").take();
        let lendable = round
            .unit(&handle)
            .and_then(|unit| unit.lendable())
            .expect("the unit can be lent");
        let unit = round.lend(handle, lendable);
        let _rest = round.close();

        let permit = party.permit.take().expect("the start returned a permit");
        step(
            machine,
            Input::Request(Request::release(permit, Network::Stays, None)),
            &mut port,
            &mut party,
        );
        let order = party.order.take().expect("the release ended the tokens");
        step(
            machine,
            Input::TokensEnded(order.ended()),
            &mut port,
            &mut party,
        );
        assert!(
            !party.heard.contains(&Heard::MemoryAsked),
            "the binding is not asked while the units are out"
        );
        assert_eq!(party.heard.last(), Some(&Heard::Held(Waited::Memory)));

        drop(unit);
        step(machine, Input::Turn, &mut port, &mut party);
        assert_eq!(
            party.heard[party.heard.len() - 2..],
            [Heard::MemoryAsked, Heard::Released],
            "the units home, the binding's memory whole: the port is released"
        );
    });
}

/// The transmit memory comes whole last: the binding holds a buffer out at
/// the release. It is asked with the units home and answers nothing; once
/// the buffer is up, it answers the whole memory and the port is released.
#[test]
fn the_transmit_memory_whole_last_is_not_lost() {
    installed(
        channel().expect("channel 1 is supported"),
        |machine, mut port, mut party, live| {
            let Binding::Bound(network, _) = &mut party.binding else {
                panic!("the binding is bound");
            };
            let held: ModelMemory<'_> = network
                .any(ModelMsdu {
                    len: 20,
                    front: [0; oer_protocols_ieee80211_contracts_port::HEADROOM],
                })
                .expect("a buffer is free");
            step(
                machine,
                Input::Request(Request::release(Permit::Live(live), Network::Stays, None)),
                &mut port,
                &mut party,
            );
            assert_eq!(party.heard, [Heard::EndBinding, Heard::EndTokens]);
            let order = party.order.take().expect("the release ended the tokens");
            step(
                machine,
                Input::TokensEnded(order.ended()),
                &mut port,
                &mut party,
            );
            assert_eq!(
                party.heard[2..],
                [Heard::MemoryAsked, Heard::Held(Waited::Memory)],
                "the binding is asked with the units home and holds a buffer out"
            );

            port.home(held);
            step(machine, Input::Turn, &mut port, &mut party);
            assert_eq!(
                party.heard[4..],
                [Heard::MemoryAsked, Heard::Released],
                "the buffer up, the memory whole: the port is released"
            );
        },
    );
}
