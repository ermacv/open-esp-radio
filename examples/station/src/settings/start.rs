//! These settings as the radio of the ESP32-S31 takes them.

use oer::esp32s31::station::{self, Caps, Numbers, RfPolicy, Scan, Settings};
use oer::station::{
    ArbiterPolicy, Decibels, PowerSave, ScanEnds, StaPhyRequest, StationListenInterval, Width,
};
use oer::time::Duration;

/// Nothing is sent less than the domain, the board and the PHY allow.
static SCAN: Scan<{ super::CHANNELS.len() }> =
    match station::scanned(&super::DOMAIN, super::CHANNELS, None) {
        Ok(scan) => scan,
        Err(_) => panic!("the domain or the chip refuses a channel, or the cap its powers"),
    };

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
        wide_channels: &[],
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

/// Every format that the radio has, 20 MHz wide.
pub const PHY: StaPhyRequest<Caps> = match StaPhyRequest::new(station::FORMATS, Width::Mhz20) {
    Ok(phy) => phy,
    Err(_) => panic!("the chip has them"),
};

const _: () = {
    if crate::network::COPIES != station::COPIES {
        panic!("the pool has a block for each place that the data's level copies into");
    }
};
