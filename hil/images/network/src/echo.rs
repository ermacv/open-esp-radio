//! The network's users beside each other: the [library's](oer_hil_echo::echo) two echoes, and who answers what the network
//! counted.

use core::future::Future;
use core::pin::Pin;

use embassy_futures::select::select3;
use oer::network::runtime::{CountsReader, Diagnosis, Stage};
use oer_hil_services_ethernet::{Cycles, Work, Worked};
use oer_portable_memory_hand_over::QueueNotify;

use crate::channel::End;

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
