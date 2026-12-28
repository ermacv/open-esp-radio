//! The router's 2.4 GHz channel with its width: the type of
//! `oer-protocols-ieee80211-wire`, and the words OpenWrt and `iw` have for it.

use oer_protocols_ieee80211_wire::channel::Frequency;
pub use oer_protocols_ieee80211_wire::channel::{ChannelWidth, Ghz2_4Channel};

use oer_lab_records::router::{RouterChannelWidth, RouterFormat};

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
    He,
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
            RouterFormat::He(width) => (width, Best::He),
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
        if best == Best::He && width != ChannelWidth::Mhz20 && width != openwrts {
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
            (Best::He, ChannelWidth::Mhz20) => "HE20",
            (Best::He, ChannelWidth::Mhz40Above | ChannelWidth::Mhz40Below) => "HE40",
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
            (Best::He, ChannelWidth::Mhz20) => ("he20", Some("HE20")),
            (Best::He, ChannelWidth::Mhz40Above | ChannelWidth::Mhz40Below) => {
                ("he40", Some("HE40"))
            }
        }
    }

    /// The radio's `ieee80211ax`.
    pub const fn ieee80211ax(self) -> &'static str {
        match self.best {
            Best::NonHt | Best::Ht => "0",
            Best::He => "1",
        }
    }

    /// The running network's `ieee80211n`.
    pub(crate) const fn ieee80211n(self) -> &'static str {
        match self.best {
            Best::NonHt => "0",
            Best::Ht | Best::He => "1",
        }
    }

    /// What `iw` says of an access point of it.
    pub(crate) const fn tuned(self) -> Tuned {
        match self.best {
            Best::NonHt => Tuned::NoHt(self.channel),
            Best::Ht | Best::He => Tuned::On(self.channel),
        }
    }
}

/// `channel`'s width as `iw … set channel <n> <width>` takes it, and as OpenWrt's `htmode`
/// spells an HT one.
pub(crate) const fn iw_width(channel: Ghz2_4Channel) -> &'static str {
    match channel.width() {
        ChannelWidth::Mhz20 => "HT20",
        ChannelWidth::Mhz40Above => "HT40+",
        ChannelWidth::Mhz40Below => "HT40-",
    }
}

/// The channel a radio is on, as `iw dev <interface> info` prints it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tuned {
    /// On this channel at its width.
    On(Ghz2_4Channel),
    /// `20 MHz (no HT)` on this channel.
    NoHt(Ghz2_4Channel),
    /// On this primary at a width that none of ours is.
    Other(Ghz2_4Channel),
}

impl Tuned {
    /// The channel, of 20 MHz where its width is none of ours.
    pub const fn channel(self) -> Ghz2_4Channel {
        match self {
            Self::On(channel) | Self::NoHt(channel) | Self::Other(channel) => channel,
        }
    }

    /// Read `<n> (<f> MHz), width: <w>, center1: <c> MHz`, the channel line without its first
    /// word; none for any other text, a channel past 13 or a frequency that is not the
    /// channel's.
    pub(crate) fn read(rest: &str) -> Option<Self> {
        let (number, rest) = rest.split_once(' ')?;
        let number = number.parse::<u8>().ok().filter(|number| *number <= 13)?;
        let narrow = Ghz2_4Channel::mhz20(number).ok()?;
        let frequency = rest.strip_prefix('(')?.split_once(" MHz)")?.0;
        if frequency.parse().ok().map(Frequency::from_mhz)? != narrow.primary_frequency() {
            return None;
        }
        let mut fields = rest.split_once("width: ")?.1.split(',');
        Some(match fields.next()?.trim() {
            "20 MHz" => Self::On(narrow),
            "20 MHz (no HT)" => Self::NoHt(narrow),
            "40 MHz" => {
                let centre = fields
                    .find_map(|field| field.trim().strip_prefix("center1: "))
                    .and_then(|centre| centre.strip_suffix(" MHz"))
                    .and_then(|centre| centre.parse().ok())
                    .map(Frequency::from_mhz);
                [ChannelWidth::Mhz40Above, ChannelWidth::Mhz40Below]
                    .into_iter()
                    .filter_map(|width| Ghz2_4Channel::new(number, width).ok())
                    .find(|channel| Some(channel.center_frequency()) == centre)
                    .map_or(Self::Other(narrow), Self::On)
            }
            _ => Self::Other(narrow),
        })
    }
}

/// `channel` for a line of text: its number, its width and where it is centred.
pub fn describe(channel: Ghz2_4Channel) -> String {
    format!(
        "channel {}, {} MHz centred on {} MHz",
        channel.primary(),
        channel.bandwidth().mhz(),
        channel.center_frequency().mhz()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mode_has_openwrt_s_word_and_a_place_on_the_channel() {
        use RouterChannelWidth::{Mhz20, Mhz40Above, Mhz40Below};
        use RouterFormat::{He, Ht, NonHt};
        let mode =
            |primary, format| StationChannel::new(primary, format).map(StationChannel::htmode);
        for (primary, format, htmode) in [
            (6, NonHt, "NOHT"),
            (13, Ht(Mhz20), "HT20"),
            (13, Ht(Mhz40Below), "HT40-"),
            (6, Ht(Mhz40Above), "HT40+"),
            (6, Ht(Mhz40Below), "HT40-"),
            (13, He(Mhz20), "HE20"),
            (6, He(Mhz40Above), "HE40"),
            (7, He(Mhz40Below), "HE40"),
        ] {
            assert_eq!(mode(primary, format), Ok(htmode));
        }
        // No such secondary, or OpenWrt's is on the other side.
        for (primary, format) in [
            (13, Ht(Mhz40Above)),
            (1, Ht(Mhz40Below)),
            (6, He(Mhz40Below)),
            (7, He(Mhz40Above)),
        ] {
            assert!(mode(primary, format).is_err(), "{primary} {format:?}");
        }
        for primary in [0, 14, 36] {
            assert!(mode(primary, NonHt).is_err(), "{primary}");
        }
    }

    #[test]
    fn a_channel_reads_back_with_the_side_its_centre_says() {
        let wide = |primary, width| Tuned::On(Ghz2_4Channel::new(primary, width).unwrap());
        for (text, read) in [
            (
                "13 (2472 MHz), width: 40 MHz, center1: 2462 MHz",
                Some(wide(13, ChannelWidth::Mhz40Below)),
            ),
            (
                "9 (2452 MHz), width: 40 MHz, center1: 2462 MHz",
                Some(wide(9, ChannelWidth::Mhz40Above)),
            ),
            (
                "13 (2472 MHz), width: 20 MHz, center1: 2472 MHz",
                Some(wide(13, ChannelWidth::Mhz20)),
            ),
            (
                "13 (2472 MHz), width: 20 MHz (no HT), center1: 2472 MHz",
                Some(Tuned::NoHt(Ghz2_4Channel::mhz20(13).unwrap())),
            ),
            // A centre that belongs to neither side, one that is missing, another width.
            (
                "13 (2472 MHz), width: 40 MHz, center1: 2472 MHz",
                Some(Tuned::Other(Ghz2_4Channel::mhz20(13).unwrap())),
            ),
            (
                "13 (2472 MHz), width: 40 MHz",
                Some(Tuned::Other(Ghz2_4Channel::mhz20(13).unwrap())),
            ),
            (
                "13 (2472 MHz), width: 80 MHz, center1: 2442 MHz",
                Some(Tuned::Other(Ghz2_4Channel::mhz20(13).unwrap())),
            ),
            ("13 (2467 MHz), width: 20 MHz", None),
            ("36 (5180 MHz), width: 20 MHz", None),
            ("13 (2472 MHz)", None),
        ] {
            assert_eq!(Tuned::read(text), read, "{text}");
        }
    }
}
