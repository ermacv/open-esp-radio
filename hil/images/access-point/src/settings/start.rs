//! What the start of each image of an access point gives the radio of the ESP32-S31: these settings as its chip takes them.

use oer::access_point::{ArbiterPolicy, EdcaParameterSet, SupportedEdca};
use oer::esp32s31::access_point::{self, RfPolicy, Settings};
use oer::time::Duration;
use oer_hil_echo::radio::COPIES;

/// The numbers of the radio's composition, none of them tuned.
pub static SETTINGS: Settings = Settings {
    serving: match access_point::serving(&super::DOMAIN, super::CHANNEL, None) {
        Ok(serving) => serving,
        Err(_) => panic!("the domain or the chip refuses the channel"),
    },
    rf: RfPolicy::vendor(Duration::from_secs(1)),
    failing: &super::FAILING,
    retry: &super::RETRY,
    arbiter: match ArbiterPolicy::DEFAULT.beside(super::BEACONS) {
        Ok(policy) => policy,
        Err(_) => panic!("the times fit together"),
    },
    edca: match SupportedEdca::new(EdcaParameterSet::WMM_DEFAULT) {
        Some(edca) => edca,
        None => panic!("the chip contends by them"),
    },
    policy: super::CLIENTS,
};

const _: () = {
    if COPIES != access_point::COPIES {
        panic!("the pool has a block for each place that the data's level copies into");
    }
};
