//! The network's users: an echo over UDP, one over TCP, and who answers what the
//! network counted.

use core::future::Future;
use core::pin::Pin;

use embassy_futures::select::select3;
use oer::network::core::{Arrival, Brand};
use oer::network::runtime::{CountsReader, Diagnosis, Said, Stage};
use oer_hil_services_ethernet::{Cycles, Work, Worked};
use oer_portable_memory_hand_over::QueueNotify;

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
            drop(udp.release(refused.block));
        }
    }
}

/// Send each stream back as it comes, one connection after another, until the
/// network ends.
pub async fn streams<B: Brand>(tcp: &mut Tcp<B>) {
    while let Ok(mut connection) = tcp.accept().await {
        let (mut writer, mut reader) = connection.halves();
        while let Said::Text(text) = reader.received().await {
            let Ok(mut room) = writer.reserve().await else {
                break;
            };
            // A text lies in a block, and the room is one as large.
            if room.fill(text.octets()).is_err() || room.send().is_err() {
                break;
            }
        }
        writer.finish();
        // Its peer has all of it once the connection ended by itself.
        while let Said::Text(_) | Said::Finished = reader.received().await {}
    }
}

/// Answer each question with what was counted since the last.
pub async fn work<W: QueueNotify, P: QueueNotify>(
    trial: impl Fn(Worked) -> Worked,
    mut asked: End<Worked, Work, 1, W, P>,
    counts: CountsReader<'static>,
) -> ! {
    loop {
        let Work = asked.receive().await;
        asked.send(trial(worked(&counts.take()))).await;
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
