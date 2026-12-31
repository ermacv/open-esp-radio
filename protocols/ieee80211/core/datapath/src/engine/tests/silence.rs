//! The silence of a station around a move of its network: what goes, what is heard, and what ends it.

use super::commanded::{
    Beside, EAPOL, End, Station, UP0, VOICE, answers, ends, given, keys, order, requests, sent,
    tickets,
};
use super::receive::{beacon, ciphered, meta, on_open, protecting_over_qos, qos_data, verified};
use super::*;
use oer_protocols_ieee80211_contracts_lower_mac::{ManagementTxPlan, PortRates, RxMeta};
use oer_protocols_ieee80211_wire::channel::{Channel, ChannelWidth};
use oer_protocols_ieee80211_wire::frame::FrameProtection;

const OPEN: FrameProtection = FrameProtection::Unprotected;

fn command<'id>(
    engine: &mut Station<'_, 'id>,
    around: &mut Beside<'id>,
    command: StationCommand<(), ModelBlock, ModelCaps>,
) {
    let _ = engine.command(command, &mut around.turn());
}

fn rests<'id>(engine: &mut Station<'_, 'id>, around: &mut Beside<'id>) {
    command(engine, around, StationCommand::Rest(tickets().rest));
    assert_eq!(ends(engine, around).0, [End::Rested(Done::Done)]);
}

fn releases<'id>(engine: &mut Station<'_, 'id>, around: &mut Beside<'id>) {
    let release = StationCommand::Release(tickets().release, LetGo::FromRest);
    command(engine, around, release);
}

/// The port moves for good, the station's link with it.
fn moves<'id>(engine: &mut Station<'_, 'id>, around: &mut Beside<'id>) {
    moves_as(engine, around, Leaves::Home);
}

fn moves_as<'id>(engine: &mut Station<'_, 'id>, around: &mut Beside<'id>, leaves: Leaves) {
    let EngineGate::Open(open) = engine.gate_now() else {
        panic!("the gate is open");
    };
    let turn = around.turn();
    let _ = open.leaves(&leaves, turn.port, turn.now).unwrap();
    let _ = engine.round(&mut around.turn());
    let live = around.live.take().expect("the radio runs");
    let EngineGate::Shut(shut) = engine.gate_now() else {
        panic!("the gate is shut");
    };
    let turn = around.turn();
    let there = Arrival::There(leaves);
    let _ = shut.arrives(&there, &live, turn.port, turn.now);
    around.live = Some(live);
    let _ = engine.round(&mut around.turn());
}

fn hears<'id>(
    engine: &mut Station<'_, 'id>,
    around: &mut Beside<'id>,
    frame: &[u8],
    on: Channel,
    meta: RxMeta,
) {
    around.port.land(
        frame,
        RxMeta {
            channel: on,
            ..meta
        },
    );
    if engine.received(&mut around.turn()) == Rest::Round {
        let _ = engine.round(&mut around.turn());
    }
}

fn offers<'id>(engine: &mut Station<'_, 'id>, around: &mut Beside<'id>, id: u32) {
    around.net.offer(id, UP0, DESTINATION);
    let _ = engine.offered(&mut around.turn());
}

/// Every writer of the station's has something to say: the network, the controller, the engine.
fn wants<'id>(engine: &mut Station<'_, 'id>, around: &mut Beside<'id>) {
    offers(engine, around, 1);
    given(
        engine,
        around,
        order(FrameClass::Management, OPEN),
        |frame| frame,
    );
    let until = Instant::from_micros(1).saturating_add(Duration::from_secs(1));
    let plan = ManagementTxPlan::new(LegacyRate::Ofdm6M, core::num::NonZeroU8::MIN);
    let home = StationCommand::Is(tickets().is, StationIs::Home, SaysHow { plan, until });
    command(engine, around, home);
}

fn another(channel: Channel) -> Channel {
    let number = if channel.number() == 1 { 11 } else { 1 };
    Channel::ghz2_4(number, ChannelWidth::Mhz20).unwrap()
}

/// From the word on nothing of the station's goes, whoever wrote it, and what comes is taken. A beacon
/// from the channel that the network is about to leave ends nothing; the controller's release does.
#[test]
fn a_station_that_rests_says_nothing_until_it_is_released() {
    on_open(|engine, mut around| {
        rests(engine, &mut around);
        wants(engine, &mut around);
        let on = around.port.channel();
        hears(engine, &mut around, &beacon(1), on, meta());
        hears(engine, &mut around, &qos_data(1, 9), on, meta());
        assert_eq!(around.net.received.len(), 1, "it is taken");
        assert!(ends(engine, &mut around).0.is_empty());
        assert_eq!(sent(&around).len(), 0);

        releases(engine, &mut around);
        for _ in 0..2 {
            answers(engine, &mut around, VOICE, Air::Ack);
        }
        let (ends, _) = ends(engine, &mut around);
        assert!(ends.contains(&End::Released(Done::Done)), "{ends:?}");
        assert!(ends.contains(&End::Frame(FrameEnd::Delivered)), "{ends:?}");
        assert!(ends.contains(&End::Is(FrameEnd::Delivered)), "{ends:?}");
        assert_eq!(sent(&around).len(), 3);
    });
}

/// Behind the port's move for good the engine is silent by itself, whether it was asked to or not, until
/// a frame of the access point's comes from the new channel. One from the last channel is none.
#[test]
fn a_station_is_silent_on_a_new_channel_until_it_hears_its_access_point() {
    for asked in [false, true] {
        on_open(|engine, mut around| {
            if asked {
                rests(engine, &mut around);
            }
            moves(engine, &mut around);
            // The release of the rest comes behind the move, and ends nothing that this one began.
            releases(engine, &mut around);
            assert_eq!(ends(engine, &mut around).0, [End::Released(Done::Done)]);
            wants(engine, &mut around);
            let on = around.port.channel();
            hears(engine, &mut around, &beacon(1), another(on), meta());
            assert_eq!(sent(&around).len(), 0);
            hears(engine, &mut around, &beacon(2), on, meta());
            for _ in 0..2 {
                answers(engine, &mut around, VOICE, Air::Ack);
            }
            assert_eq!(sent(&around).len(), 3);
        });
    }
}

/// Behind a move to a wider channel of the same primary nothing is silent: what every writer has goes at once. What the
/// station was asked to keep back it keeps.
#[test]
fn a_station_goes_on_as_its_channel_widens() {
    for (rests_on, sends) in [(false, 3), (true, 0)] {
        on_open(|engine, mut around| {
            if rests_on {
                rests(engine, &mut around);
            }
            moves_as(engine, &mut around, Leaves::Widens);
            wants(engine, &mut around);
            for _ in 0..2 * usize::from(!rests_on) {
                answers(engine, &mut around, VOICE, Air::Ack);
            }
            assert_eq!(sent(&around).len(), sends);
        });
    }
}

/// The access point's first data behind the move is taken, and ends the silence as a beacon does.
#[test]
fn data_from_the_new_channel_is_taken_and_ends_the_silence() {
    on_open(|engine, mut around| {
        moves(engine, &mut around);
        offers(engine, &mut around, 1);
        assert_eq!(sent(&around).len(), 0);
        let on = around.port.channel();
        hears(engine, &mut around, &qos_data(1, 9), on, meta());
        assert_eq!(around.net.received.len(), 1);
        assert_eq!(sent(&around).len(), 1);
    });
}

/// What was given in a silence ends by its time, and an interface that stops in one ends all the same.
#[test]
fn a_silence_keeps_no_end_back() {
    on_open(|engine, mut around| {
        rests(engine, &mut around);
        let order = order(FrameClass::Management, OPEN);
        given(engine, &mut around, order, |frame| frame.then(Then::Unlink));
        let asks = requests(UP0);
        command(engine, &mut around, asks);
        command(engine, &mut around, StationCommand::Stop(tickets().stop));
        assert!(ends(engine, &mut around).0.is_empty());
        around.micros = order.until.as_micros();
        let _ = engine.due(&mut around.turn());
        let (ends, _) = ends(engine, &mut around);
        let over = FrameEnd::NotSent(Unsent::Over);
        assert!(ends.contains(&End::Frame(over)), "{ends:?}");
        let unlinked = FrameEnd::NotSent(Unsent::NoLink);
        assert!(ends.contains(&End::Asked(unlinked)), "{ends:?}");
        assert_eq!(ends.last(), Some(&End::Stopped));
        assert_eq!(sent(&around).len(), 0);
    });
}

/// A silence takes nothing from what the link was held for: behind it a link that waited for its
/// controller waits, and one whose Message 4 went opens by a frame under its key.
#[test]
fn a_link_is_behind_a_silence_as_it_was_before() {
    for went in [false, true] {
        running::<StationModel, _>(|run| {
            let mut slot = Ground::<RoomOf<Station<'_, '_>>>::new();
            let (engine, mut around) = protecting_over_qos(run, &mut slot);
            linked(&mut *engine, |peer| {
                let _ = peer.hold(&mut around.turn());
            });
            if went {
                given(engine, &mut around, order(EAPOL, OPEN), |frame| {
                    frame.behind(keys(1)).then(Then::Release)
                });
                answers(engine, &mut around, VOICE, Air::NoAck);
                answers(engine, &mut around, VOICE, Air::NoAck);
                let _ends = ends(engine, &mut around);
            }
            let before = sent(&around).len();
            moves(engine, &mut around);
            offers(engine, &mut around, 1);
            let on = around.port.channel();
            hears(engine, &mut around, &beacon(1), on, meta());
            assert_eq!(sent(&around).len(), before);
            hears(
                engine,
                &mut around,
                &ciphered(&qos_data(1, 9), 1),
                on,
                verified(),
            );
            assert_eq!(sent(&around).len(), before + usize::from(went));
        });
    }
}
