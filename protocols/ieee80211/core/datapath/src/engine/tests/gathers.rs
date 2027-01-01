//! A chain on a free air while the network, below the data's level on its hart, still holds buffers of the queue.

use super::*;
use crate::network::BelowTheLevel;

const UP0: WmmUserPriority = WmmUserPriority::UP0;
const VOICE: WmmUserPriority = WmmUserPriority::ALL[6];

type Engine<'r, 'id> = StationEngine<'r, 'id, 8>;
type Two<'r, 'id> = ApEngine<'r, 'id, 2, 3, 8>;

/// The tests' network, on the hart of the data's level.
struct Below<'n, G>(&'n mut Net<G>);

impl<const PEERS: usize> Sends<ModelRoom, PEERS, MSDU>
    for Below<'_, Grant<ModelRoom, PEERS, MSDU>>
{
    const BUFFERS: usize = usize::MAX;
    type Stands = BelowTheLevel;

    fn linked(&mut self, peer: Peer<PEERS>, station: Eui48, sleeps: Duration) {
        self.0.linked(peer, station, sleeps);
    }
    fn left(&mut self, peer: Peer<PEERS>) {
        self.0.left(peer);
    }
    fn raised(&mut self, into: &mut QueueSet<PEERS>) {
        self.0.raised(into);
    }
    type Way<'n>
        = <Net<Grant<ModelRoom, PEERS, MSDU>> as Sends<ModelRoom, PEERS, MSDU>>::Way<'n>
    where
        Self: 'n;

    fn way(&mut self, peer: Peer<PEERS>) -> GrantWay<Self::Way<'_>> {
        self.0.way(peer)
    }
    fn answer(&mut self) -> Option<Answer<ModelRoom, PEERS, MSDU>> {
        self.0.answer()
    }
}

impl<G, const PEERS: usize> Receives<ModelLent, PEERS> for Below<'_, G> {
    fn round_begins(&mut self) {}
    type Cell<'n>
        = <Net<G> as Receives<ModelLent, PEERS>>::Cell<'n>
    where
        Self: 'n;
    type Places<'n>
        = <Net<G> as Receives<ModelLent, PEERS>>::Places<'n>
    where
        Self: 'n;

    fn room(&self, peer: Peer<PEERS>) -> Room {
        Receives::<ModelLent, PEERS>::room(&*self.0, peer)
    }
    fn give(
        &mut self,
        peer: Peer<PEERS>,
        first: First,
        most: NonZeroU16,
    ) -> Gives<Self::Cell<'_>, Self::Places<'_>> {
        Receives::<ModelLent, PEERS>::give(&mut *self.0, peer, first, most)
    }
    fn places(&mut self, peer: Peer<PEERS>, most: NonZeroU16) -> GivesPlaces<Self::Places<'_>> {
        Receives::<ModelLent, PEERS>::places(&mut *self.0, peer, most)
    }
}

/// An intake of `$engine`, or its section `$does`, whose network runs below the data's level.
macro_rules! intake {
    ($engine:expr, $around:expr) => {
        intake!($engine, $around, offered)
    };
    ($engine:expr, $around:expr, $does:ident) => {{
        $around.micros += 1;
        let mut turn: Turn<'_, _, (Below<'_, _>, Seen, Controller, FixedDraws)> = Turn {
            port: &mut $around.port,
            network: &mut Below(&mut $around.net),
            events: &mut $around.seen,
            told: &mut $around.told,
            draws: &mut $around.draws,
            now: Instant::from_micros($around.micros),
        };
        let _ = $engine.$does(&mut turn);
    }};
}

/// The MSDUs of each publication, by name.
macro_rules! went {
    ($around:expr) => {
        $around
            .port
            .published()
            .iter()
            .map(|went| {
                let frames = went.frames.iter();
                frames.filter_map(|frame| named(frame)).collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
}

/// A station with an agreement of four, whose network answers when the test says so.
fn on_station(test: impl for<'e, 'id> FnOnce(&'e mut Engine<'e, 'id>, Around<'id, StationModel>)) {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<Engine<'_, '_>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 4, HOUR);
        linked(&mut *engine, |peer| agree(peer, UP0, 4, &mut around));
        around.net.pace = Pace::Later;
        test(engine, around);
    });
}

/// The first frame of a stream waits for those that buffers are out for, and they go as one chain.
#[test]
fn what_is_not_whole_waits_for_the_buffers_that_are_out() {
    on_station(|engine, mut around| {
        for id in 1..=3 {
            around.net.offer(id, UP0, DESTINATION);
        }
        intake!(engine, around);
        for left in [2, 1] {
            around.net.answer_oldest();
            intake!(engine, around);
            assert_eq!(around.net.held.len(), left);
            assert_eq!(went!(around), Vec::<Vec<u32>>::new());
        }
        around.net.answer_oldest();
        intake!(engine, around);
        assert_eq!(went!(around), [[1, 2, 3]]);
    });
}

/// A buffer that comes back unused ends the wait as a frame does.
#[test]
fn a_buffer_that_comes_back_unused_ends_the_wait() {
    on_station(|engine, mut around| {
        for id in 1..=2 {
            around.net.offer(id, UP0, DESTINATION);
        }
        intake!(engine, around);
        around.net.answer_oldest();
        intake!(engine, around);
        assert_eq!(went!(around), Vec::<Vec<u32>>::new());
        around.net.decline_oldest();
        intake!(engine, around);
        assert_eq!(went!(around), [[1]]);
    });
}

/// A datagram alone goes in the section behind its answer.
#[test]
fn a_frame_alone_waits_for_nothing() {
    on_station(|engine, mut around| {
        around.net.offer(1, UP0, DESTINATION);
        intake!(engine, around);
        around.net.answer_oldest();
        intake!(engine, around);
        assert_eq!(went!(around), [[1]]);
    });
}

/// As many as the agreement lets go do not wait for a buffer beside them.
#[test]
fn a_whole_chain_waits_for_nothing() {
    on_station(|engine, mut around| {
        for id in 1..=9 {
            around.net.offer(id, UP0, DESTINATION);
        }
        intake!(engine, around);
        for _ in 0..4 {
            around.net.answer_oldest();
            intake!(engine, around);
        }
        assert_eq!(went!(around), [[1, 2, 3, 4]]);
    });
}

/// Voice goes with buffers of its own out, and with those of best effort.
#[test]
fn voice_waits_for_nothing() {
    on_station(|engine, mut around| {
        linked(&mut *engine, |peer| agree(peer, VOICE, 4, &mut around));
        for id in 1..=2 {
            around.net.offer(id, UP0, DESTINATION);
        }
        intake!(engine, around);
        around.net.answer_oldest();
        intake!(engine, around);
        // The buffer of best effort is out, and the oldest.
        for id in 3..=4 {
            around.net.offer(id, VOICE, DESTINATION);
        }
        intake!(engine, around);
        around.net.held.rotate_left(1);
        around.net.answer_oldest();
        intake!(engine, around);
        assert_eq!(went!(around), [[3]]);
    });
}

/// One client's chain that waits holds no other's.
#[test]
fn another_client_goes_past_one_that_waits() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<Two<'_, '_>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 8);
        for client in [0, 1] {
            super::clients::agree(engine, &mut around, client, 4);
        }
        around.net.pace = Pace::Later;
        // B's chain is on the air, and nobody acknowledges it.
        for id in 3..=4 {
            around.net.offer(id, UP0, CLIENT_B);
        }
        intake!(engine, around);
        for _ in 0..2 {
            around.net.answer_oldest();
            intake!(engine, around);
        }
        assert_eq!(went!(around), [[3, 4]]);
        for id in 1..=2 {
            around.net.offer(id, UP0, CLIENT_A);
        }
        intake!(engine, around);
        around.net.answer_oldest();
        intake!(engine, around);
        assert_eq!(around.net.held.len(), 1);
        around.port.set_air(BEST_EFFORT, Air::NoAck);
        intake!(engine, around, transmitted);
        assert_eq!(went!(around), [[3, 4], [3, 4]]);
        around.net.answer_oldest();
        around.port.set_air(BEST_EFFORT, Air::Ack);
        intake!(engine, around, transmitted);
        around.port.set_air(BEST_EFFORT, Air::Hold);
        assert_eq!(went!(around).last().unwrap(), &[1, 2]);
    });
}

/// A network on a hart of its own writes while the chain is on the air: what lies goes at once.
#[test]
fn what_lies_goes_at_once_where_the_network_has_its_own_hart() {
    on_station(|engine, mut around| {
        for id in 1..=3 {
            around.net.offer(id, UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        around.net.answer_oldest();
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.net.held.len(), 2);
        assert_eq!(went!(around), [[1]]);
    });
}
