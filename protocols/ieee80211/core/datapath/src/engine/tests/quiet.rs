//! The intervals in which a station's network is silent: what goes before one, that nothing goes within
//! it, and what it leaves behind.

use super::commanded::{
    Beside, End, Station, UP0, VOICE, answers, ends, given, order, sent, tickets,
};
use super::receive::{addba, meta, on_open, qos_data, tags};
use super::*;
use crate::cost::transmission_air;
use crate::events::NextChain::{Held, Ready, Went as Goes};
use crate::quiet::QuietInterval;
use oer_protocols_ieee80211_contracts_lower_mac::{ManagementTxPlan, PortRates as _, TxResponse};
use oer_protocols_ieee80211_wire::ampdu::PsduOctets;
use oer_protocols_ieee80211_wire::channel::{Channel, ChannelWidth};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::phy::PhyRate;

const TU: u64 = 1_024;
const BEST_EFFORT: WmmAccessCategory = WmmAccessCategory::BestEffort;
const OPEN: FrameProtection = FrameProtection::Unprotected;

/// The network is silent from `from` to `until` microseconds.
fn says<'id>(engine: &mut Station<'_, 'id>, around: &mut Beside<'id>, span: Option<(u64, u64)>) {
    let on = around.port.channel();
    let quiet = span.map(|(from, until)| {
        QuietInterval::new(Instant::from_micros(from), Instant::from_micros(until), on).unwrap()
    });
    let _ = engine.command(
        StationCommand::Quiet(tickets().quiet, quiet),
        &mut around.turn(),
    );
    assert_eq!(ends(engine, around).0, [End::Quiet(Done::Done)]);
}

fn offers<'id>(engine: &mut Station<'_, 'id>, around: &mut Beside<'id>, id: u32) {
    around.net.offer(id, UP0, DESTINATION);
    let _ = engine.offered(&mut around.turn());
}

fn how(around: &Beside<'_>) -> SaysHow {
    SaysHow {
        plan: ManagementTxPlan::new(LegacyRate::Ofdm6M, core::num::NonZeroU8::MIN),
        until: Instant::from_micros(around.micros).saturating_add(Duration::from_secs(1)),
    }
}

/// The contention windows, among the rest of the plane.
fn windows(engine: &Station<'_, '_>) -> std::string::String {
    engine.parts.0.plane.key(|_| std::string::String::new())
}

/// A word of the station's, which the engine writes.
fn is<'id>(engine: &mut Station<'_, 'id>, around: &mut Beside<'id>, is: StationIs) {
    let how = how(around);
    let _ = engine.command(
        StationCommand::Is(tickets().is, is, how),
        &mut around.turn(),
    );
}

/// The time comes at which the engine asked to be looked at.
fn deadline<'id>(engine: &mut Station<'_, 'id>, around: &mut Beside<'id>) -> u64 {
    let deadline = engine.deadline().expect("something waits");
    around.micros = deadline.as_micros();
    let _ = engine.due(&mut around.turn());
    deadline.as_micros()
}

/// Before an interval each writer's frame goes while its whole exchange ends by the beginning, and is
/// given to the port for no longer than that. One microsecond later none goes, and none within the
/// interval; each goes behind it, by the engine's own asking.
#[test]
fn nothing_is_on_the_air_from_the_beginning_to_the_end() {
    type Writes = for<'e, 'id> fn(&mut Station<'e, 'id>, &mut Beside<'id>);
    let writers: [Writes; 4] = [
        |engine, around| offers(engine, around, 1),
        |engine, around| {
            given(
                engine,
                around,
                order(FrameClass::Management, OPEN),
                |frame| frame,
            );
        },
        |engine, around| is(engine, around, StationIs::Home),
        |engine, around| {
            around.port.land(&addba(0), meta());
            let _ = engine.received(&mut around.turn());
            let _ = engine.round(&mut around.turn());
        },
    ];
    for (writer, writes) in writers.into_iter().enumerate() {
        // How long the chain may wait that goes `gap` before the beginning.
        let waits = |gap: u64| {
            let mut waits = None;
            on_open(|engine, mut around| {
                let from = around.micros + 50_000;
                says(engine, &mut around, Some((from, from + 9_000)));
                around.micros = from - gap;
                writes(engine, &mut around);
                let went = around.port.published().first();
                waits = went.map(|went| went.lifetime.time_units().get());
                if waits.is_none() {
                    assert_eq!(deadline(engine, &mut around), from + 9_000);
                    assert_eq!(sent(&around).len(), 1);
                    assert!(!sent(&around)[0][1] & 0x08 != 0, "no retry");
                }
            });
            waits
        };
        assert_eq!(waits(0), None, "the gap is over as the turn begins");
        // The first gap in which it goes, to a microsecond.
        let (mut none, mut goes) = (0, 20_000);
        while goes - none > 1 {
            let gap = (none + goes) / 2;
            if waits(gap).is_some() {
                goes = gap;
            } else {
                none = gap;
            }
        }
        assert!(goes > TU, "{goes}");
        assert_eq!(waits(goes), Some(1), "writer {writer}, {goes}");
        assert_eq!(waits(goes + 5 * TU - 1), Some(5));
        assert_eq!(waits(goes + 5 * TU), Some(6));
    }
}

/// What is counted is the PPDU, a SIFS and the answer, as they last.
#[test]
fn the_exchange_ends_as_the_interval_begins() {
    let frame = PsduOctets::new(24 + 4);
    let rate = PhyRate::Legacy(LegacyRate::Ofdm6M);
    let exchange = transmission_air(rate, frame, TxResponse::Ack).unwrap();
    for (beside, goes) in [(0, true), (8, false)] {
        on_open(|engine, mut around| {
            let from = around.micros + 50_000;
            says(engine, &mut around, Some((from, from + 9_000)));
            // The Null is laid a turn later, which is one microsecond.
            around.micros = from - TU - exchange.as_micros() - 1 + beside;
            is(engine, &mut around, StationIs::Home);
            let went = sent(&around);
            assert_eq!(went.len(), usize::from(goes));
            assert!(
                went.iter()
                    .all(|mpdu| mpdu.len() + 4 == 28 || mpdu.len() + 4 == 30)
            );
        });
    }
}

/// An aggregate is as long as the time before the interval lets it be, and its frames that did not join
/// go behind it, in their order.
#[test]
fn an_aggregate_is_shorter_before_an_interval() {
    let frames = |gap: Option<u64>| {
        let mut lengths = Vec::new();
        running::<StationModel, _>(|run| {
            let mut slot = Ground::<RoomOf<Station<'_, '_>>>::new();
            let (engine, mut around) = station(run, &mut slot, 8, 8, HOUR);
            linked(&mut *engine, |peer| agree(peer, UP0, 8, &mut around));
            around.port.set_air(BEST_EFFORT, Air::Hold);
            let from = around.micros + 50_000;
            if let Some(gap) = gap {
                says(engine, &mut around, Some((from, from + 9_000)));
                around.micros = from - gap;
            }
            for id in 1..=6 {
                around.net.offer(id, UP0, DESTINATION);
            }
            let _ = engine.offered(&mut around.turn());
            if around.port.published().is_empty() {
                deadline(engine, &mut around);
            }
            answers(engine, &mut around, BEST_EFFORT, Air::Ack);
            if engine.deadline().is_some() {
                deadline(engine, &mut around);
            }
            let went = around.port.published().iter();
            lengths = went.map(|went| went.frames.len()).collect();
            let named: Vec<_> = sent(&around)
                .iter()
                .filter_map(|mpdu| named(mpdu))
                .collect();
            assert!(named.is_sorted(), "{named:?}");
        });
        lengths
    };
    let free = frames(None);
    assert!(free[0] > 2, "{free:?}");
    let first: Vec<_> = (0..40)
        .map(|step| frames(Some(TU + 50 * step))[0])
        .collect();
    // The longest is reached before the largest gap, and there are shorter ones before that.
    assert!(
        first.iter().any(|length| (1..free[0]).contains(length)),
        "{first:?}"
    );
    assert_eq!(first.last(), Some(&free[0]), "{first:?}");
}

/// Where the bound lets the head through and no second frame beside it, the head goes alone, for as long as
/// its own exchange leaves, and the second behind the interval.
#[test]
fn a_head_goes_alone_where_no_second_frame_ends_in_time() {
    let first = |gap: u64| {
        let mut went = (0, 0);
        running::<StationModel, _>(|run| {
            let mut slot = Ground::<RoomOf<Station<'_, '_>>>::new();
            let (engine, mut around) = station(run, &mut slot, 8, 8, HOUR);
            linked(&mut *engine, |peer| agree(peer, UP0, 8, &mut around));
            around.port.set_air(BEST_EFFORT, Air::Hold);
            let from = around.micros + 50_000;
            says(engine, &mut around, Some((from, from + 9_000)));
            around.micros = from - gap;
            around.net.offer(1, UP0, DESTINATION);
            around.net.offer(2, UP0, DESTINATION);
            let _ = engine.offered(&mut around.turn());
            if let Some(chain) = around.port.published().first() {
                went = (chain.frames.len(), chain.lifetime.time_units().get());
            }
            answers(engine, &mut around, BEST_EFFORT, Air::Ack);
            if engine.deadline().is_some() {
                deadline(engine, &mut around);
            }
            let all: Vec<_> = sent(&around)
                .iter()
                .filter_map(|mpdu| named(mpdu))
                .collect();
            assert_eq!(all, [1, 2]);
        });
        went
    };
    let all: Vec<_> = (0..600).map(|more| first(TU + more)).collect();
    let alone = all.iter().position(|went| went.0 == 1).unwrap();
    let both = all.iter().position(|went| went.0 == 2).unwrap();
    assert!(alone < both, "{alone} {both}");
    assert!(all[..alone].iter().all(|went| went.0 == 0));
    // Each has one time unit at the gap from which on it goes, and there is none without.
    assert!(all[alone..both].iter().all(|went| *went == (1, 1)));
    assert!(all[both..].iter().all(|went| *went == (2, 1)));
}

/// A chain that the beginning takes back from its queue made no attempt: it goes again as it was, with the
/// window where it stood, and its writer is told of its one end.
#[test]
fn what_an_interval_took_back_goes_again_as_it_was() {
    on_open(|engine, mut around| {
        let from = around.micros + 20_000;
        says(engine, &mut around, Some((from, from + 9_000)));
        offers(engine, &mut around, 1);
        // It goes once by its plan.
        is(engine, &mut around, StationIs::Home);
        let window = windows(engine);
        assert_eq!(sent(&around).len(), 2);
        around.micros = from;
        answers(engine, &mut around, BEST_EFFORT, Air::TakenBack);
        answers(engine, &mut around, VOICE, Air::TakenBack);
        assert!(ends(engine, &mut around).0.is_empty(), "it is owed");
        assert_eq!(sent(&around).len(), 2, "nothing within it");
        assert_eq!(windows(engine), window);
        assert_eq!(deadline(engine, &mut around), from + 9_000);
        let went = sent(&around);
        assert_eq!(went.len(), 4);
        for again in &went[2..] {
            // The Retry bit alone may say that it was given to the port before.
            assert!(went[..2].iter().any(|first| first[22..] == again[22..]));
        }
        answers(engine, &mut around, VOICE, Air::Ack);
        assert_eq!(ends(engine, &mut around).0, [End::Is(FrameEnd::Delivered)]);
    });
}

/// An interval that is told of as a chain is on the air already ends nothing of it: its end is settled as
/// any, and nothing goes behind it before the interval is over.
#[test]
fn a_chain_that_is_on_the_air_as_an_interval_begins_ends_as_any() {
    for air in [Air::Ack, Air::NoAck] {
        on_open(|engine, mut around| {
            offers(engine, &mut around, 1);
            offers(engine, &mut around, 2);
            assert_eq!(sent(&around).len(), 1);
            let from = around.micros;
            says(engine, &mut around, Some((from, from + 9_000)));
            answers(engine, &mut around, BEST_EFFORT, air);
            assert_eq!(sent(&around).len(), 1);
            deadline(engine, &mut around);
            let again = sent(&around).last().and_then(|mpdu| named(mpdu));
            // By its plan here a frame goes once.
            assert_eq!(again, Some(2));
        });
    }
}

/// A chain that was made ready behind another goes behind its end while it ends by the beginning, and
/// waits for the interval's end where it does not.
#[test]
fn a_ready_chain_goes_before_an_interval_or_behind_it() {
    for (gap, goes) in [(20_000, true), (TU, false), (0, false)] {
        running::<StationModel, _>(|run| {
            let mut slot = Ground::<RoomOf<Station<'_, '_>>>::new();
            let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
            linked(&mut *engine, |peer| agree(peer, UP0, 2, &mut around));
            around.port.set_air(BEST_EFFORT, Air::Hold);
            let from = around.micros + 50_000;
            says(engine, &mut around, Some((from, from + 9_000)));
            for id in 0..=6 {
                around.net.offer(id, UP0, DESTINATION);
            }
            let _ = engine.offered(&mut around.turn());
            answers(engine, &mut around, BEST_EFFORT, Air::Ack);
            assert_eq!(around.seen.2.last(), Some(&Ready));
            around.seen.2.clear();
            let before = sent(&around).len();
            around.micros = from - gap;
            answers(engine, &mut around, BEST_EFFORT, Air::Ack);
            assert_eq!(around.seen.2[0], if goes { Goes } else { Held });
            assert_eq!(sent(&around).len() > before, goes);
            if !goes {
                deadline(engine, &mut around);
                assert!(sent(&around).len() > before);
            }
        });
    }
}

/// Within an interval what comes is taken, and the last word of the network holds alone: none, or
/// another interval. With the link its word ends too.
#[test]
fn the_last_word_holds_alone_and_what_comes_is_taken() {
    on_open(|engine, mut around| {
        let now = around.micros;
        says(engine, &mut around, Some((now, now + 90_000)));
        offers(engine, &mut around, 1);
        around.port.land(&qos_data(1, 9), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [9]);
        says(engine, &mut around, Some((now, now + 9_000)));
        assert_eq!(sent(&around).len(), 0);
        assert_eq!(deadline(engine, &mut around), now + 9_000);
        assert_eq!(sent(&around).len(), 1);
        assert_eq!(engine.deadline(), None, "it is over");
        answers(engine, &mut around, BEST_EFFORT, Air::Ack);

        let now = around.micros;
        says(engine, &mut around, Some((now, now + 90_000)));
        offers(engine, &mut around, 2);
        assert_eq!(sent(&around).len(), 1);
        says(engine, &mut around, None);
        assert_eq!(sent(&around).len(), 2);
        answers(engine, &mut around, BEST_EFFORT, Air::Ack);

        let now = around.micros;
        says(engine, &mut around, Some((now, now + 90_000)));
        let _ = engine.command(StationCommand::Unlink(tickets().unlink), &mut around.turn());
        assert_eq!(ends(engine, &mut around).0, [End::Unlinked]);
        assert_eq!(engine.deadline(), None);
        // Without a link there is no network.
        let quiet = StationCommand::Quiet(tickets().quiet, None);
        let _ = engine.command(quiet, &mut around.turn());
        assert_eq!(ends(engine, &mut around).0, [End::Quiet(Done::Stopped)]);
    });
}

/// An MSDU that lay in the port as an interval began is given up by its age behind it, as anywhere. No
/// buffer is lent within one, so what the network has keeps it there and goes.
#[test]
fn a_frame_grows_old_within_an_interval() {
    on_open(|engine, mut around| {
        offers(engine, &mut around, 1);
        let now = around.micros;
        says(engine, &mut around, Some((now, now + 3_000_000)));
        answers(engine, &mut around, BEST_EFFORT, Air::TakenBack);
        offers(engine, &mut around, 2);
        assert_eq!(laid(&around), [1]);
        assert_eq!(deadline(engine, &mut around), now + 3_000_000);
        let went: Vec<_> = sent(&around).iter().map(|mpdu| named(mpdu)).collect();
        assert_eq!(went, [Some(1), Some(2)]);
        assert!(!laid(&around).contains(&1));
    });
}

/// A radio that left to scan is bound on no other channel, and on the network's own as at home: a probe
/// waits there for the end.
#[test]
fn a_probe_of_another_channel_goes_within_an_interval() {
    for (number, goes) in [(None, false), (Some(11), true)] {
        on_open(|engine, mut around| {
            let home = around.port.channel();
            let number = number.unwrap_or(home.number());
            let on = Channel::ghz2_4(number, ChannelWidth::Mhz20).unwrap();
            let now = around.micros;
            says(engine, &mut around, Some((now, now + 9_000)));
            let EngineGate::Open(open) = engine.gate_now() else {
                panic!("the gate is open");
            };
            let turn = around.turn();
            let _ = open.leaves(&Leaves::Station, turn.port, turn.now).unwrap();
            let _ = engine.round(&mut around.turn());
            super::moves::tuned_to(&mut around, on);
            let live = around.live.take().expect("the radio runs");
            let EngineGate::Shut(shut) = engine.gate_now() else {
                panic!("the gate is shut");
            };
            let turn = around.turn();
            let there = Arrival::There(Leaves::Station);
            let _ = shut.arrives(&there, &live, turn.port, turn.now);
            around.live = Some(live);
            let probe = FrameOrder {
                goes: FrameGoes::On(on),
                ..order(FrameClass::Probe, OPEN)
            };
            given(engine, &mut around, probe, |frame| frame);
            offers(engine, &mut around, 1);
            assert_eq!(sent(&around).len(), usize::from(goes));
            if !goes {
                deadline(engine, &mut around);
            }
            // The data waits for the radio, whatever its network says.
            assert_eq!(sent(&around).len(), 1);
        });
    }
}

/// Our access point beside the station is another network: it sends within the interval, and the station's
/// frames go behind it. All the air that the clients had meanwhile gives the station no more than its turn.
#[test]
fn our_access_point_goes_on_within_an_interval() {
    super::both::on_both(|engine, mut around| {
        let on = around.port.channel();
        let now = around.micros;
        let over = now + 9_000;
        let quiet = QuietInterval::new(Instant::from_micros(now), Instant::from_micros(over), on);
        engine.parts.0.plane.quiet_is(quiet);
        super::both::offer(engine, &mut around, ACCESS_POINT_ADDRESS, 1..20);
        super::both::offer(engine, &mut around, CLIENT_A, 100..130);
        for _ in 0..10 {
            super::both::ends(engine, &mut around, Air::Ack);
        }
        let went = super::both::went(&around);
        assert!(
            went.len() > 9 && went.iter().all(|id| *id >= 100),
            "{went:?}"
        );
        around.micros = engine.deadline().unwrap().as_micros();
        assert_eq!(around.micros, over);
        let _ = engine.due(&mut around.turn());
        for _ in 0..10 {
            super::both::ends(engine, &mut around, Air::Ack);
        }
        let behind = super::both::went(&around)[went.len()..].to_vec();
        let of_it = behind.iter().filter(|id| **id < 100).count();
        assert!((4..=6).contains(&of_it), "{behind:?}");
    });
}
