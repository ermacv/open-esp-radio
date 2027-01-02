//! What the image gives the radio of the ESP32-S31: each role's numbers are those of its own image, and the radio's are said
//! here, once. None is tuned.

use oer::access_point::ArbiterPolicy;
use oer::esp32s31::access_point::On;
use oer::esp32s31::station::{self, Caps, Numbers, RfPolicy, Scan};
use oer::esp32s31::station_and_access_point::{self, Each, Settings};
use oer::station::{Decibels, PowerSave, ScanEnds, StaPhyRequest, StationListenInterval, Width};
use oer::time::Duration;
use oer_hil_images_access_point::settings as ours;
use oer_hil_images_station::settings as its;

static SCAN: Scan<{ its::CHANNELS.len() }, On> =
    match station_and_access_point::scanned(&its::DOMAIN, its::CHANNELS, None) {
        Ok(scan) => scan,
        Err(_) => panic!("the domain or the chip refuses a channel, or the cap its powers"),
    };

/// The numbers of the radio's composition.
pub static SETTINGS: Settings = Settings {
    rf: RfPolicy::vendor(Duration::from_secs(1)),
    failing: &its::FAILING,
    arbiter: match ArbiterPolicy::DEFAULT.beside(ours::BEACONS) {
        Ok(policy) => policy,
        Err(_) => panic!("the times fit together"),
    },
    role: Each {
        station: Numbers {
            scan: match SCAN.lent() {
                Some(scan) => scan,
                None => panic!("there is one"),
            },
            // Our network goes with the station, and is 20 MHz wide.
            wide_channels: &[],
            first: SCAN.first(),
            station: its::STATION,
            dwell: Duration::from_millis(120),
            scan_ends: ScanEnds::BehindTheLast,
            skipped_absences: 3,
            access_point_margin: Decibels::new(10),
            power_save: PowerSave::Awake,
            listen_interval: StationListenInterval::DEFAULT,
            block_ack: &its::BLOCK_ACK,
            joins: its::JOINS,
        },
        access_point: ours::start::NUMBERS,
    },
};

/// The formats that the station asks for, 20 MHz wide.
pub const PHY: StaPhyRequest<Caps> = match StaPhyRequest::new(station::FORMATS, Width::Mhz20) {
    Ok(request) => request,
    Err(_) => panic!("the chip has each of them"),
};
