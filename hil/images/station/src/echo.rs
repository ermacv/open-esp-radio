//! The network's users: an echo over UDP and one over TCP. The one has the socket and the other the server's seat, so the
//! host's measurements of the link ([`speed`]) are questions to them.

use core::future::Future;

use embassy_futures::select::{Either, select};
use oer::network::core::{Arrival, Brand};
use oer::network::runtime::{Said, Watch};
use oer_hil_services_station::{DatagramsMoved, MoveDatagrams, MoveStream, StreamMoved};
use oer_portable_memory_hand_over::exchange::Answering;
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::Duration;

use crate::place::{Tcp, Udp};
use crate::speed::{self, Idles};
use crate::stands::Address;

/// Send each datagram back to whom it came from, until the network ends, and between them move those that
/// `asked` asks for.
pub async fn datagrams<B: Brand>(
    udp: &mut Udp<B>,
    asked: &mut Answering<'_, MoveDatagrams, DatagramsMoved>,
    timer: &impl Timer,
    idles: &impl Idles,
) {
    loop {
        let arrival = match select(udp.receive(), asked.arrived()).await {
            Either::First(Ok(arrival)) => arrival,
            Either::First(Err(_)) => return,
            Either::Second(()) => {
                if let Some(reply) = asked.try_next() {
                    let moved = speed::moves(udp, reply.question(), timer, idles).await;
                    reply.give(moved);
                }
                continue;
            }
        };
        // What we sent and did not arrive is its peer's to miss.
        let Arrival::Datagram(asked) = arrival else {
            continue;
        };
        if udp.credit().await.is_err() {
            return;
        }
        // The credit is there, and the answer's end is nobody's to hear: the
        // observer goes at once.
        if let Err(refused) = udp.send(asked.remote, asked.block) {
            // Its block is the network's again as it is let go.
            drop(refused);
        }
    }
}

/// Answer each question for the network's address with the next that it has: what changed before the question
/// is told at once.
pub async fn addresses(mut watch: Watch<'_>, asked: &mut Answering<'_, (), Address>) -> ! {
    loop {
        asked.arrived().await;
        let said = watch.changed().await;
        if let Some(reply) = asked.try_next() {
            reply.give(
                said.and_then(|said| said.ipv4())
                    .map(|leased| leased.address().octets()),
            );
        }
    }
}

/// How long a peer may do nothing while the echo waits for it: for its next text, for the
/// acknowledgement that frees a room, or for its end. TCP does not notice a peer that is gone and
/// owes nothing, and the image has one seat.
pub const IDLE: Duration = Duration::from_secs(60);

/// What `wait` gives, unless the peer does nothing for [`IDLE`].
pub(crate) async fn soon<T>(timer: &impl Timer, wait: impl Future<Output = T>) -> Option<T> {
    match select(wait, timer.wait_until(timer.now().saturating_add(IDLE))).await {
        Either::First(given) => Some(given),
        Either::Second(()) => None,
    }
}

/// How long the host may take to connect behind its question for a stream.
const CONNECTS: Duration = Duration::from_secs(5);

/// Send each stream back as it comes, one connection after another, until the
/// network ends, and have the one behind a question that is `asked` go one way. A connection whose peer is idle too
/// long is let go, which resets it.
pub async fn streams<B: Brand>(
    tcp: &mut Tcp<B>,
    asked: &mut Answering<'_, MoveStream, StreamMoved>,
    timer: &impl Timer,
    idles: &impl Idles,
) {
    loop {
        // What was asked for comes before who connects for it.
        if let Some(reply) = asked.try_next() {
            let until = timer.now().saturating_add(CONNECTS);
            let moved = match select(tcp.accept(), timer.wait_until(until)).await {
                Either::First(Ok(connection)) => {
                    speed::streams(connection, reply.question(), timer, idles).await
                }
                Either::First(Err(_)) => return,
                Either::Second(()) => StreamMoved::NoneCame,
            };
            reply.give(moved);
            continue;
        }
        let mut connection = match select(asked.arrived(), tcp.accept()).await {
            Either::First(()) => continue,
            Either::Second(Ok(connection)) => connection,
            Either::Second(Err(_)) => return,
        };
        let (mut writer, mut reader) = connection.halves();
        while let Some(Said::Text(text)) = soon(timer, reader.received()).await {
            let Some(Ok(mut room)) = soon(timer, writer.reserve()).await else {
                break;
            };
            // A text lies in a block, and the room is one as large.
            if room.fill(text.octets()).is_err() || room.send().is_err() {
                break;
            }
        }
        writer.finish();
        // Its peer has all of it once the connection ended by itself.
        while let Some(Said::Text(_) | Said::Finished) = soon(timer, reader.received()).await {}
    }
}
