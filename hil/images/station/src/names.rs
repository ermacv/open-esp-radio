//! The host's questions of names, carried out by a program of the network's, as an application asks.

use embassy_futures::select::{Either, select};
use oer::network::core::{Addresses, NoAddresses};
use oer::network::runtime::Resolver;
use oer::network::wire::dns::Name;
use oer::time::{Duration, Timer};
use oer_hil_services_names::{Commander, End, LookUp, LookedUp, Observer, Why};
use oer_portable_memory_hand_over::exchange::{Answering, Asking, Line};

/// How long a name is waited for: longer than its servers have for it.
const PATIENCE: Duration = Duration::from_secs(60);

/// The console's end: it asks the program.
pub struct LooksUp<'d>(Line<'d, LookUp, LookedUp>);

impl<'d> LooksUp<'d> {
    #[must_use]
    pub const fn over(asks: Asking<'d, LookUp, LookedUp>) -> Self {
        Self(Line::new(asks))
    }
}

impl Commander for LooksUp<'_> {
    async fn look_up(&mut self, asked: LookUp) -> LookedUp {
        let answer = self.0.call(asked).await;
        answer.unwrap_or(LookedUp {
            end: End::GivenUp,
            us: 0,
        })
    }
}

/// Each question of names is a command.
pub struct NothingAnswered;

impl Observer for NothingAnswered {}

/// The program: it looks up each name that it is asked for.
pub async fn looks_up(
    resolver: &mut Resolver<'_>,
    asked: &mut Answering<'_, LookUp, LookedUp>,
    timer: &impl Timer,
) -> ! {
    loop {
        let reply = asked.next().await;
        let begun = timer.now();
        let name = reply.look(|asked| asked.name.clone());
        let end = match Name::new(&name) {
            Ok(name) => {
                let until = begun.saturating_add(PATIENCE);
                match select(resolver.addresses(name), timer.wait_until(until)).await {
                    Either::First(Ok(found)) => found_as(&found),
                    Either::First(Err(why)) => End::None(told(why)),
                    Either::Second(()) => End::GivenUp,
                }
            }
            Err(_) => End::Unfit,
        };
        let took = timer.now().saturating_duration_since(begun).as_micros();
        reply.give(LookedUp {
            end,
            us: u32::try_from(took).unwrap_or(u32::MAX),
        });
    }
}

fn found_as(found: &Addresses) -> End {
    let mut addresses = heapless::Vec::new();
    for address in found.as_slice() {
        // The message has room for as many as an answer keeps.
        if addresses.push(address.octets()).is_err() {
            break;
        }
    }
    End::Found {
        addresses,
        holds_seconds: u32::try_from(found.holds().as_micros() / 1_000_000).unwrap_or(u32::MAX),
    }
}

const fn told(why: NoAddresses) -> Why {
    match why {
        NoAddresses::NoSuchName => Why::NoSuchName,
        NoAddresses::NoAddress => Why::NoAddress,
        NoAddresses::Failed => Why::Failed,
        NoAddresses::Silent => Why::Silent,
        NoAddresses::TooLong => Why::TooLong,
        NoAddresses::NoServers => Why::NoServers,
        NoAddresses::Local => Why::Local,
        NoAddresses::Retired => Why::Retired,
    }
}
