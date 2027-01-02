//! What the start of each image of a station gives the radio of the ESP32-S31: these settings as its chip takes them.

use oer::esp32s31::station::{self, Caps, Numbers, On, RfPolicy, Scan, Settings};
use oer::station::{
    ArbiterPolicy, Decibels, Mbm, PowerSave, ScanEnds, StaPhyRequest, StationListenInterval, Width,
};
use oer::time::Duration;

use oer_hil_echo::radio::COPIES;

/// The most that is sent: what the domain, the board and the PHY allow, and with the feature `near` 3 dBm.
///
/// The stand's second router lies close to the board. At 40 MHz it hears a station of 17 dBm at -26 to -34 dBm and misses its
/// acknowledgments: it sent 43 of 100 frames again, and 25 Mbit/s came of 40. At 3 dBm it hears it at -42 to -44, sent one of a
/// hundred again, and all 40 came. SOURCE: runs 1798729438084566947 and 1798729619023026266 of the board s31-c, channel 13
/// with 9, 2026-12-31.
const MOST: Option<Mbm> = if cfg!(feature = "near") {
    Some(Mbm::new(300))
} else {
    None
};

static SCAN: Scan<{ super::CHANNELS.len() }> =
    match station::scanned(&super::DOMAIN, super::CHANNELS, MOST) {
        Ok(scan) => scan,
        Err(_) => panic!("the domain or the chip refuses a channel, or the cap its powers"),
    };

static WIDE: [On; super::WIDE.len()] = match station::wide(&super::DOMAIN, super::WIDE) {
    Ok(channels) => channels,
    Err(_) => panic!("the domain or the chip refuses a wide channel"),
};

/// The numbers of the radio's composition, none of them tuned.
pub static SETTINGS: Settings = Settings {
    rf: RfPolicy::vendor(Duration::from_secs(1)),
    failing: &super::FAILING,
    arbiter: match ArbiterPolicy::DEFAULT.alone::<Caps>() {
        Ok(policy) => policy,
        Err(_) => panic!("the times fit together"),
    },
    role: Numbers {
        scan: match SCAN.lent() {
            Some(scan) => scan,
            None => panic!("there is one"),
        },
        wide_channels: &WIDE,
        first: SCAN.first(),
        station: super::STATION,
        dwell: Duration::from_millis(120),
        scan_ends: ScanEnds::BehindTheLast,
        skipped_absences: 3,
        access_point_margin: Decibels::new(10),
        power_save: PowerSave::Awake,
        listen_interval: StationListenInterval::DEFAULT,
        block_ack: &super::BLOCK_ACK,
        joins: super::JOINS,
    },
};

/// The formats that the station asks for: each that the image's set has, HE before the others, and HT at 40 MHz
/// where the network has them.
pub const PHY: StaPhyRequest<Caps> = match StaPhyRequest::new(station::FORMATS, Width::Mhz40) {
    Ok(phy) => phy,
    Err(_) => panic!("the chip has them"),
};

const _: () = {
    if COPIES != station::COPIES {
        panic!("the pool has a block for each place that the data's level copies into");
    }
};
