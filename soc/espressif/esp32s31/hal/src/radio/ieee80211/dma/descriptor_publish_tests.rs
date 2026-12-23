//! A descriptor publishes the typed addresses it is given.

use crate::layouts::{DmaRef, DmaWindowAddress, WifiRxDmaDescriptor};

use crate::radio::ieee80211::dma::descriptor::{RxDescriptor, rx_armed_word};

#[test]
fn a_descriptor_publishes_its_three_words() {
    let layout = WifiRxDmaDescriptor::zeroed();
    let descriptor = RxDescriptor::of(&layout);
    let armed = rx_armed_word(1664).expect("fits");
    let buffer = DmaWindowAddress::model(0x2f00_1000);
    let next = Some(DmaRef::model(0x2f00_2000));
    descriptor.publish_owned(armed, buffer, next);
    assert_eq!(
        (
            descriptor.word0(),
            descriptor.buffer_address(),
            descriptor.next_address()
        ),
        (armed, 0x2f00_1000, 0x2f00_2000)
    );
}
