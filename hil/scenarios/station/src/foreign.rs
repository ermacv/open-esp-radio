//! How fast the link is with an access point of another make, the stand's second router: datagrams and a stream each way, in a
//! network that is as wide as it is from its first beacon on, and a stream over a longer way. What it does is told beside each
//! figure: the lengths of its chains and of the device's, the rates, and what went again, as the router hears both.

use std::time::Duration;

use oer_hil_host_air::Rates;
use oer_hil_host_harness::{Case, Cx, Failure, check};
use oer_hil_services_station::{LinkStands, Security, StreamWay};
use oer_lab_records::router::RouterCoexistence;
use oer_lab_records::second_router::{SECOND_ADDRESS, SecondState};
use oer_protocols_ieee802_wire::Eui48;
use serde_json::{Value, json};

use crate::beside::Beside;
use crate::measured::{
    Goes, LASTS, OCTETS, Wide, difference, from_the_station, own_chains, socket_to, spread,
    streams, to_the_station,
};
use crate::network::{Listens, Network, text};
use crate::overlap::ENDS;
use crate::station::{joins, leases_in, names, stands};
use crate::{LINK, leaves, traffic};

pub const CASES: [Case; 2] = [
    Case {
        name: "foreign-chains",
        within: Duration::from_secs(900),
        run: foreign_chains,
    },
    Case {
        name: "a-long-way",
        within: Duration::from_secs(600),
        run: a_long_way,
    },
];

/// How much longer the way to the stations is, in milliseconds.
const LONGER: [u16; 2] = [20, 60];

/// What the device does for ten seconds.
#[derive(Clone, Copy)]
enum Moves {
    GivesDatagrams,
    TakesDatagrams,
    GivesStream,
    TakesStream,
}

impl Moves {
    const fn name(self) -> &'static str {
        match self {
            Self::GivesDatagrams => "datagrams-from-it",
            Self::TakesDatagrams => "datagrams-to-it",
            Self::GivesStream => "stream-from-it",
            Self::TakesStream => "stream-to-it",
        }
    }
}

/// Datagrams and a stream each way at 20 MHz and at 40. The streams are whole and the link stands; the rest is told.
fn foreign_chains(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let all = [
        Moves::GivesDatagrams,
        Moves::TakesDatagrams,
        Moves::GivesStream,
        Moves::TakesStream,
    ];
    for (name, wide) in [("20", Wide::Mhz20), ("40", Wide::Mhz40)] {
        network_of(cx, name, (wide, 0), &all)?;
    }
    Ok(())
}

/// A stream each way at 40 MHz, over a way that is longer by [`LONGER`].
fn a_long_way(cx: &mut Cx<'_>) -> Result<(), Failure> {
    for delay_ms in LONGER {
        let name = format!("{delay_ms}-ms");
        let all = [Moves::GivesStream, Moves::TakesStream];
        network_of(cx, &name, (Wide::Mhz40, delay_ms), &all)?;
    }
    Ok(())
}

/// A network of the second router's, and `all` over the device's link in it, one behind the other.
fn network_of(
    cx: &mut Cx<'_>,
    of: &str,
    (wide, delay_ms): (Wide, u16),
    all: &[Moves],
) -> Result<(), Failure> {
    let form = (wide.width(), RouterCoexistence::Ignored);
    let (network, serves) =
        Network::of_the_second_router(cx, &format!("{of}-network"), form, delay_ms)?;
    names(cx, &network, Security::Wpa2, network.passphrase())?;
    joins(cx, LINK)?;
    let address = leases_in(cx, LINK, SECOND_ADDRESS)?;
    let before = stands(cx)?;
    cx.measure(format!("{of}-echoes"), spread(&traffic::quick(address)?));
    for goes in all {
        let name = format!("{of}-{}", goes.name());
        let own = Eui48::new(before.own);
        let ear = Listens::to_headers_by_the_router(cx, &format!("{name}.pcap"), wide.capture())?;
        let from = Network::second_state(cx, &format!("{name}-begins"))?;
        let chains = own_chains(cx)?;
        let (told, whole) = match goes {
            Moves::GivesDatagrams => {
                let socket = socket_to(address)?;
                let (told, _) = from_the_station(cx, &socket, Goes::One, &mut Beside::Nobody)?;
                (told, Ok(()))
            }
            Moves::TakesDatagrams => {
                let offered = (wide.offered(), OCTETS);
                let socket = socket_to(address)?;
                let taken = to_the_station(cx, &socket, offered, &mut Beside::Nobody)?;
                (taken.told, Ok(()))
            }
            Moves::GivesStream => {
                let ms = u32::try_from(LASTS.as_millis()).unwrap_or(u32::MAX);
                let way = StreamWay::ToTheHost { ms };
                let streamed = streams(cx, address, way, traffic::read_stream)?;
                (streamed.told, streamed.whole)
            }
            Moves::TakesStream => {
                let host = |address| traffic::write_stream(address, LASTS);
                let streamed = streams(cx, address, StreamWay::FromTheHost, host)?;
                (streamed.told, streamed.whole)
            }
        };
        let now = own_chains(cx)?;
        let to = Network::second_state(cx, &format!("{name}-ends"))?;
        let [to_it, from_it] = ear.ends_with_both_ways(own)?;
        cx.measure(
            &name,
            json!({
                "it_hears_the_device": heard_at(&to, own),
                "went": told,
                "its_chains": difference(&chains, &now),
                "frames_to_it": frames(&to_it),
                "frames_from_it": frames(&from_it),
                "the_access_point_began": { "channel": from.channel, "stations": from.stations },
                "the_access_point_ended": { "channel": to.channel, "stations": to.stations },
            }),
        );
        whole?;
    }
    let behind = stands(cx)?;
    leaves(cx)?;
    serves.end(ENDS)?;
    check(
        behind.interrupted == before.interrupted && matches!(behind.link, LinkStands::Linked(_)),
        format!("the link fell: {behind:?}"),
    )
}

/// Those with data, and the BlockAcks that answer chains of the other way: the frames of one way by the BlockAcks of the
/// other are the length of a chain.
fn frames(rates: &Rates) -> Value {
    let mut told = rates.told();
    told.retain(|(kind, ..)| ["Data ", "BlockAck "].iter().any(|of| kind.starts_with(of)));
    json!(told)
}

/// How loud the access point hears `station`, by its own word.
fn heard_at(state: &SecondState, station: Eui48) -> Option<&str> {
    state
        .stations
        .iter()
        .find(|one| one.mac == text(station))
        .and_then(|one| one.says.get("signal"))
        .map(String::as_str)
}
