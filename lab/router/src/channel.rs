//! The channel of a station profile, and the words OpenWrt has for it.

use oer_lab_capture::channel::{ChannelWidth, Ghz2_4Channel, Tuned, iw_width};

use oer_lab_records::router::{HeBasicSet, RouterChannelWidth, RouterFormat};

use crate::ssh::Result;

/// The channel of a station profile: where its access point sends, and the best of its frames.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StationChannel {
    channel: Ghz2_4Channel,
    best: Best,
}

/// The best format of a profile's network.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Best {
    NonHt,
    Ht,
    /// What the network demands of its stations.
    He(HeBasicSet),
}

impl StationChannel {
    /// `format` on the channel `primary`.
    ///
    /// # Errors
    /// `primary` is no channel 1 to 13, its secondary would lie beyond them, or OpenWrt puts an HE
    /// network's secondary on the other side.
    pub fn new(primary: u8, format: RouterFormat) -> Result<Self> {
        let (width, best) = match format {
            RouterFormat::NonHt => (RouterChannelWidth::Mhz20, Best::NonHt),
            RouterFormat::Ht(width) => (width, Best::Ht),
            RouterFormat::He { width, basic } => (width, Best::He(basic)),
        };
        let width = match width {
            RouterChannelWidth::Mhz20 => ChannelWidth::Mhz20,
            RouterChannelWidth::Mhz40Above => ChannelWidth::Mhz40Above,
            RouterChannelWidth::Mhz40Below => ChannelWidth::Mhz40Below,
        };
        // Channel 14 is no OFDM channel, and no profile of the stand's is without OFDM.
        let channel = match Ghz2_4Channel::new(primary, width) {
            Ok(channel) if primary <= 13 => channel,
            _ => {
                return Err(format!(
                    "{width:?} on {primary} is no channel among 2.4 GHz's 1 to 13"
                ));
            }
        };
        // SOURCE: OpenWrt 25.12.5, `/usr/share/ucode/wifi/hostapd.uc`: an HE network of 40 MHz on 2.4 GHz has
        // `[HT40+]` where the channel is below 7, and `[HT40-]` else.
        let openwrts = if primary < 7 {
            ChannelWidth::Mhz40Above
        } else {
            ChannelWidth::Mhz40Below
        };
        if matches!(best, Best::He(_)) && width != ChannelWidth::Mhz20 && width != openwrts {
            return Err(format!(
                "the router puts the secondary of an HE network on channel {primary} on the other \
                 side"
            ));
        }
        Ok(Self { channel, best })
    }

    pub const fn channel(self) -> Ghz2_4Channel {
        self.channel
    }

    /// The radio's `htmode`.
    pub const fn htmode(self) -> &'static str {
        match (self.best, self.channel.width()) {
            (Best::NonHt, _) => "NOHT",
            (Best::Ht, _) => iw_width(self.channel),
            (Best::He(_), ChannelWidth::Mhz20) => "HE20",
            (Best::He(_), ChannelWidth::Mhz40Above | ChannelWidth::Mhz40Below) => "HE40",
        }
    }

    /// The word of the stand file's `phys` for this mode, and the radio's own, which names none for a
    /// network without HT: every radio has that.
    pub const fn mode(self) -> (&'static str, Option<&'static str>) {
        match (self.best, self.channel.width()) {
            (Best::NonHt, _) => ("legacy", None),
            (Best::Ht, ChannelWidth::Mhz20) => ("ht20", Some("HT20")),
            (Best::Ht, ChannelWidth::Mhz40Above | ChannelWidth::Mhz40Below) => {
                ("ht40", Some("HT40"))
            }
            (Best::He(_), ChannelWidth::Mhz20) => ("he20", Some("HE20")),
            (Best::He(_), ChannelWidth::Mhz40Above | ChannelWidth::Mhz40Below) => {
                ("he40", Some("HE40"))
            }
        }
    }

    /// The radio's `ieee80211ax`.
    pub const fn ieee80211ax(self) -> &'static str {
        match self.best {
            Best::NonHt | Best::Ht => "0",
            Best::He(_) => "1",
        }
    }

    /// `hostapd`'s number of the set that an HE network demands, for which OpenWrt has no setting: the
    /// Basic HE-MCS And NSS Set field, two bits a stream, the first one's lowest, 3 where the stream is
    /// not demanded.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.248 and 9.4.2.247.4; hostapd 2.12, `ap_config.c`, whose own is
    /// 0xfffc.
    pub(crate) const fn he_basic_set(self) -> Option<&'static str> {
        match self.best {
            Best::NonHt | Best::Ht => None,
            Best::He(HeBasicSet::To7) => Some("65532"),
            Best::He(HeBasicSet::To9) => Some("65533"),
            Best::He(HeBasicSet::To11) => Some("65534"),
            Best::He(HeBasicSet::EightStreams) => Some("0"),
        }
    }

    /// The running network's `ieee80211n`.
    pub(crate) const fn ieee80211n(self) -> &'static str {
        match self.best {
            Best::NonHt => "0",
            Best::Ht | Best::He(_) => "1",
        }
    }

    /// What `iw` says of an access point of it.
    pub(crate) const fn tuned(self) -> Tuned {
        match self.best {
            Best::NonHt => Tuned::NoHt(self.channel),
            Best::Ht | Best::He(_) => Tuned::On(self.channel),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mode_has_openwrt_s_word_and_a_place_on_the_channel() {
        use RouterChannelWidth::{Mhz20, Mhz40Above, Mhz40Below};
        use RouterFormat::{Ht, NonHt};
        let he = |width| RouterFormat::He {
            width,
            basic: HeBasicSet::To7,
        };
        let mode =
            |primary, format| StationChannel::new(primary, format).map(StationChannel::htmode);
        for (primary, format, htmode) in [
            (6, NonHt, "NOHT"),
            (13, Ht(Mhz20), "HT20"),
            (13, Ht(Mhz40Below), "HT40-"),
            (6, Ht(Mhz40Above), "HT40+"),
            (6, Ht(Mhz40Below), "HT40-"),
            (13, he(Mhz20), "HE20"),
            (6, he(Mhz40Above), "HE40"),
            (7, he(Mhz40Below), "HE40"),
        ] {
            assert_eq!(mode(primary, format), Ok(htmode));
        }
        // No such secondary, or OpenWrt's is on the other side.
        for (primary, format) in [
            (13, Ht(Mhz40Above)),
            (1, Ht(Mhz40Below)),
            (6, he(Mhz40Below)),
            (7, he(Mhz40Above)),
        ] {
            assert!(mode(primary, format).is_err(), "{primary} {format:?}");
        }
        for primary in [0, 14, 36] {
            assert!(mode(primary, NonHt).is_err(), "{primary}");
        }
    }
}
