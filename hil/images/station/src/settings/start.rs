//! What the start of each image of a station gives the radio of the ESP32-S31: these settings as its chip takes them.

use oer::esp32s31::station::{self, Caps, On, RfPolicy, Settings};
use oer::station::{
    ArbiterPolicy, Decibels, PhyFormat, ScanChannel, ScanChannels, ScanEnds, StaPhyRequest,
    StationListenInterval, Width,
};
use oer::time::Duration;

use crate::place;

static CHANNELS: [ScanChannel<On>; super::CHANNELS.len()] =
    match station::scanned(&super::DOMAIN, super::CHANNELS) {
        Ok(channels) => channels,
        Err(_) => panic!("the domain or the chip refuses a channel"),
    };

static WIDE: [On; super::WIDE.len()] = match station::wide(&super::DOMAIN, super::WIDE) {
    Ok(channels) => channels,
    Err(_) => panic!("the domain or the chip refuses a wide channel"),
};

/// The numbers of the radio's composition, none of them tuned.
pub static SETTINGS: Settings = Settings {
    channels: match ScanChannels::new(&CHANNELS) {
        Some(channels) => channels,
        None => panic!("there is one"),
    },
    wide_channels: &WIDE,
    first: CHANNELS[0].channel(),
    power_cap: None,
    rf: RfPolicy::vendor(Duration::from_secs(1)),
    failing: &super::FAILING,
    station: super::STATION,
    arbiter: match ArbiterPolicy::DEFAULT.alone::<Caps>() {
        Ok(policy) => policy,
        Err(_) => panic!("the times fit together"),
    },
    dwell: Duration::from_millis(120),
    scan_ends: ScanEnds::BehindTheLast,
    skipped_absences: 3,
    access_point_margin: Decibels::new(10),
    listen_interval: StationListenInterval::DEFAULT,
    block_ack: &super::BLOCK_ACK,
    joins: super::JOINS,
};

/// The formats that the station asks for: 40 MHz where the network has them, without HE, which the image's set
/// has not.
pub const PHY: StaPhyRequest<Caps> = match StaPhyRequest::new(
    PhyFormat::NonHt.set().union(PhyFormat::Ht.set()),
    Width::Mhz40,
) {
    Ok(phy) => phy,
    Err(_) => panic!("the chip has them"),
};

const _: () = {
    if place::COPIES != station::COPIES {
        panic!("the pool has a block for each place that the radio's level copies into");
    }
};
