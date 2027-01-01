//! Where the network stands and who is on it: the task that is told, and the console's answer of it.

use embassy_futures::select::{Either, select};
use oer::access_point::{
    self, AccessPointFailure, ClientsWatch, FrameProtection, LinkSecurity, NetworkWatch,
};
use oer::network::Eui48;
use oer::time::Clock;
use oer_hil_services_access_point::{
    Akm, CLIENTS, Client, Clients, Management, NetworkStands, Observer, Place, Protection, Read,
    ReadClients, Stands, Why,
};
use oer_portable_memory_hand_over::one_context::Latest;

/// Nothing came yet.
pub const NOTHING: Stands = Stands {
    own: [0; 6],
    network: NetworkStands::None,
    interrupted: 0,
    now_us: 0,
};

/// The access point's table, of as many places as the service tells.
type Table = access_point::Clients<CLIENTS>;
/// What the console reads.
pub struct Said {
    pub network: Latest<Stands>,
    pub clients: Latest<Clients>,
}

impl Said {
    /// Nothing came yet.
    pub const fn new() -> Self {
        Self {
            network: Latest::new(NOTHING),
            clients: Latest::new(Clients::NOBODY),
        }
    }
}

impl Default for Said {
    fn default() -> Self {
        Self::new()
    }
}

/// Say in `said` what the access point says, for good, or until the controller is gone.
pub async fn follow(
    mut network: NetworkWatch<'_>,
    mut clients: ClientsWatch<'_, '_, CLIENTS>,
    said: &Said,
) {
    let mut now = NOTHING;
    loop {
        match select(network.changed(), clients.changed()).await {
            Either::First(Some(stands)) => {
                now.network = network_of(stands);
                if matches!(now.network, NetworkStands::Interrupted(_)) {
                    now.interrupted = now.interrupted.saturating_add(1);
                }
                said.network.say(now);
            }
            Either::Second(Some(table)) => said.clients.say(clients_of(table)),
            // The controller is gone, and nothing more is said.
            Either::First(None) | Either::Second(None) => return,
        }
    }
}

/// The table as the host is told of it.
fn clients_of(table: &Table) -> Clients {
    let (joined, left) = table.passed();
    let mut told = Clients {
        joined,
        left,
        ..Clients::NOBODY
    };
    for (place, client) in told.places.iter_mut().zip(table.iter()) {
        *place = Place::Of(Client {
            address: client.address.get().octets(),
            protection: protection(client.security),
            since_ms: u32::try_from(client.since.as_micros() / 1_000).unwrap_or(u32::MAX),
        });
    }
    told
}

fn protection(security: LinkSecurity) -> Protection {
    match security {
        LinkSecurity::Open => Protection::Open,
        LinkSecurity::Rsn { akm, management } => Protection::Rsn {
            akm: match akm {
                access_point::Akm::Psk => Akm::Psk,
                access_point::Akm::PskSha256 => Akm::PskSha256,
                access_point::Akm::Sae => Akm::Sae,
            },
            management: match management {
                FrameProtection::Protected => Management::Protected,
                FrameProtection::Unprotected => Management::Unprotected,
            },
        },
    }
}

fn network_of(stands: access_point::NetworkStands) -> NetworkStands {
    match stands {
        access_point::NetworkStands::None => NetworkStands::None,
        access_point::NetworkStands::Serves(on) => NetworkStands::Serves {
            channel: on.number(),
        },
        access_point::NetworkStands::GivesWay => NetworkStands::GivesWay,
        access_point::NetworkStands::Interrupted { why: reason, .. } => {
            NetworkStands::Interrupted(why(reason))
        }
        access_point::NetworkStands::GivenUp(reason) => NetworkStands::GivenUp(why(reason)),
    }
}

/// A failure as the host is told of it.
pub const fn why(failure: AccessPointFailure) -> Why {
    match failure {
        AccessPointFailure::Radio(_) | AccessPointFailure::RadioOff(_) => Why::Radio,
        AccessPointFailure::RunOver => Why::PortFailed,
        AccessPointFailure::Engine(_) | AccessPointFailure::NotTaken(_) => Why::NotStarted,
    }
}

/// The console's answers.
pub struct Reads<'a, C> {
    pub said: &'a Said,
    pub own: Eui48,
    pub clock: C,
}

impl<C: Clock> Observer for Reads<'_, C> {
    fn read(&mut self, Read: Read) -> Stands {
        Stands {
            own: self.own.octets(),
            now_us: self.clock.now().as_micros(),
            ..self.said.network.read()
        }
    }

    fn read_clients(&mut self, ReadClients: ReadClients) -> Clients {
        self.said.clients.read()
    }
}

#[cfg(test)]
mod tests {
    use oer::access_point::ClientStands;
    use oer::time::Instant;
    use oer_portable_values_bounded::Index;
    use oer_protocols_ieee802_wire::IndividualAddress;

    use super::*;

    /// What the access point wrote into its table is what the host is told, and who left is gone from it.
    #[test]
    fn the_clients_are_told() {
        let address = Eui48::new([2, 0, 0, 0, 0, 7]);
        let client = ClientStands {
            address: IndividualAddress::new(address).unwrap(),
            security: LinkSecurity::Rsn {
                akm: access_point::Akm::Sae,
                management: FrameProtection::Protected,
            },
            since: Instant::from_micros(5_000),
        };
        let mut table = Table::nobody();
        for here in [true, false] {
            if here {
                table.joins(Index::constant::<3>(), client);
            } else {
                table.leaves(Index::constant::<3>());
            }
            let told = clients_of(&table);
            let expected = Client {
                address: address.octets(),
                protection: Protection::Rsn {
                    akm: Akm::Sae,
                    management: Management::Protected,
                },
                since_ms: 5,
            };
            assert!(told.iter().eq(here.then_some(&expected)), "{told:?}");
            assert_eq!((told.joined, told.left), (1, u32::from(!here)));
        }
    }
}
