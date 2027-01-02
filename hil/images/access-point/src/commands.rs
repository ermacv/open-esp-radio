//! The host's commands, carried out by the application's ends of the access point.

use core::future::poll_fn;
use oer::access_point::{
    AccessPoint, ApClientLimit, ApProfile, Asker, ClientsWatch, Handles, Network, NetworkName,
    NetworkWatch, Passphrase, Password, PersonalTransition, RemoveRefused, RsnOverriding,
    SaePassword, ServeRefused, Shown, Ssid, Started,
};

use oer::network::{Eui48, IndividualAddress};
use oer::radio::{Radio, Unserved};
use oer::time::{Clock, Duration, Timer};
use oer_hil_services_access_point::{
    CLIENTS, Commander, EndRadio, Halt, Halted, NameNetwork, Named, RadioEnded, Remove, Removed,
    Restart, Restarts, Security, Serve, Served,
};
use oer_portable_memory_hand_over::one_context::Bell;

use crate::settings::DTIM;
use crate::stands::why;

/// The network that the host named last, which its next Serve has run; none before the first.
pub type NamedNetwork = Option<ApProfile<CLIENTS>>;

/// The access point as the host commands it, whatever else its radio has.
pub struct OfAccessPoint<'a, C> {
    pub access_point: AccessPoint<'static, CLIENTS>,
    /// In its own place: it is the largest thing here.
    pub named: &'static mut NamedNetwork,
    pub clock: C,
    /// It rings as the chip is to start anew ([`asked_to_restart`]).
    pub restarts: &'a Bell,
}

/// What the host's commands need of an access point that has the radio alone.
pub struct Commands<'a, C> {
    own: OfAccessPoint<'a, C>,
    radio: Radio<'static>,
    secrets: Asker<'static>,
}

impl<'a, C> Commands<'a, C> {
    /// They, over the handles of an access point and of its radio, the end for secrets, and the place of the network that the
    /// host names; and the watches of the network and of its clients. `restarts` rings as the chip is to start anew
    /// ([`asked_to_restart`]).
    pub fn over(
        (handles, radio): (Handles<'static, 'static, CLIENTS>, Radio<'static>),
        (secrets, named): (Asker<'static>, &'static mut NamedNetwork),
        clock: C,
        restarts: &'a Bell,
    ) -> (
        Self,
        NetworkWatch<'static>,
        ClientsWatch<'static, 'static, CLIENTS>,
    ) {
        let Handles {
            access_point,
            network,
            clients,
        } = handles;
        let own = OfAccessPoint {
            access_point,
            named,
            clock,
            restarts,
        };
        let commands = Self {
            own,
            radio,
            secrets,
        };
        (commands, network, clients)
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

/// How long an answer has to leave before the chip's reset.
const LEAVES: Duration = Duration::from_millis(50);

/// Wait until the host asked for another start, by `restarts`, and its answer is out.
pub async fn asked_to_restart(restarts: &Bell, timer: &impl Timer) {
    poll_fn(|cx| restarts.poll(cx)).await;
    if let Some(left) = timer.now().checked_add(LEAVES) {
        timer.wait_until(left).await;
    }
}

impl<C: Clock> OfAccessPoint<'_, C> {
    /// Keep the network of `asked` with its secret, which `secrets` makes.
    pub async fn name_network(&mut self, secrets: &mut Asker<'_>, asked: NameNetwork) -> Named {
        let Some(network) = network(&asked) else {
            return Named::Unfit;
        };
        let Ok(ssid) = Ssid::new(&asked.name) else {
            return Named::Unfit;
        };
        let begun = self.clock.now();
        let Ok(secret) = secrets.secret(network).await else {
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
        *self.named = Some(ApProfile {
            ssid,
            security,
            dtim_period: DTIM,
            limit: ApClientLimit::ALL,
        });
        Named::Taken {
            secret_us: u32::try_from(took.as_micros()).unwrap_or(u32::MAX),
        }
    }

    /// Have the network that was named run.
    pub async fn serve(&mut self, Serve: Serve) -> Served {
        let Some(network) = &*self.named else {
            return Served::NoNetwork;
        };
        match self.access_point.serve(network).await {
            Ok(Started::Serves(on)) => Served::Serves {
                channel: on.number(),
            },
            Ok(Started::GivenUp(reason)) => Served::GivenUp(why(reason)),
            Ok(Started::Replaced) => Served::Replaced,
            Err(ServeRefused::Serves | ServeRefused::GoesOn | ServeRefused::Unserved) => {
                Served::Refused
            }
        }
    }

    /// End it.
    pub async fn halt(&mut self, Halt: Halt) -> Halted {
        match self.access_point.halt().await {
            Ok(()) => Halted::Done,
            Err(Unserved) => Halted::Unserved,
        }
    }

    /// Send a client away.
    pub async fn remove(&mut self, Remove { client }: Remove) -> Removed {
        let Some(client) = IndividualAddress::new(Eui48::new(client)) else {
            return Removed::NotThere;
        };
        match self.access_point.remove(client).await {
            Ok(()) => Removed::Leaves,
            Err(RemoveRefused::NotThere) => Removed::NotThere,
            Err(RemoveRefused::Unserved) => Removed::Unserved,
        }
    }

    /// Have the chip start anew.
    pub fn restart(&self, Restart: Restart) -> Restarts {
        self.restarts.ring();
        Restarts
    }
}

/// Stop `radio`, whatever its roles do.
pub async fn ends(radio: &mut Radio<'_>) -> RadioEnded {
    match radio.stop().await {
        Ok(()) => RadioEnded::Done,
        Err(Unserved) => RadioEnded::Unserved,
    }
}

impl<C: Clock> Commander for Commands<'_, C> {
    async fn name_network(&mut self, asked: NameNetwork) -> Named {
        self.own.name_network(&mut self.secrets, asked).await
    }

    async fn serve(&mut self, asked: Serve) -> Served {
        self.own.serve(asked).await
    }

    async fn halt(&mut self, asked: Halt) -> Halted {
        self.own.halt(asked).await
    }

    async fn remove(&mut self, asked: Remove) -> Removed {
        self.own.remove(asked).await
    }

    async fn restart(&mut self, asked: Restart) -> Restarts {
        self.own.restart(asked)
    }

    async fn end_radio(&mut self, EndRadio: EndRadio) -> RadioEnded {
        ends(&mut self.radio).await
    }
}
