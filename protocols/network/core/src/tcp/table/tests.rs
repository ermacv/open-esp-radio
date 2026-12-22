use oer_portable_time::{Duration, Instant};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::ip::Dscp;
use oer_protocols_network_wire::tcp::SequenceNumber;

use super::sealed::Connects;
use super::{Connections, Last, Resting, Wanted};
use crate::machine::Remote;
use crate::serial::Serials;
use crate::tcp::tests::pool;
use crate::tcp::{ClosedWindow, Coalesce, ConnectionOptions, Secret, TcpTerms};
use crate::{Pool, with_local_network};

/// The search for a port meets what is taken: a pair at rest, then a
/// connection's. The counter is set back, as it would come round after every
/// port was drawn once.
#[test]
fn a_search_for_a_port_passes_over_every_pair_that_is_taken() {
    with_local_network(|right| {
        let mut pool: Pool<'_, _, 64, 2> = pool(right);
        let terms = TcpTerms::new(Duration::from_millis(1), Duration::from_secs(1)).unwrap();
        let mut table: Connections<'_, _, 64, 1, 1, 1, 1, 1> =
            Connections::new(terms, Secret::new([1, 2]));
        let now = Instant::from_micros(0);
        let local = Ipv4Address::new([192, 0, 2, 1]);
        let remote = Remote {
            address: Ipv4Address::new([192, 0, 2, 2]),
            port: 80,
        };
        let first = table.pair(local, remote).unwrap();
        table.ports = 0;
        let resting = Resting {
            next: SequenceNumber::new(0),
            expects: SequenceNumber::new(0),
            last: Last::Told,
        };
        table.rest(now, first, resting).unwrap();
        let wanted = Wanted {
            local,
            remote,
            hop: remote.address,
            options: ConnectionOptions {
                dscp: Dscp::default(),
                coalesce: Coalesce::Never,
                user_timeout: Duration::from_secs(1),
                closed_window: ClosedWindow::Forever,
            },
        };
        let mut held = &mut table;
        held.open(now, 0, wanted, Serials::new().next(), &mut pool)
            .unwrap();
        let super::Standing::Running(running) = &table.places[0].standing else {
            panic!("it runs");
        };
        let second = running.pair;
        assert_ne!(second, first);
        table.ports = 0;
        let third = table.pair(local, remote).unwrap();
        assert!(third != first && third != second);
        // Another remote has its own ports.
        table.ports = 0;
        let elsewhere = Remote { port: 81, ..remote };
        assert!(table.pair(local, elsewhere).is_some());
    });
}
