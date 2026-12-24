//! How often a frame's octets are copied on each path, as the table of `docs/network.md` has
//! it. A copy leaves its octets behind, so a frame with octets of its own is found in one
//! place more than it was copied, among all the memories of its path: the port's buffers and
//! the pool's blocks, those that came home too. The rows of a producer and of a lending socket
//! stand beside those tests' own benches.

use super::streams::{HTTP, OPTIONS, POOL, SIZE, bench, drive};
use super::*;
use embassy_futures::join::join;
use oer_protocols_network_core::Pool;
use oer_protocols_network_wire::tcp::Then;

/// Octets that no header and no other text has.
pub(super) fn mark() -> [u8; 60] {
    core::array::from_fn(|at| (at as u8).wrapping_mul(37) ^ 0xA5)
}

/// Whether `place` holds `text`.
fn holds(place: &[u8], text: &[u8]) -> bool {
    place.windows(text.len()).any(|there| there == text)
}

/// How many blocks of `pool`, all of them home, hold `text`.
pub(super) fn blocks<B, const SIZE: usize, const BLOCKS: usize>(
    pool: &mut Pool<'_, B, SIZE, BLOCKS>,
    text: &[u8],
) -> usize {
    assert_eq!(pool.free(), BLOCKS, "a block that is out may hold it too");
    let mut out = Vec::new();
    // The streams' own blocks are given to them alone.
    while let Ok(block) = pool.take_as(Group::streams()) {
        out.push(block);
    }
    assert_eq!(out.len(), BLOCKS);
    let found = out.iter_mut().map(|block| holds(block.space(), text));
    let found = found.filter(|holds| *holds).count();
    for block in out {
        pool.give(block);
    }
    found
}

/// How many frames that the port took hold `text`.
fn sent(wire: &WirePort, text: &[u8]) -> usize {
    let wire = wire.0.borrow();
    wire.sent.iter().filter(|frame| holds(frame, text)).count()
}

fn comes(wire: &WirePort, frame: Vec<u8>) {
    let mut wire = wire.0.borrow_mut();
    wire.incoming.push_back(frame);
    wire.wake();
}

#[test]
fn a_datagram_that_a_socket_sends_is_copied_once() {
    with_local_network(|right| {
        let (mut ended, socket, _) = run(super::bench(right), async |socket, _| {
            assert_eq!(
                send_one(socket, &mark()).await,
                Sent::Ended(Outcome::Accepted)
            );
        });
        // Its own block, which the application wrote in, and the port's buffer.
        let places = blocks(&mut ended.retired.pool, &mark());
        assert_eq!(places + sent(&ended.retired.port, &mark()), 1 + 1);
        drop(socket);
    });
}

#[test]
fn a_datagram_that_a_copying_socket_receives_is_copied_once() {
    with_local_network(|right| {
        let (mut ended, socket, ()) = run(super::bench(right), async |socket, wire| {
            comes(wire, udp_frame(5000, &mark()));
            let came = datagram(socket.receive().await.unwrap());
            assert_eq!(came.block.octets(), mark());
            socket.release(came.block).unwrap();
            settle().await;
        });
        // The port's buffer, which went home, and the block.
        assert_eq!(1 + blocks(&mut ended.retired.pool, &mark()), 1 + 1);
        drop(socket);
    });
}

/// The answer waits for its neighbor as a datagram does.
#[test]
fn a_ping_is_copied_twice() {
    with_local_network(|right| {
        let (mut ended, socket, ()) = run(super::bench(right), async |_, wire| {
            comes(wire, super::local::pings(&mark()));
            settle().await;
        });
        let places = 1 + blocks(&mut ended.retired.pool, &mark());
        assert_eq!(places + sent(&ended.retired.port, &mark()), 1 + 2);
        drop(socket);
    });
}

/// It is copied each time it goes, from the one block that keeps it.
#[test]
fn a_text_that_tcp_sends_is_copied_once_each_time_it_goes() {
    with_local_network(|right| {
        let mut bench = bench(right);
        let (peer, clock) = (&mut bench.peer, bench.clock);
        let [first, ..] = bench.seats;
        let (mut ended, ()) = drive(bench.service, bench.stop, clock, async {
            let mut client = first.client();
            let (connection, _) =
                join(client.connect(peer.remote(), OPTIONS), peer.accepts()).await;
            let mut connection = connection.ok().unwrap();
            peer.hears().await;
            let (mut writer, _reader) = connection.halves();
            let mut room = writer.reserve().await.unwrap();
            room.fill(&mark()).unwrap();
            room.send().unwrap();
            assert_eq!(peer.hears_one().await.text, mark());
            // Nobody acknowledges it: it goes again.
            while sent(&peer.wire, &mark()) < 2 {
                super::streams::pass(clock, 100).await;
            }
        });
        assert_eq!(sent(&ended.retired.port, &mark()), 2);
        assert_eq!(blocks::<_, SIZE, POOL>(&mut ended.retired.pool, &mark()), 1);
    });
}

/// A text of `mark` for a connection of the first seat, and `more` of the same turn; what the
/// reader has is `mark`. In how many blocks it lay.
fn received(more: impl FnOnce(&mut super::streams::peer::Peer)) -> usize {
    with_local_network(|right| {
        let mut bench = bench(right);
        let (peer, clock) = (&mut bench.peer, bench.clock);
        let [first, ..] = bench.seats;
        let (mut ended, ()) = drive(bench.service, bench.stop, clock, async {
            let mut client = first.client();
            let (connection, _) =
                join(client.connect(peer.remote(), OPTIONS), peer.accepts()).await;
            let mut connection = connection.ok().unwrap();
            peer.hears().await;
            assert_eq!(peer.port, HTTP);
            peer.says(&mark());
            more(peer);
            let (_writer, mut reader) = connection.halves();
            let crate::Said::Text(text) = reader.received().await else {
                panic!("a text came");
            };
            assert_eq!(text.octets(), mark());
            drop(text);
        });
        blocks::<_, SIZE, POOL>(&mut ended.retired.pool, &mark())
    })
}

/// The reader has the window's own cell.
#[test]
fn a_text_that_tcp_receives_is_copied_once() {
    assert_eq!(1 + received(|_| {}), 1 + 1);
}

/// The cell still takes what fills the gap, so the reader has a copy of what lies before it.
#[test]
fn a_text_read_before_a_gap_in_its_cell_is_copied_twice() {
    let places = received(|peer| {
        peer.next = peer.next.wrapping_add(10);
        peer.streams(Then::Push, b"behind a gap");
    });
    assert_eq!(1 + places, 1 + 2);
}
