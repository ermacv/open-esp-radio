//! The announced move of the BSS to another channel, as its beacons count it.
//!
//! The beacon itself is written whole at each target beacon transmission time
//! (`oer_protocols_ieee80211_wire::beacon`). While a move is announced, each
//! beacon carries the beacons left until it, the first of them included.
//! After the beacon that counts one the switch is due at the next target
//! time, and no beacon goes out on the old channel.

use core::num::NonZeroU8;

use oer_protocols_ieee80211_wire::channel_switch::ChannelSwitch;

/// The BSS's move to another channel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChannelMove {
    /// None is announced.
    Staying,
    /// It is announced, and this many beacons are left.
    Counting(ChannelSwitch, NonZeroU8),
    /// The beacon that counted one was handed out: the switch happens at the
    /// next target beacon transmission time.
    Due(ChannelSwitch),
}

/// An announcement counts at least one beacon: the access point's stations
/// learn of the move before it happens.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ZeroCount;

impl ChannelMove {
    /// The move `switch`, its count the beacons left, the next one included.
    ///
    /// # Errors
    ///
    /// The count is zero.
    pub const fn announced(switch: ChannelSwitch) -> Result<Self, ZeroCount> {
        match NonZeroU8::new(switch.count) {
            Some(left) => Ok(Self::Counting(switch, left)),
            None => Err(ZeroCount),
        }
    }

    /// The announcement the next beacon and a probe response carry.
    pub const fn announcement(&self) -> Option<ChannelSwitch> {
        match *self {
            Self::Staying | Self::Due(_) => None,
            Self::Counting(switch, left) => Some(ChannelSwitch {
                count: left.get(),
                ..switch
            }),
        }
    }

    /// The next beacon, which a move that is due does not have.
    pub(crate) const fn beacon(&mut self) -> Option<CountedBeacon<'_>> {
        match *self {
            Self::Staying => Some(CountedBeacon(None)),
            Self::Counting(switch, left) => Some(CountedBeacon(Some((self, switch, left)))),
            Self::Due(_) => None,
        }
    }
}

/// A beacon that may go: the move it counts, if one is announced.
pub(crate) struct CountedBeacon<'m>(Option<(&'m mut ChannelMove, ChannelSwitch, NonZeroU8)>);

impl CountedBeacon<'_> {
    /// It is handed out: the announcement it carries.
    pub fn went(self) -> Option<ChannelSwitch> {
        let (count, switch, left) = self.0?;
        *count = match NonZeroU8::new(left.get().wrapping_sub(1)) {
            Some(left) => ChannelMove::Counting(switch, left),
            None => ChannelMove::Due(switch),
        };
        Some(ChannelSwitch {
            count: left.get(),
            ..switch
        })
    }
}

#[cfg(test)]
mod tests;
