//! The network's users: an echo over UDP, one over TCP, and who answers what the
//! network counted.

use core::future::Future;
use core::pin::Pin;

use embassy_futures::select::{Either, select, select3};
use oer::network::core::{Arrival, Brand};
use oer::network::runtime::{CountsReader, Diagnosis, Said, Stage};
use oer_hil_services_ethernet::{Cycles, Work, Worked};
use oer_portable_memory_hand_over::QueueNotify;
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::Duration;

use crate::channel::End;
use crate::place::{Tcp, Udp};

/// Run the three beside one another until the network ends, which the first echo
/// to end says. [`work`] never ends, so waiting for all three would never end
/// either, and what is behind this would not be reached.
pub async fn until_the_network_ends(
    datagrams: Pin<&mut impl Future<Output = ()>>,
    streams: Pin<&mut impl Future<Output = ()>>,
    work: Pin<&mut impl Future>,
) {
    select3(datagrams, streams, work).await;
}

/// Send each datagram back to whom it came from, until the network ends.
pub async fn datagrams<B: Brand>(udp: &mut Udp<B>) {
    while let Ok(arrival) = udp.receive().await {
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

/// How long a peer may do nothing while the echo waits for it: for its next text, for the
/// acknowledgement that frees a room, or for its end. TCP does not notice a peer that is gone and
/// owes nothing, and the image has one seat.
pub const IDLE: Duration = Duration::from_secs(60);

/// What `wait` gives, unless the peer does nothing for [`IDLE`].
async fn soon<T>(timer: &impl Timer, wait: impl Future<Output = T>) -> Option<T> {
    match select(wait, timer.wait_until(timer.now().saturating_add(IDLE))).await {
        Either::First(given) => Some(given),
        Either::Second(()) => None,
    }
}

/// Send each stream back as it comes, one connection after another, until the
/// network ends. A connection whose peer is idle too long is let go, which resets it.
pub async fn streams<B: Brand>(tcp: &mut Tcp<B>, timer: &impl Timer) {
    while let Ok(mut connection) = tcp.accept().await {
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

/// Answer each question with what was counted since the last.
pub async fn work<W: QueueNotify, P: QueueNotify>(
    mut asked: End<Worked, Work, 1, W, P>,
    counts: CountsReader<'static>,
) -> ! {
    loop {
        let Work = asked.receive().await;
        asked.send(worked(&counts.take())).await;
    }
}

fn worked(counted: &Diagnosis) -> Worked {
    let cycles = |stage| counted.ticks(stage).count();
    Worked {
        turns: counted.turns,
        walked: counted.walked,
        told: counted.told,
        materialised: counted.materialised,
        cycles: Cycles {
            intake: cycles(Stage::Intake),
            returns: cycles(Stage::Returns),
            receive: cycles(Stage::Receive),
            publish: cycles(Stage::Publish),
            settle: cycles(Stage::Settle),
            waiting: cycles(Stage::Waiting),
        },
    }
}
