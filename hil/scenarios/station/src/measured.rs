//! How fast the link is, at 20 and at 40 MHz: datagrams of this host's by the router, each way for ten seconds, and
//! beside each figure how busy the channel was.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, UdpSocket};
use std::time::Duration;

use oer_hil_host_air::{self as air, Rates};
use oer_hil_host_echo::link::{
    BEHIND, Beside as _, Goes, LASTS, OCTETS, difference, from_the_device, io, mbit, moved, moves,
    own_chains, paced, socket_to, speed, spread, streams, to_the_device, told,
};
use oer_hil_host_harness::{Cause, Cx, Failure, check};
use oer_hil_services_link::{Counts, MoveDatagrams, StreamWay, Way};
use oer_hil_services_station::{LinkStands, Security};
use oer_lab_records::router::{CaptureWidth, RouterChannelWidth, RouterSecurity};
use oer_lab_records::station_link::{Bitrate, StationLink};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::phy::{HtRate, PhyRate, PpduBandwidth};
use serde_json::json;

use crate::beside::{Beside, Ear};
use crate::network::{Listens, Network};
use crate::station::{DUT, joins, leases, names, stands};
use crate::{LINK, leaves, none_lost};
use oer_hil_host_echo::traffic::{self, ECHOES};

/// How long the channel is looked at before anything goes.
const QUIET: Duration = Duration::from_secs(3);

/// A network, by its width.
#[derive(Clone, Copy, Debug)]
pub enum Wide {
    Mhz20,
    Mhz40,
}

impl Wide {
    pub const fn width(self) -> RouterChannelWidth {
        match self {
            Self::Mhz20 => RouterChannelWidth::Mhz20,
            Self::Mhz40 => RouterChannelWidth::Mhz40Below,
        }
    }

    const fn mhz(self) -> u32 {
        match self {
            Self::Mhz20 => 20,
            Self::Mhz40 => 40,
        }
    }

    const fn bandwidth(self) -> PpduBandwidth {
        match self {
            Self::Mhz20 => PpduBandwidth::Mhz20,
            Self::Mhz40 => PpduBandwidth::Mhz40,
        }
    }

    pub const fn capture(self) -> CaptureWidth {
        match self {
            Self::Mhz20 => CaptureWidth::Ht20,
            Self::Mhz40 => CaptureWidth::Ht40Below,
        }
    }

    /// What this host offers, in bits a second: a little more than the link carries at MCS 7.
    pub const fn offered(self) -> u64 {
        match self {
            Self::Mhz20 => 75_000_000,
            Self::Mhz40 => 135_000_000,
        }
    }
}

pub fn ht20_sends(cx: &mut Cx<'_>) -> Result<(), Failure> {
    sends(cx, Wide::Mhz20)
}

pub fn ht20_receives(cx: &mut Cx<'_>) -> Result<(), Failure> {
    receives(cx, Wide::Mhz20)
}

pub fn ht40_sends(cx: &mut Cx<'_>) -> Result<(), Failure> {
    sends(cx, Wide::Mhz40)
}

pub fn ht40_receives(cx: &mut Cx<'_>) -> Result<(), Failure> {
    receives(cx, Wide::Mhz40)
}

/// The same for an image without a gate: what its hart does not take is not acknowledged, so the router lowers its
/// rate, and the last frame says nothing of the link.
pub fn ht40_receives_told(cx: &mut Cx<'_>) -> Result<(), Failure> {
    received(cx, Wide::Mhz40).map(drop)
}

/// Bits a second that every image carries, the least of them too.
const LIGHT: u64 = 10_000_000;

/// Below what the image carries no frame that the MAC acknowledged is lost, whatever its memory is.
pub fn ht20_light(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let joined = Joined::to(cx, Wide::Mhz20)?;
    let taken = to_the_device(cx, &joined.socket, (LIGHT, OCTETS), &mut ())?;
    let behind = Network::link(cx, "received-ends", joined.own)?;
    cx.measure("received", taken.told);
    cx.measure("channel-meanwhile", channel(&joined.quiet, &behind));
    cx.measure("the-routers-chains", radio(&joined.quiet, &behind));
    leaves(cx)?;
    none_lost(&told_of(taken.refused)?)
}

/// What the socket holds ready to send leaves blocks for what comes.
pub fn ht20_both_ways(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (both, _) = both_ways_in(cx, Wide::Mhz20, (LIGHT, None))?;
    none_lost(&told_of(both.refused)?)?;
    check(
        both.missing <= both.went / 100,
        format!(
            "{} of {} datagrams did not come to the device that was sending",
            both.missing, both.went
        ),
    )
}

/// 40 Mbit/s each way: at the least 35 each, and 72 together.
pub fn ht40_both_ways(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let both = ht40_both_ways_told_of(cx)?;
    check(
        both.to_it >= 35.0 && both.from_it >= 35.0 && both.to_it + both.from_it >= 72.0,
        format!(
            "{} Mbit/s to the device and {} from it",
            both.to_it, both.from_it
        ),
    )
}

/// The same for an image without a gate.
pub fn ht40_both_ways_told(cx: &mut Cx<'_>) -> Result<(), Failure> {
    ht40_both_ways_told_of(cx).map(drop)
}

fn ht40_both_ways_told_of(cx: &mut Cx<'_>) -> Result<Both, Failure> {
    let (both, _) = both_ways_in(cx, Wide::Mhz40, (40_000_000, Some(40_000)))?;
    Ok(both)
}

/// 65 Mbit/s each way, which the air carries nearly: 95 of a hundred echoes are back within 50 ms.
pub fn ht40_both_ways_65(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (_, echoes) = both_ways_in(cx, Wide::Mhz40, NEARLY_FULL)?;
    back_within(&echoes, Duration::from_millis(50))
}

/// The same for an image without a gate.
pub fn ht40_both_ways_65_told(cx: &mut Cx<'_>) -> Result<(), Failure> {
    both_ways_in(cx, Wide::Mhz40, NEARLY_FULL).map(drop)
}

/// More each way than the air carries: neither stands still, none that was acknowledged is lost, and 95 of a hundred
/// echoes are back within 150 ms, for they wait in the router's queue too.
pub fn ht40_both_ways_full(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (both, echoes) = both_ways_in(cx, Wide::Mhz40, FULL)?;
    check(
        both.to_it >= 10.0 && both.from_it >= 10.0,
        format!(
            "{} Mbit/s to the device and {} from it",
            both.to_it, both.from_it
        ),
    )?;
    none_lost(&told_of(both.refused)?)?;
    back_within(&echoes, Duration::from_millis(150))
}

/// The same for an image without a gate.
pub fn ht40_both_ways_full_told(cx: &mut Cx<'_>) -> Result<(), Failure> {
    both_ways_in(cx, Wide::Mhz40, FULL).map(drop)
}

/// 95 of a hundred `echoes` took no longer than `most`. One that never came has ended the case before.
fn back_within(echoes: &[u64], most: Duration) -> Result<(), Failure> {
    let soon = echoes
        .iter()
        .filter(|us| Duration::from_micros(**us) <= most)
        .count();
    check(
        soon >= ECHOES / 100 * 95,
        format!("{soon} of {ECHOES} echoes came back within {most:?}"),
    )
}

/// This host and the device offer 65 Mbit/s each.
const NEARLY_FULL: (u64, Option<u32>) = (65_000_000, Some(65_000));
/// This host offers 100 Mbit/s, and the device all that it can.
const FULL: (u64, Option<u32>) = (100_000_000, None);

/// Datagrams both ways and lone echoes beside them, in a network as `wide`.
fn both_ways_in(
    cx: &mut Cx<'_>,
    wide: Wide,
    (offered, device): (u64, Option<u32>),
) -> Result<(Both, Vec<u64>), Failure> {
    let joined = Joined::to(cx, wide)?;
    let echoes = traffic::Echoes::begin(joined.address)?;
    let chains = own_chains(cx)?;
    let both = both_ways(cx, &joined.socket, (offered, device), &mut ())?;
    let now = own_chains(cx)?;
    let echoes = echoes.ended()?;
    let behind = Network::link(cx, "both-end", joined.own)?;
    cx.measure("both-ways", both.told.clone());
    cx.measure("echoes", spread(&echoes));
    let sent = difference(&chains, &now);
    let untold = in_no_count(both.missing_from_it, &sent);
    cx.measure("its-chains", json!(sent));
    cx.measure("in-no-count", json!(untold));
    cx.measure("refused", json!(format!("{:?}", both.refused)));
    cx.measure("channel-meanwhile", channel(&joined.quiet, &behind));
    cx.measure("the-routers-chains", radio(&joined.quiet, &behind));
    leaves(cx)?;
    // Whatever the air did, the radio knows what became of each.
    check(
        untold == 0,
        format!(
            "{untold} datagrams of the device's did not come, and no count of its radio has them"
        ),
    )?;
    Ok((both, echoes))
}

/// A stream of 30 Mbit/s that the device sends back as it comes: 25 at the least, each way.
pub fn ht40_stream_both_ways(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let back = ht40_stream_told_of(cx)?;
    check(
        back >= 25.0,
        format!("the stream came back at {back} Mbit/s"),
    )
}

/// The same for an image without a gate.
pub fn ht40_stream_both_ways_told(cx: &mut Cx<'_>) -> Result<(), Failure> {
    ht40_stream_told_of(cx).map(drop)
}

fn ht40_stream_told_of(cx: &mut Cx<'_>) -> Result<f64, Failure> {
    let joined = Joined::to(cx, Wide::Mhz40)?;
    let address = joined.address;
    let stream = std::thread::spawn(move || traffic::paced_stream(address, 30_000_000, NINE));
    let chains = own_chains(cx)?;
    // Beside a few datagrams, whose count has the harts' time and what the radio refused.
    let beside = to_the_device(cx, &joined.socket, (1_000_000, OCTETS), &mut ())?;
    let (there, back) = stream
        .join()
        .map_err(|_| Failure::Defect("the stream of this host ended".to_owned()))??;
    let behind = Network::link(cx, "stream-ends", joined.own)?;
    let now = own_chains(cx)?;
    cx.measure("its-chains", json!(difference(&chains, &now)));
    let us = NINE.as_micros();
    let back = mbit(back, us).unwrap_or(0.0);
    cx.measure(
        "stream",
        json!({ "mbit_per_s_there": mbit(there, us), "mbit_per_s_back": back }),
    );
    cx.measure("beside", beside.told);
    cx.measure("channel-meanwhile", channel(&joined.quiet, &behind));
    cx.measure("the-routers-chains", radio(&joined.quiet, &behind));
    leaves(cx)?;
    Ok(back)
}

/// A stream that the device gives for ten seconds, as fast as it goes. Told, and judged by nothing but its wholeness.
pub fn ht40_stream_sends(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let ms = u32::try_from(LASTS.as_millis()).unwrap_or(u32::MAX);
    one_way(cx, StreamWay::ToTheHost { ms }, |address| {
        traffic::read_stream(address)
    })
}

/// One that this host gives for as long.
pub fn ht40_stream_receives(cx: &mut Cx<'_>) -> Result<(), Failure> {
    one_way(cx, StreamWay::FromTheHost, |address| {
        traffic::write_stream(address, LASTS)
    })
}

fn one_way(
    cx: &mut Cx<'_>,
    way: StreamWay,
    host: impl FnOnce(Ipv4Addr) -> Result<(u64, Duration), Failure>,
) -> Result<(), Failure> {
    let joined = Joined::to(cx, Wide::Mhz40)?;
    let chains = own_chains(cx)?;
    let streamed = streams(cx, joined.address, way, host)?;
    let behind = Network::link(cx, "stream-ends", joined.own)?;
    let now = own_chains(cx)?;
    cx.measure("stream", streamed.told);
    cx.measure("its-chains", json!(difference(&chains, &now)));
    cx.measure("channel-meanwhile", channel(&joined.quiet, &behind));
    cx.measure("the-routers-chains", radio(&joined.quiet, &behind));
    leaves(cx)?;
    streamed.whole
}

/// EF; CS6 where the router takes it for video.
const VOICE: u8 = 46;

fn voice_beside(cx: &mut Cx<'_>, offered: (u64, u16)) -> Result<(), Failure> {
    let joined = Joined::to(cx, Wide::Mhz40)?;
    let mut voice = oer_hil_host_echo::link::Voice {
        address: joined.address,
        dscp: VOICE,
        sent: 0,
    };
    let taken = to_the_device(cx, &joined.socket, offered, &mut voice)?;
    let behind = Network::link(cx, "received-ends", joined.own)?;
    cx.measure("voice-sent", json!(voice.sent));
    cx.measure("received", taken.told);
    cx.measure("channel-meanwhile", channel(&joined.quiet, &behind));
    cx.measure("the-routers-chains", radio(&joined.quiet, &behind));
    leaves(cx)
}

pub fn voice_receives(cx: &mut Cx<'_>) -> Result<(), Failure> {
    voice_beside(cx, (Wide::Mhz40.offered(), OCTETS))
}

pub fn voice_short(cx: &mut Cx<'_>) -> Result<(), Failure> {
    voice_beside(cx, (50_000_000, 64))
}

pub fn voice_both(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let joined = Joined::to(cx, Wide::Mhz40)?;
    let mut voice = oer_hil_host_echo::link::Voice {
        address: joined.address,
        dscp: VOICE,
        sent: 0,
    };
    let _before = oer_hil_host_echo::link::mac_counts(cx)?;
    let both = both_ways(cx, &joined.socket, FULL, &mut voice)?;
    let mac = oer_hil_host_echo::link::mac_counts(cx)?;
    cx.measure("waits", oer_hil_host_echo::link::waits(&mac.waits));
    let behind = Network::link(cx, "both-end", joined.own)?;
    cx.measure("voice-sent", json!(voice.sent));
    cx.measure("both-ways", both.told);
    cx.measure("refused", json!(format!("{:?}", both.refused)));
    cx.measure("channel-meanwhile", channel(&joined.quiet, &behind));
    leaves(cx)
}

/// Datagrams of 64 octets, as fast as this host and the router send them.
pub fn ht40_short(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let joined = Joined::to(cx, Wide::Mhz40)?;
    // 98 000 a second.
    let taken = to_the_device(cx, &joined.socket, (50_000_000, 64), &mut ())?;
    let behind = Network::link(cx, "received-ends", joined.own)?;
    cx.measure("received", taken.told);
    cx.measure("channel-meanwhile", channel(&joined.quiet, &behind));
    cx.measure("the-routers-chains", radio(&joined.quiet, &behind));
    leaves(cx)
}

/// The three ways of a case beside others.
#[derive(Clone, Copy)]
pub enum Ways {
    Sends,
    Receives,
    Both,
}

/// The station at 40 MHz goes `ways` for ten seconds beside a pair that `begins`, with lone echoes, and an ear that hears
/// how often the router answered it. Everything is told, and nothing judged but that the frames went.
pub fn beside_a_pair(
    cx: &mut Cx<'_>,
    ways: Ways,
    begins: impl FnOnce(&mut Cx<'_>) -> Result<Beside, Failure>,
) -> Result<(), Failure> {
    let joined = Joined::to(cx, Wide::Mhz40)?;
    let mut beside = begins(cx)?;
    // What the pair takes of the channel by itself.
    let alone = Network::link(cx, "pair-begins", joined.own)?;
    beside.while_it_goes(cx, || std::thread::sleep(QUIET))?;
    let quiet = Network::link(cx, "pair-alone", joined.own)?;
    cx.measure("channel-of-the-pair", channel(&alone, &quiet));
    cx.measure("the-pair-alone", beside.told());
    let ear = Ear::begins(cx)?;
    let echoes = traffic::Echoes::begin(joined.address)?;
    let chains = own_chains(cx)?;
    let mut missing = 0;
    match ways {
        Ways::Sends => {
            let (sent, moved) = from_the_device(cx, &joined.socket, Goes::One, &mut beside)?;
            cx.measure("sent", sent);
            cx.measure("refused", json!(format!("{:?}", moved.refused)));
        }
        Ways::Receives => {
            let offered = (Wide::Mhz40.offered(), OCTETS);
            let taken = to_the_device(cx, &joined.socket, offered, &mut beside)?;
            cx.measure("received", taken.told);
        }
        Ways::Both => {
            let both = both_ways(cx, &joined.socket, FULL, &mut beside)?;
            missing = both.missing_from_it;
            cx.measure("both-ways", both.told);
            cx.measure("refused", json!(format!("{:?}", both.refused)));
        }
    }
    let now = own_chains(cx)?;
    let echoes = echoes.ended();
    let behind = Network::link(cx, "case-ends", joined.own)?;
    let answers = ear.ends(joined.own)?;
    cx.measure("the-pair-meanwhile", beside.told());
    let sent = difference(&chains, &now);
    cx.measure("in-no-count", json!(in_no_count(missing, &sent)));
    cx.measure("its-chains", json!(sent));
    cx.measure("answers-that-the-ear-heard", json!(answers));
    match echoes {
        Ok(echoes) => cx.measure("echoes", spread(&echoes)),
        // One that took more than the connection's patience is told, for the rest of the case stands.
        Err(late) => cx.measure("echoes", json!(format!("{late:?}"))),
    }
    cx.measure("channel-meanwhile", channel(&quiet, &behind));
    cx.measure("the-routers-chains", radio(&quiet, &behind));
    cx.measure("rate-from-the-station", json!(behind.rx_bitrate));
    cx.measure("rate-to-the-station", json!(behind.tx_bitrate));
    leaves(cx)
}

fn told_of(refused: Option<Counts>) -> Result<Counts, Failure> {
    refused.ok_or_else(|| Failure::Fail("the device told nothing of what it refused".to_owned()))
}

/// A station with an address in a network, and how the router's link to it stood behind a quiet time.
pub struct Joined {
    pub own: Eui48,
    pub address: Ipv4Addr,
    pub socket: UdpSocket,
    quiet: StationLink,
}

impl Joined {
    fn to(cx: &mut Cx<'_>, wide: Wide) -> Result<Self, Failure> {
        let network = Network::wide(cx, RouterSecurity::Wpa3, wide.width())?;
        names(cx, &network, Security::Wpa3, network.passphrase())?;
        joins(cx, LINK)?;
        let address = leases(cx, LINK)?;
        Self::at(cx, "", address, wide.mhz())
    }

    /// The device, joined with `address`, `mhz` wide. `turn` begins the names of what is asked of the router.
    pub fn at(cx: &mut Cx<'_>, turn: &str, address: Ipv4Addr, mhz: u32) -> Result<Self, Failure> {
        let own = Eui48::new(stands(cx)?.own);
        Self::of(cx, turn, own, address, mhz)
    }

    /// The station `own`, whoever that is.
    pub fn of(
        cx: &mut Cx<'_>,
        turn: &str,
        own: Eui48,
        address: Ipv4Addr,
        mhz: u32,
    ) -> Result<Self, Failure> {
        let before = Network::link(cx, &format!("{turn}quiet-begins"), own)?;
        std::thread::sleep(QUIET);
        let quiet = Network::link(cx, &format!("{turn}quiet-ends"), own)?;
        cx.measure(format!("{turn}channel-before"), channel(&before, &quiet));
        check(
            quiet.width_mhz == Some(mhz),
            format!("the router's channel has {:?} MHz", quiet.width_mhz),
        )?;
        Ok(Self {
            own,
            address,
            socket: socket_to(address)?,
            quiet,
        })
    }
}

fn sends(cx: &mut Cx<'_>, wide: Wide) -> Result<(), Failure> {
    let joined = Joined::to(cx, wide)?;
    let chains = own_chains(cx)?;
    let ear = Listens::by_the_observer(cx, "sent.pcap", wide.capture())?;
    let (sent, _) = from_the_device(cx, &joined.socket, Goes::One, &mut ())?;
    // The ear ends behind the router's word, so that it has the frame that is the last to that.
    let behind = Network::link(cx, "sent-ends", joined.own)?;
    let heard = ear.ends_with_rates(air::Way::From(joined.own))?;
    let now = own_chains(cx)?;
    cx.measure("sent", sent);
    cx.measure("channel-meanwhile", channel(&joined.quiet, &behind));
    cx.measure("its-chains", json!(difference(&chains, &now)));
    cx.measure("the-router-meanwhile", radio(&joined.quiet, &behind));
    cx.measure("last-rate-from-the-station", json!(behind.rx_bitrate));
    cx.measure("rates-from-the-station", json!(heard.told()));
    leaves(cx)?;
    // The guard interval of what it sends is the station's choice.
    fastest(&heard, wide, HtRate::short_gi)
}

/// Of so many datagrams of a way, those that did not come; and the rate of its last frame.
pub struct Went {
    pub datagrams: u64,
    pub missing: u64,
    /// Megabits a second of texts.
    pub mbit_per_s: f64,
    pub rate: Option<Bitrate>,
}

/// Datagrams to the device for ten seconds, more than any rate of 20 MHz and one stream carries, and all that the router
/// tells of them. `row` names it among the case's others.
pub fn flooded(cx: &mut Cx<'_>, joined: &Joined, row: &str) -> Result<serde_json::Value, Failure> {
    let router = RouterBeside::begins(cx, joined.own, row)?;
    let taken = to_the_device(cx, &joined.socket, (FLOOD, OCTETS), &mut ())?;
    let told = json!({
        "mbit_per_s": speed(&taken.told),
        "hart_busy_permille": taken.told.pointer("/device/network_hart_busy_permille"),
        "refused": taken.refused.map(|refused| format!("{refused:?}")),
    });
    router.ends(cx, taken.of.saturating_sub(taken.missing), told)
}

/// What the router does of the datagrams to a station while a row of them goes.
pub struct RouterBeside {
    station: Eui48,
    row: String,
    before: StationLink,
}

impl RouterBeside {
    pub fn begins(cx: &mut Cx<'_>, station: Eui48, row: &str) -> Result<Self, Failure> {
        Ok(Self {
            station,
            row: row.to_owned(),
            before: Network::link(cx, &format!("{row}-begins"), station)?,
        })
    }

    /// The row is over, in which `came` datagrams came: what the station `told` of it, and the router beside.
    pub fn ends(
        self,
        cx: &mut Cx<'_>,
        came: u64,
        mut told: serde_json::Value,
    ) -> Result<serde_json::Value, Failure> {
        let Self {
            station,
            row,
            before,
        } = self;
        let behind = Network::link(cx, &format!("{row}-ends"), station)?;
        let again = behind.tx_retries.saturating_sub(before.tx_retries);
        let router = json!({
            "came": came,
            "sent_again": again,
            "sent_again_permille": again.saturating_mul(1_000).checked_div(came),
            "the_router_hears_dbm": behind.signal_avg_dbm,
            "last_rate": behind.tx_bitrate.as_ref().map(|rate| &rate.text),
            "the_router": radio(&before, &behind),
            "channel": channel(&before, &behind),
        });
        if let (Some(told), serde_json::Value::Object(router)) = (told.as_object_mut(), router) {
            told.extend(router);
        }
        Ok(told)
    }
}

/// In bits a second. HE-MCS 9 is 114.7 million of frames.
pub const FLOOD: u64 = 120_000_000;

/// Datagrams each way for ten seconds, one way after the other: the device's, and then this host's, both as fast as
/// 20 MHz carry them.
pub fn one_after_the_other(cx: &mut Cx<'_>, joined: &Joined) -> Result<[Went; 2], Failure> {
    let chains = own_chains(cx)?;
    let (told, moved) = from_the_device(cx, &joined.socket, Goes::One, &mut ())?;
    let between = Network::link(cx, "sent-ends", joined.own)?;
    let now = own_chains(cx)?;
    let missing = told.get("missing").and_then(serde_json::Value::as_u64);
    let sent = Went {
        datagrams: moved.datagrams.into(),
        missing: missing.ok_or_else(|| {
            Failure::NotJudged(Cause::Evidence, "what did not come was not told".to_owned())
        })?,
        mbit_per_s: speed(&told),
        rate: between.rx_bitrate.clone(),
    };
    cx.measure("sent", told);
    cx.measure("its-chains", json!(difference(&chains, &now)));
    cx.measure("channel-as-it-sent", channel(&joined.quiet, &between));
    cx.measure("the-router-as-it-sent", radio(&joined.quiet, &between));
    let offered = (Wide::Mhz20.offered(), OCTETS);
    let taken = to_the_device(cx, &joined.socket, offered, &mut ())?;
    let behind = Network::link(cx, "received-ends", joined.own)?;
    let mbit_per_s = speed(&taken.told);
    cx.measure("received", taken.told);
    cx.measure("channel-as-it-received", channel(&between, &behind));
    cx.measure("the-router-as-it-received", radio(&between, &behind));
    let received = Went {
        datagrams: taken.of,
        missing: taken.missing,
        mbit_per_s,
        rate: behind.tx_bitrate,
    };
    cx.measure("rates", json!([&sent.rate, &received.rate]));
    Ok([sent, received])
}

fn receives(cx: &mut Cx<'_>, wide: Wide) -> Result<(), Failure> {
    let heard = received(cx, wide)?;
    // The guard interval is the router's choice: it sends the long one to other stations too, whatever they receive.
    fastest(&heard, wide, |_| true)
}

/// The host's datagrams in a network as `wide`: the rates of the router's frames.
fn received(cx: &mut Cx<'_>, wide: Wide) -> Result<Rates, Failure> {
    let joined = Joined::to(cx, wide)?;
    let ear = Listens::by_the_observer(cx, "received.pcap", wide.capture())?;
    let taken = to_the_device(cx, &joined.socket, (wide.offered(), OCTETS), &mut ())?;
    let behind = Network::link(cx, "received-ends", joined.own)?;
    let heard = ear.ends_with_rates(air::Way::To(joined.own))?;
    cx.measure("received", taken.told);
    cx.measure("channel-meanwhile", channel(&joined.quiet, &behind));
    cx.measure("the-routers-chains", radio(&joined.quiet, &behind));
    cx.measure("last-rate-to-the-station", json!(behind.tx_bitrate));
    cx.measure("rates-to-the-station", json!(heard.told()));
    leaves(cx)?;
    Ok(heard)
}

/// So many of the frames of ten seconds say which rate most went at.
const ENOUGH: u64 = 1_000;

/// Most of the frames with data went at MCS 7, as wide as the network and with a guard interval of which `guard` says that it
/// is right, by the ear. Any one frame may go at another rate and says nothing
/// of the way.
fn fastest(heard: &Rates, wide: Wide, guard: impl Fn(HtRate) -> bool) -> Result<(), Failure> {
    if heard.data() < ENOUGH {
        return Err(Failure::NotJudged(
            Cause::Evidence,
            format!("the ear heard {} frames with data", heard.data()),
        ));
    }
    let is = |rate| {
        matches!(rate, PhyRate::Ht(rate)
            if (rate.mcs().index(), rate.bandwidth()) == (7, wide.bandwidth()) && guard(rate))
    };
    check(
        heard.most(is),
        format!("the frames went so: {:?}", heard.told()),
    )
}

/// How long this host sends beside the device's ten seconds, so that the last lies within.
pub const NINE: Duration = Duration::from_secs(9);

/// What went both ways at once.
struct Both {
    told: serde_json::Value,
    refused: Option<Counts>,
    /// This host's datagrams, and those that did not come.
    went: u32,
    missing: u32,
    /// The device's that did not come.
    missing_from_it: u64,
    /// Megabits a second of texts, to the device and from it.
    to_it: f64,
    from_it: f64,
}

/// The device sends for ten seconds, `device` thousands of bits a second or as fast as it goes, and this host counts,
/// which sends it `offered` bits a second for nine of them meanwhile.
fn both_ways(
    cx: &mut Cx<'_>,
    socket: &UdpSocket,
    (offered, device): (u64, Option<u32>),
    beside: &mut impl oer_hil_host_echo::link::Beside,
) -> Result<Both, Failure> {
    let back = socket.try_clone().map_err(io("a socket"))?;
    let sender = std::thread::spawn(move || {
        // The device begins behind the first echo, which its question follows.
        std::thread::sleep(Duration::from_millis(500));
        paced(&back, (offered, OCTETS), NINE)
    });
    let (told, moved) = from_the_device(cx, socket, Goes::Both(device), beside)?;
    let (sent, unsent) = sender
        .join()
        .map_err(|_| Failure::Defect("the sender of this host ended".to_owned()))?;
    let went = sent.saturating_sub(unsent);
    let missing = went.saturating_sub(moved.others.datagrams());
    let came = u64::from(moved.others.datagrams()).saturating_mul(OCTETS.into());
    let to_it = mbit(came, NINE.as_micros()).unwrap_or(0.0);
    let from_it = speed(&told);
    let missing_from_it = told
        .get("missing")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| {
            Failure::NotJudged(Cause::Evidence, "what did not come was not told".to_owned())
        })?;
    Ok(Both {
        missing_from_it,
        told: json!({
            "sent": told,
            "sent_to_it": went,
            "missing_at_it": missing,
            "mbit_per_s_to_it": to_it,
        }),
        refused: moved.refused,
        went,
        missing,
        to_it,
        from_it,
    })
}

/// How often the device's program computes, and how long each time and between two.
const STANDS: u8 = 10;
const COMPUTES: Duration = Duration::from_secs(1);

/// Under more datagrams than the link carries the device's program computes for a second, ten times, and its network
/// takes nothing meanwhile: the link stands throughout.
pub fn network_stands(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let wide = Wide::Mhz40;
    let joined = Joined::to(cx, wide)?;
    let before = stands(cx)?;
    // It is asked before anything comes: under the flood the program would echo and hear of nothing else.
    let asked = MoveDatagrams {
        ms: u32::try_from(COMPUTES.as_millis()).unwrap_or(u32::MAX),
        ..moves(Way::Computes { times: STANDS })
    };
    let posted = cx.device(DUT)?.post(asked)?;
    let whole = COMPUTES.saturating_mul(u32::from(STANDS).saturating_mul(2));
    let (went, unsent) = paced(&joined.socket, (wide.offered(), OCTETS), whole);
    let moved = moved(cx.device(DUT)?.wait(posted, BEHIND)?)?;
    let now = stands(cx)?;
    let behind = Network::link(cx, "stands-ends", joined.own)?;
    cx.measure(
        "computed",
        json!({
            "went": went,
            "unsent": unsent,
            "device": told(&moved),
            "refused": format!("{:?}", moved.refused),
        }),
    );
    cx.measure("channel-meanwhile", channel(&joined.quiet, &behind));
    cx.measure("the-routers-chains", radio(&joined.quiet, &behind));
    leaves(cx)?;
    check(
        now.interrupted == before.interrupted && matches!(now.link, LinkStands::Linked(_)),
        format!(
            "the link fell: {:?}, for the {}th time",
            now.link, now.interrupted
        ),
    )
}

/// How busy the router's channel was between two of its answers: in milliseconds, and of a thousand of them.
pub fn channel(from: &StationLink, to: &StationLink) -> serde_json::Value {
    let between = |of: fn(&oer_lab_records::station_link::Survey) -> Option<u64>| {
        let (from, to) = (from.survey.as_ref()?, to.survey.as_ref()?);
        of(to)?.checked_sub(of(from)?)
    };
    let (active, busy) = (between(|s| s.active_ms), between(|s| s.busy_ms));
    let sent = between(|s| s.transmit_ms);
    let own = between(|s| s.bss_receive_ms);
    let permille = |part: Option<u64>| part?.saturating_mul(1_000).checked_div(active?);
    json!({
        "active_ms": active,
        "busy_permille": permille(busy),
        "transmitted_permille": permille(sent),
        "received_permille": permille(between(|s| s.receive_ms)),
        "received_of_its_own_permille": permille(own),
    })
}

/// The counters of the router's radio that moved.
fn radio(from: &StationLink, to: &StationLink) -> serde_json::Value {
    let moved: BTreeMap<&str, u64> = to
        .radio
        .iter()
        .map(|(name, count)| {
            let before = from.radio.get(name).copied().unwrap_or(0);
            (name.as_str(), count.saturating_sub(before))
        })
        .filter(|(_, count)| *count != 0)
        .collect();
    json!({
        "radio": moved,
        "retries": to.tx_retries.saturating_sub(from.tx_retries),
        "failed": to.tx_failed.saturating_sub(from.tx_failed),
    })
}

/// The count of the frames that the radio did not take of the network, and how those begin that it gave up.
const NOT_TAKEN: &str = "not_taken";
const LOST: &str = "lost_";

/// Of `missing` datagrams of the device's, those that `chains` tell no end of: neither given up nor not taken. A frame
/// of another's that was lost too may stand for one of them.
fn in_no_count(missing: u64, chains: &BTreeMap<&str, u32>) -> u64 {
    let told = chains
        .iter()
        .filter(|(name, _)| name.starts_with(LOST) || **name == NOT_TAKEN)
        .map(|(_, count)| u64::from(*count))
        .sum();
    missing.saturating_sub(told)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_of_a_hundred_echoes_may_be_late_and_not_six() {
        let of = |late: usize| {
            let mut echoes = vec![50_000; ECHOES - late];
            echoes.resize(ECHOES, 50_001);
            back_within(&echoes, Duration::from_millis(50))
        };
        assert!(of(5).is_ok());
        assert!(of(6).is_err());
    }

    /// A datagram that did not come is told by the frames given up and those not taken, and by nothing else: what a
    /// chain dropped is among the first.
    #[test]
    fn a_datagram_in_no_count_is_seen() {
        let chains = BTreeMap::from([
            ("dropped", 32),
            ("unanswered", 9),
            ("lost_expired", 63),
            ("lost_retry_limit", 1),
            (NOT_TAKEN, 2),
        ]);
        assert_eq!(in_no_count(66, &chains), 0);
        assert_eq!(in_no_count(70, &chains), 4);
        assert_eq!(in_no_count(0, &chains), 0);
    }
}
