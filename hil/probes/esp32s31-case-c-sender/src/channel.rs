//! The channel of both boards.
use oer_protocols_ieee80211_wire::channel::{ChannelWidth, Ghz2_4Channel};

/// Both boards' channel with `ht40`: the primary 13, with 9 below it.
#[cfg(feature = "ht40")]
pub(crate) const CHANNEL: Ghz2_4Channel = match Ghz2_4Channel::new(13, ChannelWidth::Mhz40Below) {
    Ok(channel) => channel,
    Err(_) => panic!("channel 13 with 9 below it is a 2.4-GHz channel"),
};
/// The stand's busy channel, 20 MHz.
#[cfg(not(feature = "ht40"))]
pub(crate) const CHANNEL: Ghz2_4Channel = match Ghz2_4Channel::new(13, ChannelWidth::Mhz20) {
    Ok(channel) => channel,
    Err(_) => panic!("channel 13 at 20 MHz is a 2.4-GHz channel"),
};
