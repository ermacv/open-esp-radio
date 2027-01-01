//! The host's commands, carried out by the application's ends of the access point.

use core::future::poll_fn;
use oer::access_point::{
    self, AccessPointRefusal, ApClientLimit, ApProfile, Asker, Named as Taken, Network,
    NetworkName, Passphrase, Password, PersonalTransition, RsnOverriding, SaePassword, ServeEnd,
    Shown, Ssid, Started,
};

use oer::radio::RadioStop;
use oer::time::{Clock, Duration, Timer};
use oer_hil_services_access_point::{
    CLIENTS, Commander, EndRadio, Halt, Halted, NameNetwork, Named, RadioEnded, Restart, Restarts,
    Security, Serve, Served,
};
use oer_portable_memory_hand_over::exchange::Line;
use oer_portable_memory_hand_over::one_context::Bell;

use crate::settings::DTIM;
use crate::stands::{AsksClients, AsksStanding, why};

type Wakes = oer_portable_memory_hand_over::AtomicWaker;

/// The access point's ends that the host's commands need.
pub struct Commands<'a, C> {
    network: Line<'static, ApProfile<CLIENTS>, Taken<CLIENTS>, Wakes, Wakes>,
    serve: Line<'static, (), ServeEnd, Wakes, Wakes>,
    halt: Line<'static, (), (), Wakes, Wakes>,
    stop: Line<'static, (), (), Wakes, Wakes>,
    secrets: Asker<'static>,
    clock: C,
    restarts: &'a Bell,
}

impl<'a, C> Commands<'a, C> {
    /// They, over the ends of an access point and its radio's stop, and those for its standing and its clients. `restarts` rings as the chip is to
    /// start anew ([`asked_to_restart`]).
    pub fn over(
        (asks, stop): (
            access_point::Asks<'static, 'static, CLIENTS>,
            RadioStop<'static>,
        ),
        secrets: Asker<'static>,
        clock: C,
        restarts: &'a Bell,
    ) -> (Self, AsksStanding, AsksClients) {
        let commands = Self {
            network: Line::new(asks.network),
            serve: Line::new(asks.serve),
            halt: Line::new(asks.halt),
            stop: Line::new(stop),
            secrets,
            clock,
            restarts,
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
        let profile = ApProfile {
            ssid,
            security,
            dtim_period: DTIM,
            limit: ApClientLimit::ALL,
        };
        match self.network.call(profile).await.ok() {
            Some(Ok(())) => Named::Taken {
                secret_us: u32::try_from(took.as_micros()).unwrap_or(u32::MAX),
            },
            Some(Err(_)) | None => Named::Refused,
        }
    }

    async fn serve(&mut self, Serve: Serve) -> Served {
        match self.serve.call(()).await.ok() {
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
        match self.halt.call(()).await.ok() {
            Some(()) => Halted::Done,
            None => Halted::Unserved,
        }
    }

    async fn restart(&mut self, Restart: Restart) -> Restarts {
        self.restarts.ring();
        Restarts
    }

    async fn end_radio(&mut self, EndRadio: EndRadio) -> RadioEnded {
        match self.stop.call(()).await.ok() {
            Some(()) => RadioEnded::Done,
            None => RadioEnded::Unserved,
        }
    }
}
