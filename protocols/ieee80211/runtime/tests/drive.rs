//! `drive` over the model port: a release's memory step waits for the
//! network's units.

use core::mem::MaybeUninit;
use core::task::{Context, Waker};

use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::life::left_as_it_stands;
use oer_protocols_ieee80211_contracts_lower_mac::{
    Channel, ChannelWidth, PortPools, RegulatedChannel, Retired, RoomsHome, Round, Running,
    Stopped, SupportedChannel, TransmitGate, UnitHandle,
};
use oer_protocols_ieee80211_core_datapath::engine::Rest as DataRest;
use oer_protocols_ieee80211_core_installation::{
    End, Ended, Input, Live, Network, Order, Permit, Request, Tell, Waited,
};
use oer_protocols_ieee80211_runtime::installation::{MachineOf, Parties, drive};
use oer_protocols_ieee80211_testing_conformance::data_mpdu;
use oer_protocols_ieee80211_testing_model::{Anomaly, ModelCaps, ModelPort, StationModel};
use oer_protocols_radio_contracts_installation::Mint;

const NOW: Instant = Instant::from_micros(0);

type Port<'id> = ModelPort<'id, StationModel>;

/// What the step told and answered, by name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Heard {
    EndBinding,
    EndTokens,
    Held(Waited),
    Started,
    EngineEnds,
    Released,
}

/// The parties beside the port: the data plane, the controller and the
/// binding, as a test holds them.
struct Party<'id> {
    order: Option<Order<'id>>,
    permit: Option<Permit<'id>>,
    heard: Vec<Heard>,
    /// What the data's stop leaves to do.
    owes: DataRest,
}

impl<'id> Parties<'id, Port<'id>> for Party<'id> {
    fn stop_data(&mut self, _port: &mut Port<'id>) -> DataRest {
        self.owes
    }
    fn rest(&mut self, _stopped: &Stopped<'id>, _port: &mut Port<'id>) {}
    fn rooms_home(&mut self, retired: Retired<'id>) -> RoomsHome<'id> {
        self.heard.push(Heard::EngineEnds);
        TransmitGate::forge().rooms_home(retired)
    }
    fn tell(&mut self, tell: Tell<'id>) {
        match tell {
            Tell::EndTokens(order) => {
                self.heard.push(Heard::EndTokens);
                self.order = Some(order);
            }
            Tell::EndBinding => self.heard.push(Heard::EndBinding),
            Tell::StopNetwork => {}
        }
    }
    fn ended(&mut self, ended: Ended<'id>, _: Option<&Running<'id>>, _: &mut Port<'id>) {
        match ended {
            Ended::Request(Ok(End::Started), permit) => {
                self.heard.push(Heard::Started);
                self.permit = Some(permit);
            }
            Ended::Request(_, permit) => self.permit = Some(permit),
            Ended::Released(_) => self.heard.push(Heard::Released),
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

/// A step from `input`.
fn step<'id>(
    machine: &mut MachineOf<'id, Port<'id>>,
    input: Input<'id, SupportedChannel<ModelCaps>>,
    port: &mut Port<'id>,
    party: &mut Party<'id>,
) {
    let mut cx = Context::from_waker(Waker::noop());
    let _ = drive(machine, input, port, party, &mut cx, NOW);
}

/// Run `body` with a fresh installation of the model, its machine placed
/// and the controller's first permit.
fn installed(
    channel: SupportedChannel<ModelCaps>,
    body: impl for<'id> FnOnce(&mut MachineOf<'id, Port<'id>>, Port<'id>, Party<'id>, Live<'id>),
) {
    let future = core::pin::pin!(left_as_it_stands(
        async |mint: Mint<'_, PortPools<StationModel>>| {
            let install = mint.into_pools();
            let port = ModelPort::new(install.key, channel);
            let mut place = MaybeUninit::uninit();
            let (machine, live) =
                MachineOf::<Port<'_>>::place(&mut place, install.stopped, install.right);
            let party = Party {
                order: None,
                permit: None,
                heard: Vec::new(),
                owes: DataRest::Event,
            };
            body(machine, port, party, Live::Stopped(live));
        }
    ));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(core::future::Future::poll(future, &mut cx).is_ready());
}

/// A unit lent at the release keeps the network's units out: the step
/// waits for them, and once they come the retirement is asked and the
/// port released.
#[test]
fn a_release_waits_for_the_units() {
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
            oer_protocols_ieee80211_contracts_lower_mac::RxMeta::unavailable(channel.channel()),
        );
        let mut round = Round::open(&mut port, NOW);
        let Some(UnitHandle::Lendable(unit)) = round.staged() else {
            panic!("the ring holds a unit that can be lent");
        };
        let unit = round.lend(unit);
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
        assert_eq!(
            party.heard.last(),
            Some(&Heard::Held(Waited::Memory)),
            "the release waits while a unit is out"
        );

        drop(unit);
        step(machine, Input::Turn, &mut port, &mut party);
        assert_eq!(
            party.heard[party.heard.len() - 2..],
            [Heard::EngineEnds, Heard::Released],
            "the units home: the engine ends, and the port is released"
        );
    });
}

/// What the data's stop leaves to do comes back with the machine's rest: a round that it owes is
/// the pump's to make.
#[test]
fn what_the_datas_stop_owes_comes_back() {
    let channel = channel().expect("channel 1 is supported");
    for owes in [DataRest::Event, DataRest::Round] {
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
            party.owes = owes;
            port.raise(Anomaly::MacFatal);
            let mut cx = Context::from_waker(Waker::noop());
            let input = Input::NeedsStop;
            let carried = drive(machine, input, &mut port, &mut party, &mut cx, NOW);
            assert_eq!(carried.data, owes);
        });
    }
}
