//! A descriptor publishes the typed addresses it is given.

use oer_portable_memory_dma::{DmaRef, DmaWindowAddress};

use super::{DescriptorBytes, RxDescriptor, rx_armed_word};
use crate::receive::tests::Memory;
use crate::registers::layouts::WifiRxDmaDescriptor;

#[test]
fn a_descriptor_publishes_its_three_words() {
    let layout = WifiRxDmaDescriptor::<Memory>::zeroed();
    let descriptor = RxDescriptor::of(&layout);
    let armed = rx_armed_word(DescriptorBytes::constant::<1664>());
    let buffer = DmaWindowAddress::model(0x2f00_1000);
    let next = Some(DmaRef::model(0x2f00_2000));
    descriptor.publish_owned(armed, buffer, next);
    assert_eq!(
        (
            descriptor.word0(),
            layout.buffer().read().address(),
            layout.next().read().address()
        ),
        (armed, 0x2f00_1000, 0x2f00_2000)
    );
}
