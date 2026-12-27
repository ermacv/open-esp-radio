//! The rates of a link's data: they are its controller's, which lives as long as the link, and go
//! as the port sends them on its channel now.

use super::moves::tuned_to;
use super::*;
use oer_protocols_ieee80211_wire::channel::{Channel, ChannelWidth};

type Two<'r, 'id> = ApEngine<'r, 'id, 2, 3, 8>;
type Beside<'id> = Around<'id, AccessPointModel<2>>;

const SLOW: PhyRate = PhyRate::Legacy(LegacyRate::Ofdm12M);

fn on_clients(act: impl for<'e, 'id> FnOnce(&'e mut Two<'e, 'id>, Beside<'id>)) {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<Two<'_, '_>>>::uninit();
        let (engine, around) = access_point(run, &mut slot, 8);
        act(engine, around);
    });
}

/// `id` for `client` goes and is acknowledged; the rate it went at.
fn goes<'id>(
    engine: &mut Two<'_, 'id>,
    around: &mut Beside<'id>,
    (client, id): ([u8; 6], u32),
) -> PhyRate {
    around.net.offer(id, WmmUserPriority::UP0, client);
    around.port.set_air(BEST_EFFORT, Air::Hold);
    let _ = engine.offered(&mut around.turn());
    around.port.set_air(BEST_EFFORT, Air::Ack);
    let _ = engine.transmitted(&mut around.turn());
    around.port.published().last().expect("it went").rate
}

/// The controller of client `peer`.
fn of_client<R>(
    engine: &mut Two<'_, '_>,
    peer: u8,
    mut tell: impl FnMut(&mut Fixed) -> R,
) -> Option<R> {
    let mut told = None;
    engine.each(&mut |place, rates| {
        if place == peer {
            told = Some(tell(rates));
        }
    });
    told
}

/// Each client's data goes by its own controller, and an end teaches that one alone.
#[test]
fn a_clients_controller_is_its_own() {
    on_clients(|engine, mut around| {
        of_client(engine, 1, |rates| rates.plan = once(SLOW)).unwrap();
        assert_eq!(goes(engine, &mut around, (CLIENT_A, 1)), SINGLE);
        assert_eq!(goes(engine, &mut around, (CLIENT_B, 2)), SLOW);
        assert_eq!(goes(engine, &mut around, (CLIENT_B, 3)), SLOW);
        assert_eq!(of_client(engine, 0, |rates| rates.lessons), Some(1));
        assert_eq!(of_client(engine, 1, |rates| rates.lessons), Some(2));
    });
}

/// What `client` was offered as `id` went once for each of `air`, in their order.
fn tried<'id>(
    engine: &mut Two<'_, 'id>,
    around: &mut Beside<'id>,
    (client, id): ([u8; 6], u32),
    airs: &[Air],
) {
    around.port.set_air(BEST_EFFORT, Air::Hold);
    around.net.offer(id, WmmUserPriority::UP0, client);
    let _ = engine.offered(&mut around.turn());
    for air in airs {
        let before = around.port.published().len();
        around.port.set_air(BEST_EFFORT, *air);
        around.micros += 100;
        let _ = engine.transmitted(&mut around.turn());
        around.port.set_air(BEST_EFFORT, Air::Hold);
        assert!(around.port.published().len() <= before + 1);
    }
}

/// A frame that goes alone teaches once, as it leaves: with every attempt in which it was on the
/// air, whether the last was acknowledged or its plan ran out. One that never was teaches nothing,
/// and none does while it waits for its next attempt.
#[test]
fn a_frame_alone_teaches_once_as_it_leaves() {
    use MpduOutcome::{Acknowledged, Unacknowledged};
    let four = RetryPlan::new(RetryStage {
        rate: SINGLE,
        transmissions: NonZeroU8::new(4).unwrap(),
    });
    let miss = Air::NoAck;
    let away = Air::NoCts;
    for (airs, taught) in [
        (&[Air::Ack][..], &[(1, Acknowledged)][..]),
        (&[miss, miss, Air::Ack], &[(3, Acknowledged)]),
        (&[miss, away, Air::Ack], &[(2, Acknowledged)]),
        (&[miss, miss, miss], &[]),
        (&[miss, miss, miss, miss], &[(4, Unacknowledged)]),
        (&[away, miss, away, miss], &[(2, Unacknowledged)]),
        (&[away, away, away, away], &[]),
    ] {
        on_clients(|engine, mut around| {
            plans(engine, four);
            tried(engine, &mut around, (CLIENT_A, 1), airs);
            let learned = of_client(engine, 0, |rates| rates.alone.clone());
            assert_eq!(learned.unwrap(), taught, "{airs:?}");
            let told = airs.iter().map(|air| match air {
                Air::Ack => AloneEnd::Acknowledged,
                Air::NoCts => AloneEnd::NoAir,
                _ => AloneEnd::Unanswered,
            });
            assert!(around.seen.1.iter().copied().eq(told), "each end is told");
        });
    }
}

/// A frame that waits for its next attempt while its time runs out is given up as its turn comes,
/// with no chain to end: it teaches then. One that waited unsent teaches nothing.
#[test]
fn a_frame_whose_time_ran_out_teaches_its_attempts() {
    for (airs, taught) in [
        (
            &[Air::NoAck, Air::NoAck][..],
            &[(2, MpduOutcome::Unacknowledged)][..],
        ),
        (&[Air::TakenBack], &[]),
    ] {
        on_clients(|engine, mut around| {
            let four = RetryStage {
                rate: SINGLE,
                transmissions: NonZeroU8::new(4).unwrap(),
            };
            plans(engine, RetryPlan::new(four));
            tried(engine, &mut around, (CLIENT_A, 1), &airs[..airs.len() - 1]);
            // The gate closes over the last chain, so its frame waits in the port.
            let _ = close_gate!(ap_flowing(&mut *engine), around);
            around.port.set_air(BEST_EFFORT, *airs.last().unwrap());
            let _ = engine.transmitted(&mut around.turn());
            assert_eq!(laid(&around), [1], "it waits");
            assert_eq!(lessons(engine), 0);
            around.micros += AP_LIFETIME.as_micros();
            let _ = open_gate!(ap_flowing(&mut *engine), around);
            let _ = engine.round(&mut around.turn());
            assert!(laid(&around).is_empty());
            let learned = of_client(engine, 0, |rates| rates.alone.clone());
            assert_eq!(learned.unwrap(), taught);
        });
    }
}

/// The controller ends with its link: the next one in the same place is made of its own peer, and
/// has nothing of what the last one learned.
#[test]
fn a_new_link_knows_nothing_of_the_last_one() {
    on_clients(|engine, mut around| {
        of_client(engine, 0, |rates| rates.plan = once(SLOW)).unwrap();
        assert_eq!(goes(engine, &mut around, (CLIENT_A, 1)), SLOW);
        {
            let mut data = ap_flowing(&mut *engine);
            let PeerPlace::Linked(client) = data.client(Client::new(0).unwrap()) else {
                panic!("the client is linked");
            };
            let _ = client.unlink(&mut around.turn());
        }
        assert_eq!(of_client(engine, 0, |_| ()), None);
        let mut link = client_link(CLIENT_A);
        link.rates.metric = LinkMetric::new(Dbm::new(-80), Dbm::new(-95));
        link.rates.peer.legacy_rates =
            NegotiatedLegacyRates::from_rate_elements(&[2, 4], &[]).unwrap();
        let made = (link.rates.peer, link.rates.metric);
        {
            let mut data = ap_flowing(&mut *engine);
            let PeerPlace::Free(free) = data.client(Client::new(0).unwrap()) else {
                panic!("the client left");
            };
            let _ = free.link(link, Carrying::Carrying, &mut around.turn());
        }
        let now = of_client(engine, 0, |rates| (rates.lessons, rates.made));
        assert_eq!(now, Some((0, made)));
        assert_eq!(goes(engine, &mut around, (CLIENT_A, 2)), SINGLE);
    });
}

fn wide(rate: PhyRate) -> PhyRate {
    Heeds::Width.at(rate, Width::Mhz40)
}

/// The radio's channel is `width` wide from here on; its gate is shut over the move.
fn as_wide_as<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>, width: ChannelWidth) {
    let _ = close_gate!(ap_flowing(&mut *engine), around);
    let _ = engine.round(&mut around.turn());
    assert_eq!(engine.gate.is(), GateIs::Shut);
    tuned_to(around, Channel::ghz2_4(1, width).unwrap());
    let _ = open_gate!(ap_flowing(&mut *engine), around);
}

/// The channel becomes narrower under a link: its data goes at the same MCS on it, as wide as the
/// channel is.
#[test]
fn a_link_keeps_its_mcs_on_a_narrower_channel() {
    on_clients(|engine, mut around| {
        plans(engine, once(ht()));
        as_wide_as(engine, &mut around, ChannelWidth::Mhz40Above);
        assert_eq!(goes(engine, &mut around, (CLIENT_A, 1)), wide(ht()));
        as_wide_as(engine, &mut around, ChannelWidth::Mhz20);
        assert_eq!(goes(engine, &mut around, (CLIENT_A, 2)), ht());
    });
}

/// A frame that missed at 40 MHz waits over the move to a channel of 20: its rate is asked anew as
/// it goes again, and no rate of the last channel goes on this one.
#[test]
fn a_frame_that_waited_over_a_move_goes_at_a_rate_of_the_new_channel() {
    on_clients(|engine, mut around| {
        let two = RetryStage {
            transmissions: NonZeroU8::new(2).unwrap(),
            ..*once(ht()).first()
        };
        plans(engine, RetryPlan::new(two));
        as_wide_as(engine, &mut around, ChannelWidth::Mhz40Above);
        around.net.offer(1, WmmUserPriority::UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        // The gate closes over the chain, whose miss leaves the frame in the port.
        let _ = close_gate!(ap_flowing(&mut *engine), around);
        around.port.set_air(BEST_EFFORT, Air::NoAck);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(engine.gate.is(), GateIs::Shut);
        assert_eq!(laid(&around), [1], "it waits");
        tuned_to(
            &mut around,
            Channel::ghz2_4(1, ChannelWidth::Mhz20).unwrap(),
        );
        let _ = open_gate!(ap_flowing(&mut *engine), around);
        let went = around.port.published().iter().map(|went| went.rate);
        assert_eq!(went.collect::<Vec<_>>(), [wide(ht()), ht()]);
    });
}

/// A controller that names no rate of the present channel does not stop its peer's data: it goes
/// at the slowest rate that both sides have.
#[test]
fn a_plan_that_the_channel_does_not_carry_goes_at_the_slowest_rate() {
    on_clients(|engine, mut around| {
        engine.each(&mut |_, rates| {
            rates.plan = once(wide(ht()));
            rates.heeds = Heeds::Nothing;
        });
        let slowest = PhyRate::Legacy(LegacyRate::Ofdm6M);
        assert_eq!(goes(engine, &mut around, (CLIENT_A, 1)), slowest);
    });
}

/// On a channel of 40 MHz a rate is asked for as wide as the port sends, not as it receives: a
/// rate asked wider is none of its, and the slowest one would go in its place.
#[test]
fn a_rate_is_asked_no_wider_than_the_port_sends() {
    use super::super::rates::width_on;
    use oer_protocols_ieee80211_contracts_lower_mac::{LowerMacCapabilities, RateSupport};
    use oer_protocols_ieee80211_core_upper_mac::protection::Widest;
    struct SendsNarrow;
    impl Ieee80211Capabilities for SendsNarrow {
        const CAPS: LowerMacCapabilities = LowerMacCapabilities {
            rates: RateSupport {
                ht_widths: Width::Mhz20.set(),
                ..ModelCaps::CAPS.rates
            },
            ..ModelCaps::CAPS
        };
    }
    let on = |width| Channel::ghz2_4(6, width).unwrap();
    for above in [ChannelWidth::Mhz40Above, ChannelWidth::Mhz40Below] {
        let above = on(above);
        assert_eq!(width_on::<ModelCaps>(above, Widest::Channel), Width::Mhz40);
        assert_eq!(width_on::<ModelCaps>(above, Widest::Mhz20), Width::Mhz20);
        assert_eq!(
            width_on::<SendsNarrow>(above, Widest::Channel),
            Width::Mhz20
        );
    }
    let twenty = on(ChannelWidth::Mhz20);
    assert_eq!(width_on::<ModelCaps>(twenty, Widest::Channel), Width::Mhz20);
}
