//! A descriptor publishes the typed addresses it is given. Kept outside
//! `descriptor`, which forbids `unsafe`: a host test makes its typed
//! addresses through the HAL's placed source.

use crate::system::memory::dma_address;

use crate::radio::ieee80211::dma::descriptor::{RxDescriptor, rx_armed_word};

#[test]
fn a_descriptor_publishes_its_three_words() {
    let descriptor = RxDescriptor::new();
    let armed = rx_armed_word(1664).expect("fits");
    // SAFETY: a host descriptor no hardware reads; the addresses only round-trip.
    #[expect(unsafe_code, reason = "host-only typed addresses")]
    let buffer = unsafe { dma_address::placed(0x2f00_1000) };
    // SAFETY: as above.
    #[expect(unsafe_code, reason = "host-only typed addresses")]
    let next = unsafe { dma_address::placed_link(0x2f00_2000) };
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
