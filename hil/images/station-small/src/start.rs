//! The image's start on the ESP32-S31: that of one hart, which the library of `hil-station` has.

use oer::esp32s31::Chip;

oer::esp32s31::entry!(main);

fn main(chip: Chip) -> ! {
    let Err(fault) = oer_hil_images_station::one_hart::start::start(chip);
    fault.record_and_reset()
}
