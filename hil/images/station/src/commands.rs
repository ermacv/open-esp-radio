//! The host's commands, carried out by the application's ends of the station.

use oer::station::{
    self, Asker, ConnectEnd, Named as Taken, Network, NetworkName, Passphrase, Password,
    RxRefusals, SaePassword, StaPhyRequest, StaProfile, StationRefusal,
};
use oer::time::Clock;
use oer_hil_services_station::{
    Commander, Connect, Connected, Counts, Disconnect, Disconnected, EndRadio, NameNetwork, Named,
    RadioEnded, ReadRefused, Refused, Security,
};
use oer_portable_memory_hand_over::QueueNotify;
use oer_portable_memory_hand_over::exchange::Asking;

use crate::stands::{linked, why};

/// The end that asks, or none: it is out while its question is in work, and gone with a question that was
/// let go.
enum End<'d, Q, A, N, M> {
    Here(Asking<'d, Q, A, N, M>),
    Out,
}

impl<Q, A, N: QueueNotify, M: QueueNotify> End<'_, Q, A, N, M> {
    /// The answer to `question`; `None` where nobody answers.
    async fn ask(&mut self, question: Q) -> Option<A> {
        let Self::Here(end) = core::mem::replace(self, Self::Out) else {
            return None;
        };
        let (answer, end) = end.ask(question).answered().await;
        *self = Self::Here(end);
        answer.ok()
    }
}

type Wakes = oer_portable_memory_hand_over::AtomicWaker;

/// The station's ends that the host's commands need. `N` tells the radio's level.
pub struct Commands<'d, K, N, C> {
    network: End<'d, StaProfile<K>, Taken<K>, Wakes, Wakes>,
    connect: End<'d, (), ConnectEnd, Wakes, Wakes>,
    disconnect: End<'d, (), (), Wakes, Wakes>,
    stop: End<'d, (), (), Wakes, Wakes>,
    refused: End<'d, (), Option<RxRefusals>, N, Wakes>,
    secrets: Asker<'d>,
    phy: StaPhyRequest<K>,
    clock: C,
}

/// The end that asks where the station stands.
pub type AsksStanding<'d> = Asking<'d, (), station::Standing>;

impl<'d, K, N, C> Commands<'d, K, N, C> {
    /// They, over the ends of a station whose links are asked for as `phy` says, and the end for its
    /// standing.
    pub fn over(
        asks: station::Asks<'d, K>,
        secrets: Asker<'d>,
        refused: Asking<'d, (), Option<RxRefusals>, N>,
        phy: StaPhyRequest<K>,
        clock: C,
    ) -> (Self, AsksStanding<'d>) {
        let commands = Self {
            network: End::Here(asks.network),
            connect: End::Here(asks.connect),
            disconnect: End::Here(asks.disconnect),
            stop: End::Here(asks.stop),
            refused: End::Here(refused),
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
        password: match asked.security {
            Security::Wpa2 => Password::Wpa2(Passphrase::new(&asked.password)?),
            Security::Wpa3 => Password::Wpa3(SaePassword::new(&asked.password)?, None),
        },
    })
}

impl<K, N: QueueNotify, C: Clock> Commander for Commands<'_, K, N, C> {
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
        match self.network.ask(profile).await {
            Some(Ok(())) => Named::Taken {
                secret_us: took.map_or(0, |took| {
                    u32::try_from(took.as_micros()).unwrap_or(u32::MAX)
                }),
            },
            Some(Err(_)) | None => Named::Refused,
        }
    }

    async fn connect(&mut self, Connect: Connect) -> Connected {
        match self.connect.ask(()).await {
            Some(Ok(station::Connected::Linked(link))) => Connected::Linked(linked(&link)),
            Some(Ok(station::Connected::GivenUp(reason))) => Connected::GivenUp(why(reason)),
            Some(Ok(station::Connected::Replaced)) => Connected::Replaced,
            Some(Err(StationRefusal::NoNetwork)) => Connected::NoNetwork,
            Some(Err(_)) | None => Connected::Refused,
        }
    }

    async fn disconnect(&mut self, Disconnect: Disconnect) -> Disconnected {
        match self.disconnect.ask(()).await {
            Some(()) => Disconnected::Done,
            None => Disconnected::Unserved,
        }
    }

    async fn end_radio(&mut self, EndRadio: EndRadio) -> RadioEnded {
        match self.stop.ask(()).await {
            Some(()) => RadioEnded::Done,
            None => RadioEnded::Unserved,
        }
    }

    async fn read_refused(&mut self, ReadRefused: ReadRefused) -> Refused {
        match self.refused.ask(()).await {
            Some(Some(refused)) => Refused::Counted(counts(&refused)),
            Some(None) => Refused::NoData,
            None => Refused::Unserved,
        }
    }
}

const fn counts(refused: &RxRefusals) -> Counts {
    Counts {
        no_place_to_wait: refused.no_place_to_wait,
        no_room_at_once: refused.no_room_at_once,
        late: refused.late,
        fragment: refused.fragment,
        link_held: refused.link_held,
        no_link: refused.no_link,
        foreign: refused.foreign,
        unverified: refused.unverified,
        no_key: refused.no_key,
        earlier_key: refused.earlier_key,
        replayed: refused.replayed,
        duplicate: refused.duplicate,
        own: refused.own,
        aggregated_eapol: refused.aggregated_eapol,
        undecapsulable: refused.undecapsulable,
        amsdu_addresses: refused.amsdu_addresses,
        no_agreement: refused.no_agreement,
        reorder: refused.reorder,
    }
}
