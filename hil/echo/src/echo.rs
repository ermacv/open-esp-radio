//! The echoes: each datagram and each stream back as it comes.

use core::future::Future;

use embassy_futures::select::{Either, select};
use oer::network::core::{Arrival, Brand};
use oer::network::runtime::{Connection, Said, Server, Socket};
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::Duration;

/// The network is gone, and its users with it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Gone;

/// Send each datagram back to whom it came from, until the network ends.
pub async fn datagrams<B: Brand, const SIZE: usize, const RECEIVED: usize, const CREDITS: usize>(
    udp: &mut Socket<'_, '_, B, SIZE, RECEIVED, CREDITS>,
) {
    while let Ok(arrival) = udp.receive().await {
        if datagram(udp, arrival).await == Err(Gone) {
            return;
        }
    }
}

/// Send back what came.
pub(crate) async fn datagram<
    'm,
    B: Brand,
    const SIZE: usize,
    const RECEIVED: usize,
    const CREDITS: usize,
>(
    udp: &mut Socket<'_, 'm, B, SIZE, RECEIVED, CREDITS>,
    arrival: Arrival<'m, B, SIZE>,
) -> Result<(), Gone> {
    // What we sent and did not arrive is its peer's to miss.
    let Arrival::Datagram(asked) = arrival else {
        return Ok(());
    };
    udp.credit().await.map_err(|_| Gone)?;
    // The credit is there, and the answer's end is nobody's to hear: the
    // observer goes at once.
    if let Err(refused) = udp.send(asked.remote, asked.block) {
        // Its block is the network's again as it is let go.
        drop(refused);
    }
    Ok(())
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

/// Send each stream back as it comes, one connection after another, until the
/// network ends.
pub async fn streams<B: Brand, const SIZE: usize>(
    tcp: &mut Server<'_, '_, B, SIZE>,
    timer: &impl Timer,
) {
    while let Ok(connection) = tcp.accept().await {
        stream(connection, timer).await;
    }
}

/// Send the stream of `connection` back as it comes, to its end. One whose peer is idle too long is let go, which
/// resets it.
pub(crate) async fn stream<B: Brand, const SIZE: usize>(
    mut connection: Connection<'_, '_, '_, B, SIZE>,
    timer: &impl Timer,
) {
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
