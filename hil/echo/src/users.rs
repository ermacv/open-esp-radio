//! The users of a network behind a radio: its two echoes, and who says its address. The one echo has the socket and the other the
//! server's seat, so the host's measurements of the link ([`speed`]) are questions to them.

use embassy_futures::select::{Either, select};
use oer::network::core::Brand;
use oer::network::runtime::Watch;
use oer_hil_services_link::{DatagramsMoved, MoveDatagrams, MoveStream, StreamMoved};
use oer_portable_memory_hand_over::exchange::Answering;
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::Duration;

use crate::echo::{Gone, datagram, stream};
use crate::radio::{Tcp, Udp};
use crate::speed::{self, Idles};

/// Have the host found by its name for as long as there is a network, or until its application ends that.
#[cfg(feature = "mdns")]
pub async fn found<B: Brand>(
    socket: Option<Udp<B>>,
    program: &mut oer::network::mdns::Program<'static, 1, impl oer::network::mdns::Looks>,
    mut watch: Watch<'_>,
    timer: &impl Timer,
) {
    if let Some(mut socket) = socket {
        program.run(&mut socket, &mut watch, timer).await;
    }
    core::future::pending().await
}

/// The octets of the network's address, or none.
pub type Address = Option<[u8; 4]>;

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
        if datagram(udp, arrival).await == Err(Gone) {
            return;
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
        match select(asked.arrived(), tcp.accept()).await {
            Either::First(()) => {}
            Either::Second(Ok(connection)) => stream(connection, timer).await,
            Either::Second(Err(_)) => return,
        }
    }
}
