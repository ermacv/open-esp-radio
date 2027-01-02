//! The host's commands, carried out by the application's ends of the station.

use oer::radio::Radio;
use oer::station::{
    self, Asker, ConnectRefused, Handles, Network, NetworkName, Passphrase, Password, SaePassword,
    SaePasswordIdentifier, StaPhyRequest, StaProfile, Station, StationWatch, Unserved,
};
use oer::time::Clock;
use oer_hil_services_station::{
    Commander, Connect, Connected, Disconnect, Disconnected, EndRadio, NameNetwork, Named,
    RadioEnded, Security,
};

use crate::stands::{linked, why};

/// The network that the host named last, from which its next Connect is; none before the first.
pub type NamedNetwork<K> = Option<StaProfile<K>>;

/// The station as the host commands it, whatever else its radio has.
pub struct OfStation<'d, K, C> {
    pub station: Station<'d, K>,
    /// In its own place: it is the largest thing here.
    pub named: &'d mut NamedNetwork<K>,
    /// How its links are asked for.
    pub phy: StaPhyRequest<K>,
    pub clock: C,
}

/// What the host's commands need of a station that has the radio alone.
pub struct Commands<'d, K, C> {
    own: OfStation<'d, K, C>,
    radio: Radio<'d>,
    secrets: Asker<'d>,
}

impl<'d, K, C> Commands<'d, K, C> {
    /// They, over the handles of a station, whose links are asked for as `phy` says, and of its radio, the end for secrets,
    /// and the place of the network that the host names; and the station's watch.
    pub fn over(
        (Handles { station, watch }, radio): (Handles<'d, K>, Radio<'d>),
        (secrets, named): (Asker<'d>, &'d mut NamedNetwork<K>),
        phy: StaPhyRequest<K>,
        clock: C,
    ) -> (Self, StationWatch<'d>) {
        let own = OfStation {
            station,
            named,
            phy,
            clock,
        };
        (
            Self {
                own,
                radio,
                secrets,
            },
            watch,
        )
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

impl<K, C: Clock> OfStation<'_, K, C> {
    /// Keep the network of `asked` with its secret, which `secrets` makes.
    pub async fn name_network(&mut self, secrets: &mut Asker<'_>, asked: NameNetwork) -> Named {
        let Some(network) = network(&asked) else {
            return Named::Unfit;
        };
        let begun = self.clock.now();
        let Ok(secret) = secrets.secret(network).await else {
            return Named::NoSecret;
        };
        let took = self.clock.now().checked_duration_since(begun);
        *self.named = Some(StaProfile {
            ssid: asked.name.clone(),
            security: secret.into(),
            phy: self.phy,
        });
        Named::Taken {
            secret_us: took.map_or(0, |took| {
                u32::try_from(took.as_micros()).unwrap_or(u32::MAX)
            }),
        }
    }

    /// Connect to the network that was named.
    pub async fn connect(&mut self, Connect: Connect) -> Connected {
        let Some(network) = &*self.named else {
            return Connected::NoNetwork;
        };
        match self.station.connect(network).await {
            Ok(station::Connected::Linked(link)) => Connected::Linked(linked(&link)),
            Ok(station::Connected::GivenUp(reason)) => Connected::GivenUp(why(reason)),
            Ok(station::Connected::Replaced) => Connected::Replaced,
            Err(ConnectRefused::Linked | ConnectRefused::GoesOn | ConnectRefused::Unserved) => {
                Connected::Refused
            }
        }
    }

    /// Disconnect.
    pub async fn disconnect(&mut self, Disconnect: Disconnect) -> Disconnected {
        match self.station.disconnect().await {
            Ok(()) => Disconnected::Done,
            Err(Unserved) => Disconnected::Unserved,
        }
    }
}

/// Stop `radio`, whatever its roles do.
pub async fn ends(radio: &mut Radio<'_>) -> RadioEnded {
    match radio.stop().await {
        Ok(()) => RadioEnded::Done,
        Err(Unserved) => RadioEnded::Unserved,
    }
}

impl<K, C: Clock> Commander for Commands<'_, K, C> {
    async fn name_network(&mut self, asked: NameNetwork) -> Named {
        self.own.name_network(&mut self.secrets, asked).await
    }

    async fn connect(&mut self, asked: Connect) -> Connected {
        self.own.connect(asked).await
    }

    async fn disconnect(&mut self, asked: Disconnect) -> Disconnected {
        self.own.disconnect(asked).await
    }

    async fn end_radio(&mut self, EndRadio: EndRadio) -> RadioEnded {
        ends(&mut self.radio).await
    }
}
