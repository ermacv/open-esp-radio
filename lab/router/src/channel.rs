//! The router's 2.4 GHz channel with its width: the type of
//! `oer-protocols-ieee80211-wire`, and the words OpenWrt and `iw` have for it.

use oer_protocols_ieee80211_wire::channel::Frequency;
pub use oer_protocols_ieee80211_wire::channel::{ChannelWidth, Ghz2_4Channel};

use crate::ssh::Result;

/// The channel of a station profile: where its access point sends, and whether it is an HE one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StationChannel {
    channel: Ghz2_4Channel,
    he: He,
}

/// 802.11ax of a profile's radio (`ieee80211ax`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum He {
    Off,
    On,
}

impl StationChannel {
    /// HT, 20 MHz wide, which every 802.11n radio (mt76 included, HE capable or not) accepts.
    ///
    /// # Errors
    /// `primary` is no channel 1 to 13.
    pub fn ht20(primary: u8) -> Result<Self> {
        Self::on(primary, ChannelWidth::Mhz20, He::Off)
    }

    /// HT, 40 MHz wide: the secondary channel below the primary on channels 5 to 13, and above
    /// it on channels 1 to 4. IEEE Std 802.11-2024 Annex E.1 (Table E-4, operating classes 83
    /// and 84) allows the secondary below on primaries 5 to 13 and above on 1 to 9; the profile
    /// takes it below wherever it may.
    ///
    /// # Errors
    /// `primary` is no channel 1 to 13.
    pub fn ht40(primary: u8) -> Result<Self> {
        let width = if primary >= 5 {
            ChannelWidth::Mhz40Below
        } else {
            ChannelWidth::Mhz40Above
        };
        Self::on(primary, width, He::Off)
    }

    /// HE, 20 MHz wide: a station profile of its own, since every other one runs with HE off.
    ///
    /// # Errors
    /// `primary` is no channel 1 to 13.
    pub fn he20(primary: u8) -> Result<Self> {
        Self::on(primary, ChannelWidth::Mhz20, He::On)
    }

    fn on(primary: u8, width: ChannelWidth, he: He) -> Result<Self> {
        // Channel 14 is no OFDM channel, and no profile of the stand's is without OFDM.
        match Ghz2_4Channel::new(primary, width) {
            Ok(channel) if primary <= 13 => Ok(Self { channel, he }),
            _ => Err(format!(
                "the channel {primary} is no 2.4 GHz channel 1 to 13"
            )),
        }
    }

    pub const fn channel(self) -> Ghz2_4Channel {
        self.channel
    }

    /// The radio's `htmode`.
    pub const fn htmode(self) -> &'static str {
        match self.he {
            He::Off => iw_width(self.channel),
            He::On => "HE20",
        }
    }

    /// The radio's `ieee80211ax` of a station profile here.
    pub const fn ieee80211ax(self) -> &'static str {
        match self.he {
            He::Off => "0",
            He::On => "1",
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
    fn a_station_s_forty_megahertz_lie_below_from_channel_5_on() {
        let mode = |channel: Result<StationChannel>| channel.map(StationChannel::htmode);
        assert_eq!(mode(StationChannel::ht20(13)), Ok("HT20"));
        for (primary, htmode) in [(13, "HT40-"), (5, "HT40-"), (4, "HT40+"), (1, "HT40+")] {
            assert_eq!(mode(StationChannel::ht40(primary)), Ok(htmode));
        }
        let he = StationChannel::he20(6).unwrap();
        assert_eq!((he.htmode(), he.ieee80211ax()), ("HE20", "1"));
        for made in [
            StationChannel::ht20,
            StationChannel::ht40,
            StationChannel::he20,
        ] {
            for primary in [0, 14, 36] {
                assert!(made(primary).is_err(), "{primary}");
            }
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
