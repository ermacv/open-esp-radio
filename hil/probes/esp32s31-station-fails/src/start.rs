//! The start of `hil-station`, and one service beside its own.

use core::convert::Infallible;

use oer::esp32s31::Chip;
use oer_hil_images_station::{one_hart::start::start_with, services::Extra};
use oer_hil_services_station_fails::{Commander, Observer, Provoke, Provoked, Request};

use crate::provoke::provoke;

oer::esp32s31::entry!(main);

oer_protocols_hil_agent::image_keys! {
    /// Those of the station's image, and the failures beside them.
    KEYS = [
        oer_hil_services_station_fails::Request,
        oer_hil_services_link::Request,
        oer_hil_services_station::Request
    ]
}

struct Fails;

impl Observer for Fails {
    fn provoke(&mut self, Provoke { cause }: Provoke) -> Provoked {
        provoke(cause)
    }
}

/// Each question is answered at once.
struct NoCommand;
impl Commander for NoCommand {}

impl Extra for Fails {
    type Requests = Request;
    type Commander = NoCommand;
    const COMMANDER: NoCommand = NoCommand;
    const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image {
        keys: KEYS,
        well: oer_hil_agent::SaysWell::Link,
    };
}

fn main(chip: Chip) -> ! {
    let Err::<Infallible, _>(fault) = start_with(chip, Fails);
    fault.record_and_reset()
}
