//! The host's questions of names, carried out by a program of the network's, as an application asks; and of the names by which
//! the device is found itself, and finds others.

use embassy_futures::select::{Either, Either3, select, select3};
use oer::network::core::{Addresses, NoAddresses};
use oer::network::mdns::{self, Finder, Handle, Host, Named, NotFound, Rest, Stands};
use oer::network::runtime::Resolver;
use oer::network::wire::dns::Name;
use oer::time::{Duration, Timer};
use oer_hil_echo::place::KIND;
use oer_hil_services_names::{
    Commander, End, FindHost, FindOther, FoundHost, FoundOther, Left, ListOthers, LookUp, LookedUp,
    Observer, Other, Others, OwnName, OwnNames, OwnStands, ReadOwnNames, TakeLeave, Why,
};
use oer_hil_services_names::{TEXT, TEXTS};
use oer_portable_memory_hand_over::exchange::{Answering, Asking, Line};

/// How long a name is waited for: longer than its servers have for it.
const PATIENCE: Duration = Duration::from_secs(60);

/// What the host asks the program.
pub enum Question {
    LookUp(LookUp),
    OwnNames,
    Leave,
    FindHost(FindHost),
    ListOthers,
    FindOther(FindOther),
}

/// The answer, each to its question.
pub enum Answer {
    LookUp(LookedUp),
    OwnNames(OwnNames),
    Leave(Left),
    FoundHost(FoundHost),
    Others(Others),
    FoundOther(FoundOther),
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

    async fn find_host(&mut self, asked: FindHost) -> FoundHost {
        match self.0.call(Question::FindHost(asked)).await {
            Ok(Answer::FoundHost(found)) => found,
            _ => FoundHost {
                end: Err(Why::Retired),
                us: 0,
            },
        }
    }

    async fn list_others(&mut self, ListOthers: ListOthers) -> Others {
        match self.0.call(Question::ListOthers).await {
            Ok(Answer::Others(others)) => others,
            _ => none_listed(0),
        }
    }

    async fn find_other(&mut self, asked: FindOther) -> FoundOther {
        match self.0.call(Question::FindOther(asked)).await {
            Ok(Answer::FoundOther(found)) => found,
            _ => FoundOther {
                end: Err(Why::Retired),
                us: 0,
            },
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
pub async fn looks_up<const FOUND: usize>(
    (resolver, finder): (&mut Resolver<'_>, &mut Finder<'_, FOUND>),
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
            Question::FindHost(asked) => Asks::Host(asked.host.clone()),
            Question::ListOthers => Asks::Others,
            Question::FindOther(asked) => Asks::Other(asked.name.clone()),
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
            Asks::Host(host) => {
                let end = host_of(finder, &host).await;
                Answer::FoundHost(FoundHost { end, us: us() })
            }
            Asks::Others => {
                let mut others = others_of(finder).await;
                others.us = us();
                Answer::Others(others)
            }
            Asks::Other(name) => {
                let end = other_of(finder, &name).await;
                Answer::FoundOther(FoundOther { end, us: us() })
            }
        });
    }
}

enum Asks {
    For(heapless::String<{ oer_hil_services_names::NAME }>),
    OwnNames,
    Leave,
    Host(Label),
    Others,
    Other(Label),
}

type Label = oer_hil_services_names::Label;

/// As many of `items` as there is room for.
fn as_many<T, const ROOM: usize>(items: impl Iterator<Item = T>) -> heapless::Vec<T, ROOM> {
    let mut kept = heapless::Vec::new();
    for item in items {
        if kept.push(item).is_err() {
            break;
        }
    }
    kept
}

async fn host_of<const FOUND: usize>(
    finder: &mut Finder<'_, FOUND>,
    host: &Label,
) -> Result<heapless::Vec<[u8; 4], { oer_hil_services_names::ADDRESSES }>, Why> {
    let host = mdns::Label::new(host).ok_or(Why::NoSuchName)?;
    let found = finder.addresses(host).await.map_err(not_found)?;
    Ok(as_many(found.iter().map(|address| address.octets())))
}

const fn none_listed(us: u32) -> Others {
    Others {
        names: heapless::Vec::new(),
        count: 0,
        more: false,
        us,
    }
}

async fn others_of<const FOUND: usize>(finder: &mut Finder<'_, FOUND>) -> Others {
    let mut others = none_listed(0);
    if let Ok(found) = finder.services(KIND).await {
        for name in found.names() {
            others.count = others.count.saturating_add(1);
            // A label is shorter than the message's; what is beyond its room for names is counted alone.
            if let Ok(name) = Label::from_slice(name.octets())
                && others.names.push(name).is_err()
            {
                continue;
            }
        }
        others.more = found.rest() == Rest::Some;
    }
    others
}

async fn other_of<const FOUND: usize>(
    finder: &mut Finder<'_, FOUND>,
    name: &Label,
) -> Result<Other, Why> {
    let name = mdns::Label::new(name).ok_or(Why::NoSuchName)?;
    let at = finder.service(name, KIND).await.map_err(not_found)?;
    let (host, address) = match at.host {
        Host::Local(host, address) => (
            Label::from_slice(host.octets()).unwrap_or_default(),
            Some(address.octets()),
        ),
        Host::Elsewhere(_) => (Label::new(), None),
    };
    Ok(Other {
        host,
        address,
        port: at.port,
        texts: as_many::<_, TEXTS>(
            at.texts()
                .map(|text| as_many::<_, TEXT>(text.iter().copied())),
        ),
    })
}

const fn not_found(why: NotFound) -> Why {
    match why {
        NotFound::NoAddress => Why::NoAddress,
        NotFound::Silent => Why::Silent,
        NotFound::Retired => Why::Retired,
    }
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
