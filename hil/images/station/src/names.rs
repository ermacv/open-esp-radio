//! The host's questions of names, carried out by a program of the network's, as an application asks; and of the names by which
//! the device is found itself.

use embassy_futures::select::{Either, Either3, select, select3};
use oer::network::core::{Addresses, NoAddresses};
use oer::network::mdns::{Handle, Named, Stands};
use oer::network::runtime::Resolver;
use oer::network::wire::dns::Name;
use oer::time::{Duration, Timer};
use oer_hil_services_names::{
    Commander, End, Left, LookUp, LookedUp, Observer, OwnName, OwnNames, OwnStands, ReadOwnNames,
    TakeLeave, Why,
};
use oer_portable_memory_hand_over::exchange::{Answering, Asking, Line};

/// How long a name is waited for: longer than its servers have for it.
const PATIENCE: Duration = Duration::from_secs(60);

/// What the host asks the program.
pub enum Question {
    LookUp(LookUp),
    OwnNames,
    Leave,
}

/// The answer, each to its question.
pub enum Answer {
    LookUp(LookedUp),
    OwnNames(OwnNames),
    Leave(Left),
}

/// The console's end: it asks the program.
pub struct LooksUp<'d>(Line<'d, Question, Answer>);

impl<'d> LooksUp<'d> {
    #[must_use]
    pub const fn over(asks: Asking<'d, Question, Answer>) -> Self {
        Self(Line::new(asks))
    }
}

impl Commander for LooksUp<'_> {
    async fn look_up(&mut self, asked: LookUp) -> LookedUp {
        match self.0.call(Question::LookUp(asked)).await {
            Ok(Answer::LookUp(looked)) => looked,
            _ => LookedUp {
                end: End::GivenUp,
                us: 0,
            },
        }
    }

    async fn read_own_names(&mut self, ReadOwnNames: ReadOwnNames) -> OwnNames {
        match self.0.call(Question::OwnNames).await {
            Ok(Answer::OwnNames(names)) => names,
            _ => OwnNames {
                address: None,
                host: NOBODY,
                service: NOBODY,
            },
        }
    }

    async fn take_leave(&mut self, TakeLeave: TakeLeave) -> Left {
        match self.0.call(Question::Leave).await {
            Ok(Answer::Leave(left)) => left,
            _ => Left { us: u32::MAX },
        }
    }
}

/// The program gave no answer, and no name stands.
const NOBODY: OwnName = OwnName {
    octets: heapless::Vec::new(),
    stands: OwnStands::Asked,
};

/// Each question of names is a command.
pub struct NothingAnswered;

impl Observer for NothingAnswered {}

/// The program: it looks up each name that it is asked for, and answers for those by which the device is found. It answers
/// for the network's address too (`leased`), which it has of the host that is found by it: the network has one watch.
pub async fn looks_up(
    resolver: &mut Resolver<'_>,
    handle: &mut Handle<'_, 1>,
    asked: &mut Answering<'_, Question, Answer>,
    leased: &mut Answering<'_, (), Option<[u8; 4]>>,
    timer: &impl Timer,
) -> ! {
    let mut told = None;
    loop {
        let address = handle.names().address.map(|address| address.octets());
        if address != told
            && let Some(reply) = leased.try_next()
        {
            reply.give(address);
            told = address;
        }
        let wants = async {
            if address == told {
                core::future::pending().await
            } else {
                leased.arrived().await;
            }
        };
        match select3(asked.arrived(), handle.changed(), wants).await {
            Either3::First(()) => {}
            Either3::Second(_) | Either3::Third(()) => continue,
        }
        let Some(reply) = asked.try_next() else {
            continue;
        };
        let begun = timer.now();
        let name = reply.look(|asked| match asked {
            Question::LookUp(asked) => Asks::For(asked.name.clone()),
            Question::OwnNames => Asks::OwnNames,
            Question::Leave => Asks::Leave,
        });
        let us = || {
            let took = timer.now().saturating_duration_since(begun).as_micros();
            u32::try_from(took).unwrap_or(u32::MAX)
        };
        reply.give(match name {
            Asks::For(name) => {
                let end = looked(resolver, &name, timer).await;
                Answer::LookUp(LookedUp { end, us: us() })
            }
            Asks::OwnNames => {
                let names = handle.names();
                Answer::OwnNames(OwnNames {
                    address: names.address.map(|address| address.octets()),
                    host: own(&names.host),
                    service: own(&names.services[0]),
                })
            }
            Asks::Leave => {
                handle.end().await;
                Answer::Leave(Left { us: us() })
            }
        });
    }
}

enum Asks {
    For(heapless::String<{ oer_hil_services_names::NAME }>),
    OwnNames,
    Leave,
}

fn own(named: &Named) -> OwnName {
    OwnName {
        // A label is shorter than that.
        octets: heapless::Vec::from_slice(named.name.label().octets()).unwrap_or_default(),
        stands: match named.stands {
            Stands::Asked => OwnStands::Asked,
            Stands::Ours => OwnStands::Ours,
        },
    }
}

async fn looked(resolver: &mut Resolver<'_>, name: &str, timer: &impl Timer) -> End {
    let Ok(name) = Name::new(name) else {
        return End::Unfit;
    };
    match select(resolver.addresses(name), timer.wait_for(PATIENCE)).await {
        Either::First(Ok(found)) => found_as(&found),
        Either::First(Err(why)) => End::None(told(why)),
        Either::Second(_) => End::GivenUp,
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
