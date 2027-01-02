//! The network of the stand's router, and the laptop's ear beside it.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::Duration;

use oer_hil_host_air::{
    Heard, Joining, Levels, Overlap, Rates, Sent, Told, Way, Widening, between, block_acks,
    joining, levels, sent_by, told,
};
use oer_hil_host_harness::{Cause, Cx, Failure, Need, Operating, Operation};
use oer_lab_records::{
    claims::spectrum::{self, Emits},
    laptop::{LaptopBeacons, LaptopCoexistence, LaptopName, LaptopNetwork, LaptopOperation},
    phone::{PhoneJoined, PhoneKey, PhoneOperation},
    readiness::{LAPTOP, OBSERVER, ROUTER},
    router::{
        CAPTURE_OCTETS, CaptureWidth, HeBasicSet, HeldRate, ManagementProtection,
        RouterChannelWidth, RouterCoexistence, RouterFormat, RouterOperation, RouterSecurity,
        RouterStation, RouterToldNetwork,
    },
    second_router::{SecondServe, SecondState},
    station::{StationAddress, StationPower, StationProfile, StationSecurity, StationTells},
    station_link::StationLink,
};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::channel::{ChannelWidth, Ghz2_4Channel};

/// The router's channel, 20 MHz wide.
pub const CHANNEL: u8 = 13;
/// The second channel of [`WIDE_ON`], by its number: a network there is inside of the air that is claimed.
pub const SECONDARY: u8 = 9;
const ON: Ghz2_4Channel = match Ghz2_4Channel::new(CHANNEL, ChannelWidth::Mhz20) {
    Ok(channel) => channel,
    Err(_) => panic!("channel 13 is one of 2.4 GHz"),
};
pub const NEEDS: [Need; 3] = [
    Need::Exclusive(ROUTER),
    Need::Exclusive(LAPTOP),
    Need::Air {
        channel: ON,
        need: spectrum::Need::Strict,
        emits: Emits::Normal,
    },
];

/// The same with the second channel below, for the networks of 40 MHz.
const WIDE_ON: Ghz2_4Channel = match Ghz2_4Channel::new(CHANNEL, ChannelWidth::Mhz40Below) {
    Ok(channel) => channel,
    Err(_) => panic!("channel 13 has one below it"),
};
/// Those of a network of 20 MHz with the laptop, which goes from the one channel to the other.
pub const MOVING_NEEDS: [Need; 3] = {
    let [router, air] = WIDE_NEEDS;
    [router, air, Need::Exclusive(LAPTOP)]
};
pub const WIDE_NEEDS: [Need; 2] = [
    Need::Exclusive(ROUTER),
    Need::Air {
        channel: WIDE_ON,
        need: spectrum::Need::Strict,
        emits: Emits::Normal,
    },
];

/// The same with the observer, for the cases that judge by which rate a way went.
pub const HEARD_NEEDS: [Need; 3] = {
    let [router, air] = WIDE_NEEDS;
    [router, air, Need::Exclusive(OBSERVER)]
};

/// The same with the laptop, whose network the observer hears.
pub const OVERLAP_NEEDS: [Need; 4] = {
    let [router, air, observer] = HEARD_NEEDS;
    [router, air, observer, Need::Exclusive(LAPTOP)]
};

/// What is kept of each frame that is heard: radiotap and an Association Request, whole.
const WHOLE_REQUEST: u16 = 512;

/// How long the router may take to serve another network, and the laptop to listen and to end.
const SERVED: Duration = Duration::from_secs(120);
const READY: Duration = Duration::from_secs(30);
const END: Duration = Duration::from_secs(40);
/// How long the phone may take for a join, which has 60 s, or a forgetting.
const TAKES: Duration = Duration::from_secs(90);

/// A network of the router's, its name and its passphrase drawn for the case. Neither is printed or kept.
pub struct Network {
    name: String,
    passphrase: String,
    another: String,
}

/// Whether the router answers questions of names on a network.
#[derive(Clone, Copy, Debug)]
pub enum Names {
    Served,
    TakenAway,
}

impl Network {
    /// The router serves a fresh one, 20 MHz of HT, joined by `security`.
    pub fn served(cx: &mut Cx<'_>, security: RouterSecurity) -> Result<Self, Failure> {
        Self::wide(cx, security, RouterChannelWidth::Mhz20)
    }

    /// The same, `width` wide.
    pub fn wide(
        cx: &mut Cx<'_>,
        security: RouterSecurity,
        width: RouterChannelWidth,
    ) -> Result<Self, Failure> {
        Self::of(cx, security, RouterFormat::Ht(width))
    }

    /// The router is a neighbour without HT on the secondary channel of ours: it beacons, answers a Probe Request, and
    /// nobody joins it. [`Self::neighbour_ends`] has it on its own channel again.
    pub fn neighbour(cx: &mut Cx<'_>) -> Result<Self, Failure> {
        let network = Self::drawn()?;
        let of_it = (
            RouterSecurity::Wpa2(ManagementProtection::Offered),
            RouterFormat::NonHt,
        );
        network.applied_on(cx, "neighbour", SECONDARY, of_it, (None, None))?;
        Ok(network)
    }

    /// The router's settings name [`CHANNEL`] again: they stay as they are behind a lease, whose end ends its radio alone.
    pub fn neighbour_ends(self, cx: &mut Cx<'_>) -> Result<(), Failure> {
        self.joined_by(
            cx,
            "neighbour-ends",
            RouterSecurity::Wpa2(ManagementProtection::Offered),
        )
    }

    /// The same of `format`.
    pub fn of(
        cx: &mut Cx<'_>,
        security: RouterSecurity,
        format: RouterFormat,
    ) -> Result<Self, Failure> {
        let network = Self::drawn()?;
        network.applied(cx, "network", (security, format), None)?;
        Ok(network)
    }

    /// The same at 20 MHz of HT, whose password has an identifier in SAE, which is given too.
    pub fn identified(
        cx: &mut Cx<'_>,
        security: RouterSecurity,
    ) -> Result<(Self, String), Failure> {
        let identifier = format!("oer-{}", random(4)?);
        let format = RouterFormat::Ht(RouterChannelWidth::Mhz20);
        let network = Self::drawn()?;
        network.applied(cx, "network", (security, format), Some(identifier.clone()))?;
        Ok((network, identifier))
    }

    /// Two of HE in one set of BSSIDs, joined by their `security`: the one whose beacons tell of both, and the told one.
    pub fn telling(
        cx: &mut Cx<'_>,
        tells: RouterSecurity,
        told: RouterSecurity,
    ) -> Result<(Self, Self), Failure> {
        let (first, second) = (Self::drawn()?, Self::drawn()?);
        let format = RouterFormat::He {
            width: RouterChannelWidth::Mhz20,
            basic: HeBasicSet::To7,
        };
        let network = RouterToldNetwork {
            ssid: second.name.clone(),
            passphrase: second.passphrase.clone(),
            security: told,
        };
        let of_it = (tells, format);
        first.applied_on(cx, "a-set", CHANNEL, of_it, (None, Some(network)))?;
        Ok((first, second))
    }

    /// The router forgets where the station at `address` is, by the operation `name`.
    pub fn forgets(cx: &mut Cx<'_>, name: &str, address: Ipv4Addr) -> Result<(), Failure> {
        let request = RouterOperation::ForgetStation { address };
        let given = cx
            .operate(name, Operation::Router { request })?
            .finished(READY)?;
        cx.measure(name, given.result);
        Ok(())
    }

    /// The told one of them ends, and the other goes on.
    pub fn told_ends(cx: &mut Cx<'_>) -> Result<(), Failure> {
        let request = RouterOperation::EndToldNetwork;
        cx.operate("told-network-ends", Operation::Router { request })?
            .finished(SERVED)?;
        Ok(())
    }

    /// The network of this name and passphrase is joined by `security` from here on, by the operation `name`.
    pub fn joined_by(
        &self,
        cx: &mut Cx<'_>,
        name: &str,
        security: RouterSecurity,
    ) -> Result<(), Failure> {
        let format = RouterFormat::Ht(RouterChannelWidth::Mhz20);
        self.applied(cx, name, (security, format), None)
    }

    /// The network of this name and passphrase, joined by `security`, goes to [`SECONDARY`]: its stations are left behind, and
    /// find it there.
    pub fn moves(
        &self,
        cx: &mut Cx<'_>,
        name: &str,
        security: RouterSecurity,
    ) -> Result<(), Failure> {
        let format = RouterFormat::Ht(RouterChannelWidth::Mhz20);
        self.applied_on(cx, name, SECONDARY, (security, format), (None, None))
    }

    /// One of a fresh name, which the router does not serve yet.
    pub fn unserved() -> Result<Self, Failure> {
        Self::drawn()
    }

    fn applied(
        &self,
        cx: &mut Cx<'_>,
        name: &str,
        (security, format): (RouterSecurity, RouterFormat),
        password_identifier: Option<String>,
    ) -> Result<(), Failure> {
        let more = (password_identifier, None);
        self.applied_on(cx, name, CHANNEL, (security, format), more)
    }

    fn applied_on(
        &self,
        cx: &mut Cx<'_>,
        name: &str,
        channel: u8,
        (security, format): (RouterSecurity, RouterFormat),
        (password_identifier, told): (Option<String>, Option<RouterToldNetwork>),
    ) -> Result<(), Failure> {
        cx.operate(
            name,
            Operation::Router {
                request: RouterOperation::ApplyStationProfile {
                    ssid: self.name.clone(),
                    passphrase: self.passphrase.clone(),
                    password_identifier,
                    channel,
                    format,
                    security,
                    coexistence: RouterCoexistence::Ignored,
                    forward_host: Some(this_host()?),
                    told,
                },
            },
        )?
        .finished(SERVED)?;
        Ok(())
    }

    /// It leaves the air, and its stations are told.
    pub fn goes(&self, cx: &mut Cx<'_>) -> Result<(), Failure> {
        off_the_air(cx)
    }

    /// The laptop joins it by WPA2, until the operation `name` ends.
    pub fn joined_by_the_laptop(&self, cx: &mut Cx<'_>, name: &str) -> Result<Operating, Failure> {
        let joins = cx.operate(
            name,
            Operation::Laptop {
                request: LaptopOperation::Join {
                    profile: StationProfile {
                        ssid: self.name.clone(),
                        passphrase: self.passphrase.clone(),
                        password_identifier: None,
                        channel: CHANNEL,
                        security: StationSecurity::Wpa2,
                        address: StationAddress::Dhcp,
                        power: StationPower::Awake,
                        tells: StationTells::Events,
                    },
                },
            },
        )?;
        joins.ready(SERVED)?;
        Ok(joins)
    }

    /// What the second router says of its network and of each station there.
    pub fn second_state(cx: &mut Cx<'_>, name: &str) -> Result<SecondState, Failure> {
        let given = cx.operate(name, Operation::SecondState)?.finished(READY)?;
        serde_json::from_value(given.result).map_err(|error| {
            Failure::NotJudged(Cause::Stand, format!("the second router's word: {error}"))
        })
    }

    /// The laptop is a neighbour without HT on the secondary channel of ours, until the operation ends.
    pub fn neighbour_by_the_laptop(cx: &mut Cx<'_>) -> Result<Operating, Failure> {
        let network = Self::drawn()?;
        let serves = cx.operate(
            "neighbour",
            Operation::Laptop {
                request: LaptopOperation::Serve {
                    ssid: network.name,
                    passphrase: network.passphrase,
                    channel: SECONDARY,
                    network: LaptopNetwork::Dsss,
                },
            },
        )?;
        serves.ready(SERVED)?;
        Ok(serves)
    }

    /// One of the second router's by WPA2, 40 MHz wide where the air allows it: it looks for others before it is wide, and asks
    /// its stations for them each `scan_seconds`.
    pub fn of_the_second_router_among_others(
        cx: &mut Cx<'_>,
        name: &str,
        scan_seconds: u16,
    ) -> Result<(Self, Operating), Failure> {
        let coexistence = RouterCoexistence::Heeded { scan_seconds };
        Self::of_the_second_router(cx, name, (RouterChannelWidth::Mhz40Below, coexistence), 0)
    }

    /// One of the second router's by WPA2 on a channel so wide, whose way to its stations is `delay_ms` longer than it is.
    pub fn of_the_second_router(
        cx: &mut Cx<'_>,
        name: &str,
        (width, coexistence): (RouterChannelWidth, RouterCoexistence),
        delay_ms: u16,
    ) -> Result<(Self, Operating), Failure> {
        let network = Self::drawn()?;
        let serves = cx.operate(
            name,
            Operation::SecondRouter {
                request: SecondServe {
                    ssid: network.name.clone(),
                    passphrase: network.passphrase.clone(),
                    channel: CHANNEL,
                    width,
                    security: RouterSecurity::Wpa2(ManagementProtection::Offered),
                    coexistence,
                    delay_ms,
                },
            },
        )?;
        serves.ready(SERVED)?;
        Ok((network, serves))
    }

    /// It leaves the air, and nobody is told. `name` is the operation's, one a case.
    pub fn vanishes(&self, cx: &mut Cx<'_>, name: &str) -> Result<(), Failure> {
        let request = RouterOperation::VanishAccessPoint;
        cx.operate(name, Operation::Router { request })?
            .finished(SERVED)?;
        Ok(())
    }

    /// It is on the air again, as it was, by the operation `name`.
    pub fn comes_back(&self, cx: &mut Cx<'_>, name: &str) -> Result<(), Failure> {
        let request = RouterOperation::StartAccessPoint;
        cx.operate(name, Operation::Router { request })?
            .finished(SERVED)?;
        Ok(())
    }

    /// The router's server answers questions of names there, and a lease from here on names it; or no more.
    pub fn answers_for_names(&self, cx: &mut Cx<'_>, names: Names) -> Result<(), Failure> {
        let (name, serve) = match names {
            Names::Served => ("names-served", true),
            Names::TakenAway => ("names-taken-away", false),
        };
        let request = RouterOperation::StationNames { serve };
        cx.operate(name, Operation::Router { request })?
            .finished(SERVED)?;
        Ok(())
    }

    /// The router drops without a word what it would carry to the station at `address` and from it, and ends that by
    /// itself once `lasts` is over.
    pub fn unreaches(
        &self,
        cx: &mut Cx<'_>,
        address: Ipv4Addr,
        lasts: Duration,
    ) -> Result<(), Failure> {
        let seconds = u16::try_from(lasts.as_secs()).unwrap_or(u16::MAX);
        let request = RouterOperation::StationUnreached { address, seconds };
        cx.operate("station-unreached", Operation::Router { request })?
            .finished(SERVED)?;
        Ok(())
    }

    /// The router has nothing left of [`Self::unreaches`]: it says so behind a look.
    pub fn reaches(&self, cx: &mut Cx<'_>) -> Result<(), Failure> {
        let request = RouterOperation::StationReached;
        cx.operate("station-reached", Operation::Router { request })?
            .finished(SERVED)?;
        Ok(())
    }

    /// What the router says of the link of `station`.
    pub fn link(cx: &mut Cx<'_>, name: &str, station: Eui48) -> Result<StationLink, Failure> {
        let mac = text(station);
        let given = cx
            .operate(
                name,
                Operation::Router {
                    request: RouterOperation::StationLink { mac },
                },
            )?
            .finished(READY)?;
        serde_json::from_value(given.result).map_err(|error| {
            Failure::NotJudged(
                Cause::Stand,
                format!("the router's word of a link: {error}"),
            )
        })
    }

    /// What the router's radio and its program know of `station`.
    pub fn station(cx: &mut Cx<'_>, station: Eui48) -> Result<RouterStation, Failure> {
        let given = cx
            .operate(
                "the-routers-station",
                Operation::Router {
                    request: RouterOperation::Station { mac: text(station) },
                },
            )?
            .finished(READY)?;
        serde_json::from_value(given.result).map_err(|error| {
            Failure::NotJudged(
                Cause::Stand,
                format!("the router's word of a station: {error}"),
            )
        })
    }

    /// The router sends the stations of `rate`'s format by it alone, while the operation runs.
    pub fn holds(cx: &mut Cx<'_>, name: &str, rate: HeldRate) -> Result<Operating, Failure> {
        let request = RouterOperation::HoldRate { rate };
        let holds = cx.operate(name, Operation::Router { request })?;
        holds.ready(READY)?;
        Ok(holds)
    }

    /// The router's radio sends nothing above `dbm`, while the operation runs.
    pub fn limits(cx: &mut Cx<'_>, name: &str, dbm: u8) -> Result<Operating, Failure> {
        let request = RouterOperation::LimitPower { dbm };
        let limits = cx.operate(name, Operation::Router { request })?;
        limits.ready(READY)?;
        Ok(limits)
    }

    /// The router counts its HE PPDUs by who shares them, while the operation runs.
    pub fn counts_shared(cx: &mut Cx<'_>, name: &str) -> Result<Operating, Failure> {
        let request = RouterOperation::CountSharedPpdus;
        let counts = cx.operate(name, Operation::Router { request })?;
        counts.ready(READY)?;
        Ok(counts)
    }

    /// The stand's phone is offered it, a network of WPA3, joins it by itself and has this address. The
    /// phone's answer, which the run keeps, says the network's name.
    pub fn joined_by_the_phone(&self, cx: &mut Cx<'_>) -> Result<Ipv4Addr, Failure> {
        let request = PhoneOperation::Join {
            ssid: self.name.clone(),
            by: PhoneKey::Wpa3(self.passphrase.clone()),
        };
        let given = cx
            .operate("phone-joins", Operation::Phone { request })?
            .finished(TAKES)?;
        serde_json::from_value::<PhoneJoined>(given.result)
            .map_err(|error| error.to_string())
            .and_then(|joined| {
                joined
                    .link
                    .address
                    .ok_or_else(|| "it has no address".to_owned())
            })
            .map_err(|why| Failure::NotJudged(Cause::Stand, format!("the phone's join: {why}")))
    }

    /// The phone has it no longer, as the lease's end would do.
    pub fn forgotten_by_the_phone(&self, cx: &mut Cx<'_>) -> Result<(), Failure> {
        let request = PhoneOperation::Forget {
            ssid: self.name.clone(),
        };
        cx.operate("phone-forgets", Operation::Phone { request })?
            .finished(TAKES)?;
        Ok(())
    }

    /// Every how many seconds the router renews its group key.
    pub fn renews_its_group_key(&self, cx: &mut Cx<'_>) -> Result<Option<u64>, Failure> {
        let given = cx
            .operate(
                "group-rekey",
                Operation::Router {
                    request: RouterOperation::GroupRekeySeconds,
                },
            )?
            .finished(READY)?;
        Ok(given.result.as_u64())
    }

    /// The laptop serves a fresh one of WPA3 whose beacons are protected and whose name is, and renews its keys
    /// every [`PROTECTED_REKEY_SECONDS`], as long as the operation runs.
    pub fn of_the_laptop(cx: &mut Cx<'_>) -> Result<(Self, Operating), Failure> {
        let network = Self::drawn()?;
        let serves = cx.operate(
            "protected-beacons",
            Operation::Laptop {
                request: LaptopOperation::Serve {
                    ssid: network.name.clone(),
                    passphrase: network.passphrase.clone(),
                    channel: CHANNEL,
                    network: LaptopNetwork::Ht {
                        width: RouterChannelWidth::Mhz20,
                        security: RouterSecurity::Wpa3,
                        coexistence: LaptopCoexistence::Ignored,
                        beacons: LaptopBeacons::Protected,
                        name: LaptopName::Protected,
                    },
                },
            },
        )?;
        serves.ready(SERVED)?;
        Ok((network, serves))
    }

    /// One of the laptop's by WPA2, 40 MHz wide, which does with others on its channels as `coexistence` says. It begins
    /// at 40 MHz whoever is there, but where it is to look itself.
    pub fn of_the_laptop_among_others(
        cx: &mut Cx<'_>,
        name: &str,
        coexistence: LaptopCoexistence,
    ) -> Result<(Self, Operating), Failure> {
        let network = Self::drawn()?;
        let serves = cx.operate(
            name,
            Operation::Laptop {
                request: LaptopOperation::Serve {
                    ssid: network.name.clone(),
                    passphrase: network.passphrase.clone(),
                    channel: CHANNEL,
                    network: LaptopNetwork::Ht {
                        width: RouterChannelWidth::Mhz40Below,
                        security: RouterSecurity::Wpa2(ManagementProtection::Offered),
                        coexistence,
                        beacons: LaptopBeacons::Open,
                        name: LaptopName::Unsaid,
                    },
                },
            },
        )?;
        serves.ready(SERVED)?;
        Ok((network, serves))
    }

    fn drawn() -> Result<Self, Failure> {
        Ok(Self {
            name: format!("oer-station-{}", random(4)?),
            passphrase: random(16)?,
            another: random(16)?,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn passphrase(&self) -> &str {
        &self.passphrase
    }

    /// A passphrase that is not the network's.
    pub fn another(&self) -> &str {
        &self.another
    }
}

/// A capture that is no whole one.
fn cut(error: oer_hil_host_air::Refusal) -> Failure {
    Failure::NotJudged(Cause::Evidence, format!("the capture: {error}"))
}

/// The laptop, or the router beside the laptop's network, listening on the network's channel.
pub struct Listens(Operating);

impl Listens {
    pub fn begins(cx: &mut Cx<'_>) -> Result<Self, Failure> {
        Self::to_a_joining(cx, "air.pcap")
    }

    /// The laptop, keeping whole requests, in the file `name`.
    pub fn to_a_joining(cx: &mut Cx<'_>, name: &str) -> Result<Self, Failure> {
        let listening = cx.operate(
            name,
            Operation::Laptop {
                request: LaptopOperation::Listen {
                    channel: CHANNEL,
                    width: CaptureWidth::Ht20,
                    octets: WHOLE_REQUEST,
                },
            },
        )?;
        listening.ready(READY)?;
        Ok(Self(listening))
    }

    /// The laptop at 40 MHz, keeping each frame whole but for a long one of data, in the file `name`.
    pub fn whole_by_the_laptop(cx: &mut Cx<'_>, name: &str) -> Result<Self, Failure> {
        let listening = cx.operate(
            name,
            Operation::Laptop {
                request: LaptopOperation::Listen {
                    channel: CHANNEL,
                    width: CaptureWidth::Ht40Below,
                    octets: WHOLE_REQUEST,
                },
            },
        )?;
        listening.ready(READY)?;
        Ok(Self(listening))
    }

    /// The laptop, keeping the headers of each frame alone, in the file `name`.
    pub fn to_headers(cx: &mut Cx<'_>, name: &str) -> Result<Self, Failure> {
        let listening = cx.operate(
            name,
            Operation::Laptop {
                request: LaptopOperation::Listen {
                    channel: CHANNEL,
                    width: CaptureWidth::Ht20,
                    octets: CAPTURE_OCTETS,
                },
            },
        )?;
        listening.ready(READY)?;
        Ok(Self(listening))
    }

    /// The observer beside the serving router, keeping the headers of each frame alone, in the file `name`.
    pub fn by_the_observer(
        cx: &mut Cx<'_>,
        name: &str,
        width: CaptureWidth,
    ) -> Result<Self, Failure> {
        Self::kept_by_the_observer(cx, name, (width, CAPTURE_OCTETS))
    }

    fn kept_by_the_observer(
        cx: &mut Cx<'_>,
        name: &str,
        (width, octets): (CaptureWidth, u16),
    ) -> Result<Self, Failure> {
        let listening = cx.operate(
            name,
            Operation::Observe {
                channel: CHANNEL,
                width,
                octets,
            },
        )?;
        listening.ready(READY)?;
        Ok(Self(listening))
    }

    /// The same with each frame whole, but for a long one of data.
    pub fn whole_by_the_observer(
        cx: &mut Cx<'_>,
        name: &str,
        width: CaptureWidth,
    ) -> Result<Self, Failure> {
        Self::kept_by_the_observer(cx, name, (width, WHOLE_REQUEST))
    }

    /// It ends: what the beacons of a set say of each of `networks`, in their order.
    pub fn ends_with_told(self, networks: [&Network; 2]) -> Result<[Option<Told>; 2], Failure> {
        let octets = self.octets()?;
        let [first, second] = networks.map(|network| told(&octets, network.name.as_bytes()));
        Ok([first.map_err(cut)?, second.map_err(cut)?])
    }

    /// It ends: how the network widened under the link of `station`, by a capture whose beacons are whole.
    pub fn ends_with_widening(self, station: Eui48) -> Result<Widening, Failure> {
        Widening::of(&self.octets()?, station).map_err(cut)
    }

    /// It ends: each frame of `station` and to it.
    pub fn ends_with_frames(self, station: Eui48) -> Result<Vec<Heard>, Failure> {
        between(&self.octets()?, station).map_err(cut)
    }

    /// It ends: what `station` did for the networks that overlap its own.
    pub fn ends_with_overlap(self, station: Eui48) -> Result<Overlap, Failure> {
        Overlap::of(&self.octets()?, station).map_err(cut)
    }

    /// It ends: the rates of the frames of `way`.
    pub fn ends_with_rates(self, way: Way) -> Result<Rates, Failure> {
        Rates::of(&self.octets()?, way).map_err(cut)
    }

    /// It ends: at what level and by which rates it heard the data frames to `station`, and at what level the frames of
    /// `station` itself, by their kind and rate.
    pub fn ends_with_levels(
        self,
        station: Eui48,
    ) -> Result<(Levels, BTreeMap<String, Sent>), Failure> {
        let octets = self.octets()?;
        let to = levels(&octets, station).map_err(cut)?;
        Ok((to, sent_by(&octets, station).map_err(cut)?))
    }

    /// The data frames to each of `stations`, in their order.
    pub fn ends_with_levels_of(self, stations: &[Eui48]) -> Result<Vec<Levels>, Failure> {
        let octets = self.octets()?;
        stations
            .iter()
            .map(|station| levels(&octets, *station).map_err(cut))
            .collect()
    }

    fn octets(self) -> Result<Vec<u8>, Failure> {
        let given = self.0.end(END)?;
        std::fs::read(&given.file).map_err(|error| {
            Failure::NotJudged(Cause::Stand, format!("{}: {error}", given.file.display()))
        })
    }

    /// The router, whose own network is off the air from here on, for its radio listens where it has none.
    pub fn by_the_router(cx: &mut Cx<'_>) -> Result<Self, Failure> {
        off_the_air(cx)?;
        let listening = cx.operate(
            "air.pcap",
            Operation::Router {
                request: RouterOperation::MonitorCapture {
                    channel: CHANNEL,
                    width: CaptureWidth::Ht20,
                    octets: WHOLE_REQUEST,
                },
            },
        )?;
        listening.ready(READY)?;
        Ok(Self(listening))
    }

    /// The router at 40 MHz, its own network off, keeping each frame whole but for a long one of data, in the file `name`.
    pub fn whole_by_the_router(cx: &mut Cx<'_>, name: &str) -> Result<Self, Failure> {
        Self::kept_by_the_router(cx, name, (CaptureWidth::Ht40Below, WHOLE_REQUEST))
    }

    /// The router, its own network off, keeping the headers of each frame alone, in the file `name`.
    pub fn to_headers_by_the_router(
        cx: &mut Cx<'_>,
        name: &str,
        width: CaptureWidth,
    ) -> Result<Self, Failure> {
        Self::kept_by_the_router(cx, name, (width, CAPTURE_OCTETS))
    }

    fn kept_by_the_router(
        cx: &mut Cx<'_>,
        name: &str,
        (width, octets): (CaptureWidth, u16),
    ) -> Result<Self, Failure> {
        let listening = cx.operate(
            name,
            Operation::Router {
                request: RouterOperation::MonitorCapture {
                    channel: CHANNEL,
                    width,
                    octets,
                },
            },
        )?;
        listening.ready(READY)?;
        Ok(Self(listening))
    }

    /// It ends: the rates of the frames to `station`, and of its own.
    pub fn ends_with_both_ways(self, station: Eui48) -> Result<[Rates; 2], Failure> {
        let octets = self.octets()?;
        let of = |way| Rates::of(&octets, way).map_err(cut);
        Ok([of(Way::To(station))?, of(Way::From(station))?])
    }

    /// It ends: the BlockAcks of `station` by the TID, and the rates of the frames to it.
    pub fn ends_with_block_acks(
        self,
        station: Eui48,
    ) -> Result<(BTreeMap<u8, u64>, Rates), Failure> {
        let octets = self.octets()?;
        let to_it = Rates::of(&octets, Way::To(station)).map_err(cut)?;
        Ok((block_acks(&octets, station).map_err(cut)?, to_it))
    }

    /// It ends: the rates of the frames to each of `stations`.
    pub fn ends_with_rates_to(self, stations: &[Eui48]) -> Result<Vec<Rates>, Failure> {
        let octets = self.octets()?;
        stations
            .iter()
            .map(|station| Rates::of(&octets, Way::To(*station)).map_err(cut))
            .collect()
    }

    /// It ends: what it heard of the joinings of `station`.
    pub fn ends(self, station: Eui48) -> Result<Joining, Failure> {
        joining(&self.octets()?, station)
            .map_err(|error| Failure::NotJudged(Cause::Evidence, format!("the capture: {error}")))
    }
}

/// The router's network leaves the air.
fn off_the_air(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let request = RouterOperation::StopAccessPoint;
    cx.operate("router-off", Operation::Router { request })?
        .finished(SERVED)?;
    Ok(())
}

/// An address as the router's tools write it.
pub fn text(station: Eui48) -> String {
    station
        .octets()
        .map(|octet| format!("{octet:02x}"))
        .join(":")
}

/// `octets` of the host's random source, as hexadecimal digits.
fn random(octets: usize) -> Result<String, Failure> {
    let mut drawn = vec![0; octets];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(&mut drawn))
        .map_err(|error| {
            Failure::NotJudged(Cause::Stand, format!("the host's random source: {error}"))
        })?;
    Ok(drawn.iter().map(|octet| format!("{octet:02x}")).collect())
}

/// The address from which this host reaches the router's stations.
fn this_host() -> Result<Ipv4Addr, Failure> {
    let of = || -> std::io::Result<SocketAddr> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        // A socket for datagrams sends nothing as it is connected.
        socket.connect((ROUTER_OF_STATIONS, 9))?;
        socket.local_addr()
    };
    match of() {
        Ok(SocketAddr::V4(own)) => Ok(*own.ip()),
        Ok(SocketAddr::V6(_)) => Err(Failure::NotJudged(
            Cause::Stand,
            "no IPv4 way to the router".to_owned(),
        )),
        Err(error) => Err(Failure::NotJudged(
            Cause::Stand,
            format!("the way to the router: {error}"),
        )),
    }
}

/// The router's own address in its station network (`lab/router/README.md`).
const ROUTER_OF_STATIONS: Ipv4Addr = Ipv4Addr::new(10, 231, 0, 1);
