//! The gate of speed: what a station has to carry, for how many cycles and how soon. The cases of speed tell, and these judge.

use std::time::{Duration, Instant};

use oer_hil_host_echo::link::{
    Goes, LASTS, OCTETS, from_the_device, speed, spread, streams, to_the_device,
};
use oer_hil_host_echo::traffic::{self, ECHOES};
use oer_hil_host_harness::{Case, Cause, Cx, Failure, Group, Main, Scenario, check};
use oer_hil_services_link::StreamWay;
use oer_hil_services_station::Security;
use oer_lab_records::router::{HeBasicSet, RouterChannelWidth, RouterFormat, RouterSecurity};
use serde_json::{Value, json};

use crate::he::demanding;
use crate::life::{self, soon};
use crate::measured::{self, FLOOD, Joined, told_of};
use crate::network::{HEARD_NEEDS, Network};
use crate::station::{joins, leases, names};
use crate::{KEYS, LINK, leaves, none_lost};

/// What datagrams of 1 472 octets have to hold.
#[derive(Clone, Copy, Debug)]
struct Gate {
    /// Megabits of their texts a second, at the least.
    mbit_per_s: f64,
    /// The busy cycles of both harts for one, and how busy either may be, in permille; none where nothing is asked.
    costs: Option<Cost>,
}

#[derive(Clone, Copy, Debug)]
struct Cost {
    cycles: u64,
    busy_permille: u64,
}

/// To the station at 40 MHz, and from it.
const RECEIVED: Gate = Gate {
    mbit_per_s: 112.0,
    costs: Some(Cost {
        cycles: 26_900,
        busy_permille: 400,
    }),
};
const SENT: Gate = Gate {
    mbit_per_s: 122.0,
    costs: Some(Cost {
        cycles: 24_700,
        busy_permille: 400,
    }),
};
/// Either way by HE at 20 MHz.
const BY_HE: Gate = Gate {
    mbit_per_s: 80.0,
    costs: None,
};
/// Of a stream at 40 MHz, to the station and from it.
const STREAM_RECEIVED: f64 = 85.0;
const STREAM_SENT: f64 = 75.0;
/// From the request to an address, with every channel looked at.
const JOINS: Duration = Duration::from_secs(5);
/// Datagrams of a third of a full one's octets, at what every image carries.
const SMALL: (u64, u16) = (40_000_000, 512);
/// How long the channel is looked at before a case, and how busy it may be, in permille: 64 of 255.
const QUIET: Duration = Duration::from_secs(12);
const QUIET_PERMILLE: u64 = 251;
/// The clock of a hart.
const MHZ: u64 = 320;

const WIDE: RouterFormat = RouterFormat::Ht(RouterChannelWidth::Mhz40Below);
const HE: RouterFormat = demanding(HeBasicSet::To7);

const fn case(name: &'static str, run: fn(&mut Cx<'_>) -> Result<(), Failure>) -> Case {
    Case {
        name,
        within: Duration::from_secs(240),
        run,
    }
}

const AT_HT40: [Case; 10] = [
    case("received", |cx| received(cx, WIDE, RECEIVED)),
    case("sent", |cx| sent(cx, WIDE, SENT)),
    case("stream-received", |cx| {
        stream(cx, StreamWay::FromTheHost, STREAM_RECEIVED)
    }),
    case("stream-sent", |cx| {
        let ms = u32::try_from(LASTS.as_millis()).unwrap_or(u32::MAX);
        stream(cx, StreamWay::ToTheHost { ms }, STREAM_SENT)
    }),
    case("small-received", small),
    case("echoes", |cx| echoes(cx, WIDE)),
    case("echoes-beside-received", |cx| beside(cx, Ways::Received)),
    case("echoes-beside-sent", |cx| beside(cx, Ways::Sent)),
    case("both-ways-65", measured::ht40_both_ways_65),
    case("both-ways-full", measured::ht40_both_ways_full),
];
const AT_HE20: [Case; 3] = [
    case("he-received", |cx| received(cx, HE, BY_HE)),
    case("he-sent", |cx| sent(cx, HE, BY_HE)),
    case("he-echoes", |cx| echoes(cx, HE)),
];
const LIFE: [Case; 2] = [
    case("joins", soon_joined),
    Case {
        name: "lost-and-found",
        within: Duration::from_secs(360),
        run: life::lost_and_found,
    },
];

/// The program of scenario `name`, which holds `image` to the gate at 40 MHz.
pub fn main(name: &'static str, image: &'static str) -> Main {
    holds(name, image, &[of(&AT_HT40), of(&LIFE)])
}

/// The same of an `image` with HE, at 20 MHz.
pub fn of_he(name: &'static str, image: &'static str) -> Main {
    holds(name, image, &[of(&AT_HE20)])
}

const fn of(cases: &'static [Case]) -> Group {
    Group::built(&[("dut", &["speed"])], cases).leasing(&HEARD_NEEDS)
}

fn holds(name: &'static str, image: &'static str, groups: &[Group]) -> Main {
    let scenario = Scenario::new(name, image, &KEYS).using_air_exclusively();
    oer_hil_host_harness::main(&scenario, groups)
}

/// The station in a network of `format`, on a channel that was quiet.
fn joined(cx: &mut Cx<'_>, format: RouterFormat) -> Result<Joined, Failure> {
    let network = Network::of(cx, RouterSecurity::Wpa3, format)?;
    names(cx, &network, Security::Wpa3, network.passphrase())?;
    joins(cx, LINK)?;
    let address = leases(cx, LINK)?;
    let mhz = if matches!(format, RouterFormat::He { .. }) {
        20
    } else {
        40
    };
    let joined = Joined::watched(cx, address, mhz, QUIET)?;
    match joined.busy_permille() {
        Some(busy) if busy <= QUIET_PERMILLE => Ok(joined),
        busy => Err(Failure::NotJudged(
            Cause::Stand,
            format!("the channel was busy to {busy:?} permille before anything went"),
        )),
    }
}

fn received(cx: &mut Cx<'_>, format: RouterFormat, gate: Gate) -> Result<(), Failure> {
    let mut joined = joined(cx, format)?;
    let offered = match format {
        RouterFormat::He { .. } => FLOOD,
        RouterFormat::NonHt | RouterFormat::Ht(_) => measured::Wide::Mhz40.offered(),
    };
    let taken = to_the_device(cx, &joined.socket, (offered, OCTETS), &mut ())?;
    let held = Carried::of(&taken.told);
    cx.measure("received", taken.told);
    cx.measure("carried", json!(format!("{held:?}")));
    joined.ends(cx, "traffic")?;
    leaves(cx)?;
    none_lost(&told_of(taken.refused)?)?;
    held.holds(gate)
}

fn sent(cx: &mut Cx<'_>, format: RouterFormat, gate: Gate) -> Result<(), Failure> {
    let mut joined = joined(cx, format)?;
    let (sent, _) = from_the_device(cx, &joined.socket, Goes::One, &mut ())?;
    let held = Carried::of(&sent);
    cx.measure("sent", sent);
    cx.measure("carried", json!(format!("{held:?}")));
    joined.ends(cx, "traffic")?;
    leaves(cx)?;
    held.holds(gate)
}

fn stream(cx: &mut Cx<'_>, way: StreamWay, mbit_per_s: f64) -> Result<(), Failure> {
    let mut joined = joined(cx, WIDE)?;
    let streamed = streams(cx, joined.address, way, |address| match way {
        StreamWay::ToTheHost { .. } => traffic::read_stream((address, traffic::ECHO)),
        StreamWay::FromTheHost => traffic::write_stream((address, traffic::ECHO), LASTS),
    })?;
    let held = Carried::of(&streamed.told);
    cx.measure("stream", streamed.told);
    joined.ends(cx, "traffic")?;
    leaves(cx)?;
    streamed.whole?;
    held.holds(Gate {
        mbit_per_s,
        costs: None,
    })
}

/// None that the MAC had acknowledged is lost where the frames are small and the rate is one that the image carries.
fn small(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut joined = joined(cx, WIDE)?;
    let taken = to_the_device(cx, &joined.socket, SMALL, &mut ())?;
    cx.measure("received", taken.told);
    joined.ends(cx, "traffic")?;
    leaves(cx)?;
    none_lost(&told_of(taken.refused)?)
}

/// A hundred lone echoes, 20 ms apart, with nothing beside them.
fn echoes(cx: &mut Cx<'_>, format: RouterFormat) -> Result<(), Failure> {
    let mut joined = joined(cx, format)?;
    // The router keeps the first frames of a link until it has asked for an agreement.
    let first = traffic::datagrams(joined.address)?;
    let came = traffic::quick(joined.address)?;
    cx.measure("echoes", json!({ "first": first, "then": spread(&came) }));
    joined.ends(cx, "traffic")?;
    leaves(cx)?;
    soon(&came)
}

#[derive(Clone, Copy)]
enum Ways {
    Received,
    Sent,
}

/// As many beside all that the air carries one way: none is lost.
fn beside(cx: &mut Cx<'_>, ways: Ways) -> Result<(), Failure> {
    let mut joined = joined(cx, WIDE)?;
    let echoes = traffic::Echoes::begin(joined.address)?;
    let told = match ways {
        Ways::Received => {
            let offered = (measured::Wide::Mhz40.offered(), OCTETS);
            to_the_device(cx, &joined.socket, offered, &mut ())?.told
        }
        Ways::Sent => from_the_device(cx, &joined.socket, Goes::One, &mut ())?.0,
    };
    let came = echoes.ended()?;
    cx.measure("beside", told);
    cx.measure("echoes", spread(&came));
    joined.ends(cx, "traffic")?;
    leaves(cx)?;
    check(
        came.len() == ECHOES,
        format!("{} of {ECHOES} echoes came back", came.len()),
    )
}

/// From the request to an address. The image looks at all channels of its country, and the network is on the last.
fn soon_joined(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let network = Network::of(cx, RouterSecurity::Wpa3, WIDE)?;
    names(cx, &network, Security::Wpa3, network.passphrase())?;
    let begun = Instant::now();
    joins(cx, LINK)?;
    let linked = begun.elapsed();
    leases(cx, LINK)?;
    let took = begun.elapsed();
    cx.measure(
        "joined",
        json!({ "linked_ms": linked.as_millis(), "address_ms": took.as_millis() }),
    );
    leaves(cx)?;
    check(
        took <= JOINS,
        format!("an address came {took:?} behind the request"),
    )
}

/// What a case carried, by what the device and this host told of it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Carried {
    mbit_per_s: f64,
    /// The busy cycles of both harts for a datagram, and either's busy permille; none of an image that keeps no account.
    cost: Option<(u64, [u64; 2])>,
}

impl Carried {
    fn of(told: &Value) -> Self {
        let number = |key: &str| told.pointer(&format!("/device/{key}"))?.as_u64();
        let cost = || {
            let busy = [
                number("network_hart_busy_permille")?,
                number("console_hart_busy_permille")?,
            ];
            // Microseconds by megahertz are cycles.
            let cycles = number("us")?
                .checked_mul(MHZ)?
                .checked_mul(busy.iter().sum())?
                .checked_div(1_000)?
                .checked_div(number("datagrams")?)?;
            Some((cycles, busy))
        };
        Self {
            mbit_per_s: speed(told),
            cost: cost(),
        }
    }

    fn holds(self, gate: Gate) -> Result<(), Failure> {
        check(
            self.mbit_per_s >= gate.mbit_per_s,
            format!("{} Mbit/s for {}", self.mbit_per_s, gate.mbit_per_s),
        )?;
        let Some(costs) = gate.costs else {
            return Ok(());
        };
        let Some((cycles, busy)) = self.cost else {
            let why = "the image keeps no account of both harts".to_owned();
            return Err(Failure::NotJudged(Cause::Evidence, why));
        };
        check(
            cycles <= costs.cycles && busy.iter().all(|busy| *busy <= costs.busy_permille),
            format!(
                "{cycles} cycles a datagram, the harts busy to {busy:?} permille, for {costs:?}"
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(mbit: f64, busy: [u64; 2]) -> Value {
        json!({
            "mbit_per_s": mbit,
            "device": {
                "us": 10_000_000, "datagrams": 100_000,
                "network_hart_busy_permille": busy[0], "console_hart_busy_permille": busy[1],
            },
        })
    }

    #[test]
    fn a_datagram_costs_the_busy_cycles_of_both_harts() {
        // 10 s of 320 MHz are 32 000 cycles for each of a hundred thousand, and the two are busy for 0.8 of one hart.
        let carried = Carried::of(&told(117.8, [300, 500]));
        assert_eq!(carried.cost, Some((25_600, [300, 500])));
    }

    #[test]
    fn a_gate_is_held_by_the_speed_the_cycles_and_each_hart() {
        let holds = |mbit, busy| Carried::of(&told(mbit, busy)).holds(RECEIVED);
        assert!(holds(112.0, [400, 400]).is_ok());
        assert!(matches!(holds(111.9, [400, 400]), Err(Failure::Fail(_))));
        assert!(matches!(holds(112.0, [300, 401]), Err(Failure::Fail(_))));
        let gate = Gate {
            mbit_per_s: 100.0,
            costs: Some(Cost {
                cycles: 25_599,
                busy_permille: 1_000,
            }),
        };
        let dear = Carried::of(&told(112.0, [400, 400])).holds(gate);
        assert!(matches!(dear, Err(Failure::Fail(_))));
    }

    #[test]
    fn a_gate_of_cycles_judges_nothing_without_an_account() {
        let told = json!({ "mbit_per_s": 120.0, "device": { "us": 1, "datagrams": 1 } });
        let carried = Carried::of(&told);
        assert!(matches!(
            carried.holds(RECEIVED),
            Err(Failure::NotJudged(Cause::Evidence, _))
        ));
        assert!(carried.holds(BY_HE).is_ok());
    }
}
