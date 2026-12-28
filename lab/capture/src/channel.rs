//! A 2.4 GHz channel with its width: the type of `oer-protocols-ieee80211-wire`, and the words
//! that `iw` has for it.

use oer_protocols_ieee80211_wire::channel::Frequency;
pub use oer_protocols_ieee80211_wire::channel::{ChannelWidth, Ghz2_4Channel};

/// `channel`'s width as `iw … set channel <n> <width>` takes it, and as OpenWrt's `htmode`
/// spells an HT one.
pub const fn iw_width(channel: Ghz2_4Channel) -> &'static str {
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
    pub fn read(rest: &str) -> Option<Self> {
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
