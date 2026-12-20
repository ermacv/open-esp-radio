#![no_std]
//! An image's code that forbids `unsafe`: the `unsafe impl TxTableKey`
//! that `tx_table!` writes builds here; one written by hand does not.
#![forbid(unsafe_code)]

use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::{TxTableKey, TxDescriptors};
use oer_chips_esp32s31_hal::system::memory::dma_static::Placed;

oer_chips_esp32s31_hal::tx_table! {
    pub Long: descriptors 2 in block "ui_forbid";
}

pub fn claim() -> Option<Placed<TxDescriptors<2>>> {
    <Long as TxTableKey<2>>::claim()
}

pub enum Mine {}

#[cfg(ui_reject)]
unsafe impl TxTableKey<2> for Mine { // ui-error: implementation of an `unsafe` trait
    fn claim() -> Option<Placed<TxDescriptors<2>>> {
        None
    }
}
