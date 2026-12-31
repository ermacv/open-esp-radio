//! The host's commands, carried out by the application's ends of the access point.

use oer::access_point::{
    self, AccessPointRefusal, ApClientLimit, ApProfile, Asker, Named as Taken, Network,
    NetworkName, Passphrase, Password, PersonalTransition, RsnOverriding, SaePassword, ServeEnd,
    Shown, Ssid, Started,
};
use oer::time::Clock;
use oer_hil_echo::link::End;
use oer_hil_services_access_point::{
    CLIENTS, Commander, EndRadio, Halt, Halted, NameNetwork, Named, RadioEnded, Security, Serve,
    Served,
};

use crate::settings::DTIM;
use crate::stands::{AsksClients, AsksStanding, why};

type Wakes = oer_portable_memory_hand_over::AtomicWaker;

/// The access point's ends that the host's commands need.
pub struct Commands<C> {
    network: End<'static, ApProfile<CLIENTS>, Taken<CLIENTS>, Wakes, Wakes>,
    serve: End<'static, (), ServeEnd, Wakes, Wakes>,
    halt: End<'static, (), (), Wakes, Wakes>,
    stop: End<'static, (), (), Wakes, Wakes>,
    secrets: Asker<'static>,
    clock: C,
}

impl<C> Commands<C> {
    /// They, over the ends of an access point, and those for its standing and its clients.
    pub fn over(
        asks: access_point::Asks<'static, 'static, CLIENTS>,
        secrets: Asker<'static>,
        clock: C,
    ) -> (Self, AsksStanding, AsksClients) {
        let commands = Self {
            network: End::Here(asks.network),
            serve: End::Here(asks.serve),
            halt: End::Here(asks.halt),
            stop: End::Here(asks.stop),
            secrets,
            clock,
        };
        (commands, asks.standing, asks.clients)
    }
}

/// The network of a request; `None` where a length is none's.
fn network(asked: &NameNetwork) -> Option<Network> {
    Some(Network {
        name: NetworkName::new(&asked.name)?,
        password: match asked.security {
            Security::Wpa2 => Password::Wpa2(Passphrase::new(&asked.password)?),
            Security::Wpa3 => Password::Wpa3(SaePassword::new(&asked.password)?, None),
            Security::Wpa2AndWpa3 | Security::Wpa3Overriding => {
                Password::Wpa2AndWpa3(Passphrase::new(&asked.password)?, None)
            }
        },
    })
}

impl<C: Clock> Commander for Commands<C> {
    async fn name_network(&mut self, asked: NameNetwork) -> Named {
        let Some(network) = network(&asked) else {
            return Named::Unfit;
        };
        let Ok(ssid) = Ssid::new(&asked.name) else {
            return Named::Unfit;
        };
        let begun = self.clock.now();
        let Ok(secret) = self.secrets.secret(network).await else {
            return Named::NoSecret;
        };
        let took = self.clock.now().saturating_duration_since(begun);
        let shown = Shown {
            transition: PersonalTransition::Unsaid,
            overriding: match asked.security {
                Security::Wpa3Overriding => RsnOverriding::With,
                Security::Wpa2 | Security::Wpa3 | Security::Wpa2AndWpa3 => RsnOverriding::Without,
            },
        };
        // No password of a request has a name.
        let Ok(security) = secret.serves(shown) else {
            return Named::NoSecret;
        };
        let profile = ApProfile {
            ssid,
            security,
            dtim_period: DTIM,
            limit: ApClientLimit::ALL,
        };
        match self.network.ask(profile).await {
            Some(Ok(())) => Named::Taken {
                secret_us: u32::try_from(took.as_micros()).unwrap_or(u32::MAX),
            },
            Some(Err(_)) | None => Named::Refused,
        }
    }

    async fn serve(&mut self, Serve: Serve) -> Served {
        match self.serve.ask(()).await {
            Some(Ok(Started::Serves(on))) => Served::Serves {
                channel: on.number(),
            },
            Some(Ok(Started::GivenUp(reason))) => Served::GivenUp(why(reason)),
            Some(Ok(Started::Replaced)) => Served::Replaced,
            Some(Err(AccessPointRefusal::NoNetwork)) => Served::NoNetwork,
            Some(Err(_)) | None => Served::Refused,
        }
    }

    async fn halt(&mut self, Halt: Halt) -> Halted {
        match self.halt.ask(()).await {
            Some(()) => Halted::Done,
            None => Halted::Unserved,
        }
    }

    async fn end_radio(&mut self, EndRadio: EndRadio) -> RadioEnded {
        match self.stop.ask(()).await {
            Some(()) => RadioEnded::Done,
            None => RadioEnded::Unserved,
        }
    }
}
