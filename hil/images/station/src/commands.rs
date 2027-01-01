//! The host's commands, carried out by the application's ends of the station.

use oer::station::{
    self, Asker, ConnectEnd, Named as Taken, Network, NetworkName, Passphrase, Password,
    SaePassword, SaePasswordIdentifier, StaPhyRequest, StaProfile, StationRefusal,
};
use oer::time::Clock;
use oer_hil_services_station::{
    Commander, Connect, Connected, Disconnect, Disconnected, EndRadio, NameNetwork, Named,
    RadioEnded, Security,
};
use oer_portable_memory_hand_over::exchange::{Asking, Line};

use oer::radio::RadioStop;

use crate::stands::{linked, why};

type Wakes = oer_portable_memory_hand_over::AtomicWaker;

/// The station's ends that the host's commands need.
pub struct Commands<'d, K, C> {
    network: Line<'d, StaProfile<K>, Taken<K>, Wakes, Wakes>,
    connect: Line<'d, (), ConnectEnd, Wakes, Wakes>,
    disconnect: Line<'d, (), (), Wakes, Wakes>,
    stop: Line<'d, (), (), Wakes, Wakes>,
    secrets: Asker<'d>,
    phy: StaPhyRequest<K>,
    clock: C,
}

/// The end that asks where the station stands.
pub type AsksStanding<'d> = Asking<'d, (), station::Standing>;

impl<'d, K, C> Commands<'d, K, C> {
    /// They, over the ends of a station and of its radio's stop, whose links are asked for as `phy` says, and the end for its
    /// standing.
    pub fn over(
        (asks, stop): (station::Asks<'d, K>, RadioStop<'d>),
        secrets: Asker<'d>,
        phy: StaPhyRequest<K>,
        clock: C,
    ) -> (Self, AsksStanding<'d>) {
        let commands = Self {
            network: Line::new(asks.network),
            connect: Line::new(asks.connect),
            disconnect: Line::new(asks.disconnect),
            stop: Line::new(stop),
            secrets,
            phy,
            clock,
        };
        (commands, asks.standing)
    }
}

/// The network of a request; `None` where a length is none's.
fn network(asked: &NameNetwork) -> Option<Network> {
    Some(Network {
        name: NetworkName::new(&asked.name)?,
        password: match &asked.security {
            Security::Wpa2 => Password::Wpa2(Passphrase::new(&asked.password)?),
            Security::Wpa2AndWpa3 => Password::Wpa2AndWpa3(Passphrase::new(&asked.password)?, None),
            Security::Wpa3 => Password::Wpa3(SaePassword::new(&asked.password)?, None),
            Security::Wpa3Named(identifier) => Password::Wpa3(
                SaePassword::new(&asked.password)?,
                Some(SaePasswordIdentifier::new(identifier).ok()?),
            ),
        },
    })
}

impl<K, C: Clock> Commander for Commands<'_, K, C> {
    async fn name_network(&mut self, asked: NameNetwork) -> Named {
        let Some(network) = network(&asked) else {
            return Named::Unfit;
        };
        let begun = self.clock.now();
        let Ok(secret) = self.secrets.secret(network).await else {
            return Named::NoSecret;
        };
        let took = self.clock.now().checked_duration_since(begun);
        let profile = StaProfile {
            ssid: asked.name.clone(),
            security: secret.into(),
            phy: self.phy,
        };
        match self.network.call(profile).await.ok() {
            Some(Ok(())) => Named::Taken {
                secret_us: took.map_or(0, |took| {
                    u32::try_from(took.as_micros()).unwrap_or(u32::MAX)
                }),
            },
            Some(Err(_)) | None => Named::Refused,
        }
    }

    async fn connect(&mut self, Connect: Connect) -> Connected {
        match self.connect.call(()).await.ok() {
            Some(Ok(station::Connected::Linked(link))) => Connected::Linked(linked(&link)),
            Some(Ok(station::Connected::GivenUp(reason))) => Connected::GivenUp(why(reason)),
            Some(Ok(station::Connected::Replaced)) => Connected::Replaced,
            Some(Err(StationRefusal::NoNetwork)) => Connected::NoNetwork,
            Some(Err(_)) | None => Connected::Refused,
        }
    }

    async fn disconnect(&mut self, Disconnect: Disconnect) -> Disconnected {
        match self.disconnect.call(()).await.ok() {
            Some(()) => Disconnected::Done,
            None => Disconnected::Unserved,
        }
    }

    async fn end_radio(&mut self, EndRadio: EndRadio) -> RadioEnded {
        match self.stop.call(()).await.ok() {
            Some(()) => RadioEnded::Done,
            None => RadioEnded::Unserved,
        }
    }
}
