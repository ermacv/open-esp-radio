//! A station's lane over the data engine and the model port: a command goes down and its end comes
//! back with the ticket it went with, whatever the data does, and the lane ends whole.

use core::mem::MaybeUninit;
use core::num::NonZeroU8;
use core::num::NonZeroU16;
use core::pin::pin;
use core::task::{Context, Waker};
use oer_protocols_ieee80211_contracts_lower_mac::PhyRate;
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_wire::phy::LegacyRate;

use oer_portable_memory_hand_over::{Circulating, Circulation, Ends, Scope, generation};
use oer_portable_time_values::{Duration, Instant, NonZeroDuration};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::life::left_as_it_stands;
use oer_protocols_ieee80211_contracts_lower_mac::{
    BackoffDraw, BackoffSource, Channel, ChannelWidth, ManagementTxPlan, PortPools,
    RegulatedChannel, RxMetadata, Signal, SupportedChannel, TxPort,
};
use oer_protocols_ieee80211_core_datapath::engine::{
    EndWord, EngineOfStation, FragmentContext, FrameClass, FrameEnd, FrameGoes, FrameOrder,
    GivenFrame, InterfacePolicy, Peer, ReceivePolicy, Rest, STATION_COMMANDS, SaysHow,
    StationCommand, StationEnd, StationTickets, StationWord, Told, Turn, Unsent,
};
use oer_protocols_ieee80211_core_datapath::heard::{Heard, Shares, Stranger, UnitDesk, UnitTicket};
use oer_protocols_ieee80211_core_datapath::network::{
    Answer, First, Gives, GivesPlaces, GrantWay, NoWay, OnItsOwnHart, Receives, Room, Sends,
    TakesNone,
};
use oer_protocols_ieee80211_core_datapath::plane::BssData;
use oer_protocols_ieee80211_core_datapath::queues::{QueueSet, TxList};
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_upper_mac::block_ack::{AgreementAsk, BankShare};
use oer_protocols_ieee80211_runtime::level::{EndsGiven, RolesLanes as _};
use oer_protocols_ieee80211_runtime::station::{ControllerEnd, RadioEnd, StationTicket};
use oer_protocols_ieee80211_testing_model::{
    MODEL_AGREEMENTS, MODEL_GROUPS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES, ModelBlock,
    ModelCaps, ModelLent, ModelPort, ModelRoom, StationModel,
};
use oer_protocols_ieee80211_wire::block_ack::frame::{AmsduSupport, BlockAckWindow};
use oer_protocols_ieee80211_wire::data::DataHeaderTemplate;
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::management::DialogToken;
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;
use oer_protocols_radio_contracts_installation::Mint;

type Port<'id> = ModelPort<'id, StationModel, MODEL_PLACES, Frame, TxList<1>>;
const MSDU: usize = MODEL_TX_BYTES - DataHeaderTemplate::MAX_PREFIX_LEN;
type StationEngine<'r, 'id, 'lane> = EngineOfStation<
    'r,
    'id,
    Port<'id>,
    OneRate,
    8,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MSDU,
    MODEL_TX_BYTES,
    MODEL_TX_BUFFERS,
    MODEL_PLACES,
    { MODEL_PLACES - 1 },
    StationTicket<Scope<'lane>>,
>;

/// A network, a policy and a controller of nothing: no link is made.
struct Nobody;

impl Receives<ModelLent, 1> for Nobody {
    fn round_begins(&mut self) {}
    type Cell<'n>
        = TakesNone
    where
        Self: 'n;
    type Places<'n>
        = TakesNone
    where
        Self: 'n;

    fn room(&self, _: Peer<1>) -> Room {
        Room::NoneYet
    }
    fn give(&mut self, _: Peer<1>, _: First, _: NonZeroU16) -> Gives<TakesNone, TakesNone> {
        Gives::NoneYet
    }
    fn places(&mut self, _: Peer<1>, _: NonZeroU16) -> GivesPlaces<TakesNone> {
        GivesPlaces::NoneYet
    }
}

impl Sends<ModelRoom, 1, MSDU> for Nobody {
    /// It raises nothing, so it is granted none.
    const BUFFERS: usize = usize::MAX;
    type Stands = OnItsOwnHart;

    fn linked(&mut self, _: Peer<1>, _: Eui48, _sleeps: Duration) {}
    fn left(&mut self, _: Peer<1>) {}
    fn raised(&mut self) -> QueueSet<1> {
        QueueSet::EMPTY
    }
    type Way<'n>
        = NoWay
    where
        Self: 'n;

    /// Nothing was raised.
    fn way(&mut self, _: Peer<1>) -> GrantWay<NoWay> {
        GrantWay::Taken
    }
    fn answer(&mut self) -> Option<Answer<ModelRoom, 1, MSDU>> {
        None
    }
}

/// One ticket is enough for who reads a unit as it comes.
type Desk = UnitDesk<(), 1>;

fn desk() -> Desk {
    UnitDesk::new::<0, 2>([()], Shares::constant::<1, 1, 1>())
}

/// The controller reads nothing.
struct Unread {
    desk: Desk,
}

impl<'id, L: AsRef<[u8]>, M: RxMetadata, const PEERS: usize> Told<'id, L, M, PEERS> for Unread {
    type Units = Desk;

    fn units(&self) -> &Desk {
        &self.desk
    }
    fn units_mut(&mut self) -> &mut Desk {
        &mut self.desk
    }
    fn heard(&mut self, unit: Heard<L, M, UnitTicket<(), 1>, PEERS>) {
        self.desk.back(unit.read());
    }
    fn stranger(&mut self, stranger: Stranger<UnitTicket<(), 1>>) {
        self.desk.back(stranger.read());
    }
}

/// What a section is lent beside the port: nobody but a controller.
type Section<'t, 'id> = Turn<'t, Port<'id>, (Nobody, (), Unread, Nobody)>;

impl BackoffSource for Nobody {
    fn draw(&mut self) -> BackoffDraw {
        BackoffDraw(0)
    }
}

/// Two commands go down over an engine whose data rests: each comes back once, with the ticket of
/// its kind, and the frame's with a block. The lane is whole then, and its memory another's.
#[test]
fn a_command_comes_back_with_its_ticket_and_the_lane_ends_whole() {
    let permitted = oer_protocols_radio_regulatory::TEST_DOMAIN
        .permit(RegulatedChannel::from(
            Channel::ghz2_4(1, ChannelWidth::Mhz20).unwrap(),
        ))
        .unwrap();
    let on = SupportedChannel::<ModelCaps>::new(permitted).unwrap();
    let mut circulation = Circulation::<
        StationWord<ModelBlock, ModelCaps>,
        EndWord<ModelBlock, ModelCaps>,
        STATION_COMMANDS,
    >::new();
    let lane = &mut circulation;
    let test = pin!(left_as_it_stands(
        async |mint: Mint<'_, PortPools<StationModel>>| {
            let install = mint.into_pools();
            let mut port = Port::new(install.key, on);
            generation(async |grant| {
                let Circulating {
                    send,
                    receive,
                    raise,
                    take,
                    tickets,
                } = lane.split(grant);
                let mut radio = RadioEnd {
                    commands: receive,
                    ends: raise,
                };
                let mut tickets = StationTickets::of(tickets);
                let mut station = ControllerEnd {
                    commands: send,
                    ends: take,
                };
                let mut slot = MaybeUninit::uninit();
                let mut fragments = [const { FragmentContext::new() }; 3];
                let mut engine = StationEngine::place(
                    &mut slot,
                    (
                        oer_protocols_ieee80211_core_datapath::engine::OneShare,
                        oer_protocols_ieee80211_core_datapath::engine::Lending {
                            section: 8,
                            left_free: 4,
                        },
                    ),
                    ReceivePolicy {
                        late: Duration::from_millis(10),
                        first: Duration::from_millis(60),
                        gap: NonZeroDuration::constant::<100_000>(),
                        reassembly: Duration::from_millis(500),
                    },
                    (
                        IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 1])).unwrap(),
                        InterfacePolicy {
                            bss: BssData::unknown(),
                            rts: RtsThreshold::Off,
                            agreements: BankShare::new(MODEL_AGREEMENTS as u8),
                            rates: PhyRate::Legacy(LegacyRate::Ofdm24M),
                        },
                    ),
                    install.data,
                    install.gate,
                    &mut fragments,
                );
                let free = port.buffers_free().get();
                let order = FrameOrder {
                    class: FrameClass::Probe,
                    sealed: FrameProtection::Unprotected,
                    plan: ManagementTxPlan::new(LegacyRate::Ofdm6M, NonZeroU8::MIN),
                    until: Instant::from_micros(1_000),
                    goes: FrameGoes::Home,
                };
                let block = port.lend_block().unwrap();
                let Ok(given) = GivenFrame::encode(block, order, |octets| octets.get_mut(..24))
                else {
                    panic!("a header fits");
                };
                station.send(StationCommand::Frame(tickets.frame, given));
                station.send(StationCommand::Ask(
                    tickets.ask,
                    AgreementAsk {
                        tid: WmmUserPriority::UP0,
                        dialog_token: DialogToken::new(1),
                        window: BlockAckWindow::new(8).unwrap(),
                        amsdu: AmsduSupport::NotSupported,
                        timeout:
                            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckTimeout::NEVER,
                    },
                    SaysHow {
                        plan: order.plan,
                        until: order.until,
                    },
                ));
                let mut turn = Section {
                    port: &mut port,
                    network: &mut Nobody,
                    events: &mut (),
                    told: &mut Unread { desk: desk() },
                    draws: &mut Nobody,
                    now: Instant::from_micros(1),
                };
                let given = |controller| EndsGiven {
                    data: Rest::Event,
                    controller,
                };
                let ends = radio.give_ends(&mut *engine, Rest::Event, &mut turn);
                assert_eq!(ends, given(Signal::Quiet));
                let rest = radio.take_commands(&mut *engine, Rest::Event, &mut turn);
                assert_eq!(rest, Rest::Event);
                let ends = radio.give_ends(&mut *engine, rest, &mut turn);
                assert_eq!(ends, given(Signal::Raised));
                let ends = radio.give_ends(&mut *engine, rest, &mut turn);
                assert_eq!(ends, given(Signal::Quiet));
                let Some(StationEnd::Asked(ask, FrameEnd::NotSent(Unsent::Stopped))) =
                    station.take()
                else {
                    panic!("nobody was asked");
                };
                let Some(StationEnd::Frame(frame, FrameEnd::NotSent(Unsent::Stopped), block, _)) =
                    station.take()
                else {
                    panic!("the data rests");
                };
                assert!(station.take().is_none());
                port.block_unused(block);
                assert_eq!(port.buffers_free().get(), free);
                (tickets.frame, tickets.ask) = (frame, ask);
                let RadioEnd { commands, .. } = radio;
                let _whole = Circulation::reunite(
                    Ends {
                        send: station.commands,
                        receive: commands,
                        take: station.ends,
                    },
                    tickets.into_lane(),
                );
            })
            .await;
        }
    ));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(Future::poll(test, &mut cx).is_ready());
}
