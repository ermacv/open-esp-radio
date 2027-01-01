//! The host's commands, carried out by the application's ends of the access point.

use core::future::poll_fn;
use oer::access_point::{
    AccessPoint, ApClientLimit, ApProfile, Asker, ClientsWatch, Handles, Network, NetworkName,
    NetworkWatch, Passphrase, Password, PersonalTransition, RsnOverriding, SaePassword,
    ServeRefused, Shown, Ssid, Started,
};

use oer::radio::{Radio, Unserved};
use oer::time::{Clock, Duration, Timer};
use oer_hil_services_access_point::{
    CLIENTS, Commander, EndRadio, Halt, Halted, NameNetwork, Named, RadioEnded, Restart, Restarts,
    Security, Serve, Served,
};
use oer_portable_memory_hand_over::one_context::Bell;

use crate::settings::DTIM;
use crate::stands::why;

/// The network that the host named last, which its next Serve has run; none before the first.
pub type NamedNetwork = Option<ApProfile<CLIENTS>>;

/// What the host's commands need of the access point and its radio.
pub struct Commands<'a, C> {
    access_point: AccessPoint<'static, CLIENTS>,
    radio: Radio<'static>,
    /// In its own place: it is the largest thing here.
    named: &'static mut NamedNetwork,
    secrets: Asker<'static>,
    clock: C,
    restarts: &'a Bell,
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
        let commands = Self {
            access_point,
            radio,
            named,
            secrets,
            clock,
            restarts,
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

impl<C: Clock> Commander for Commands<'_, C> {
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

    async fn serve(&mut self, Serve: Serve) -> Served {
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

    async fn halt(&mut self, Halt: Halt) -> Halted {
        match self.access_point.halt().await {
            Ok(()) => Halted::Done,
            Err(Unserved) => Halted::Unserved,
        }
    }

    async fn restart(&mut self, Restart: Restart) -> Restarts {
        self.restarts.ring();
        Restarts
    }

    async fn end_radio(&mut self, EndRadio: EndRadio) -> RadioEnded {
        match self.radio.stop().await {
            Ok(()) => RadioEnded::Done,
            Err(Unserved) => RadioEnded::Unserved,
        }
    }
}
