use super::*;

#[test]
fn channel_fourteen_has_its_nonuniform_frequency() {
    let channel = Ghz2_4Channel::mhz20(14).unwrap();
    assert_eq!(channel.primary_frequency().mhz(), 2_484);
    assert_eq!(channel.center_frequency().mhz(), 2_484);
}

#[test]
fn forty_megahertz_geometry_is_bounded_to_real_secondary_channels() {
    let above = Ghz2_4Channel::new(9, ChannelWidth::Mhz40Above).unwrap();
    let below = Ghz2_4Channel::new(5, ChannelWidth::Mhz40Below).unwrap();
    assert_eq!(above.center_frequency().mhz(), 2_462);
    assert_eq!(below.center_frequency().mhz(), 2_422);
    assert_eq!(
        Ghz2_4Channel::new(10, ChannelWidth::Mhz40Above),
        Err(Ghz2_4ChannelError::InvalidSecondary {
            primary: 10,
            width: ChannelWidth::Mhz40Above,
        })
    );
    assert_eq!(
        Ghz2_4Channel::new(4, ChannelWidth::Mhz40Below),
        Err(Ghz2_4ChannelError::InvalidSecondary {
            primary: 4,
            width: ChannelWidth::Mhz40Below,
        })
    );
}

#[test]
fn every_2_4_ghz_channel_converts_both_ways() {
    for primary in 1..=14 {
        for width in [
            ChannelWidth::Mhz20,
            ChannelWidth::Mhz40Above,
            ChannelWidth::Mhz40Below,
        ] {
            let legacy = Ghz2_4Channel::new(primary, width);
            let channel = Channel::ghz2_4(primary, width);
            assert_eq!(legacy.is_ok(), channel.is_ok(), "{primary} {width:?}");
            if let (Ok(legacy), Ok(channel)) = (legacy, channel) {
                assert_eq!(Channel::from(legacy), channel);
                assert_eq!(Ghz2_4Channel::try_from(channel), Ok(legacy));
                assert_eq!(channel.band(), Band::Ghz2_4);
                assert_eq!(
                    channel.center_frequency().mhz(),
                    legacy.center_frequency().mhz()
                );
            }
        }
    }
    assert_eq!(
        Channel::ghz2_4(15, ChannelWidth::Mhz20),
        Err(ChannelError::InvalidNumber {
            band: Band::Ghz2_4,
            number: 15
        })
    );
}

#[test]
fn five_gigahertz_channels_follow_the_global_operating_classes() {
    let twenty: [u8; 28] = [
        36, 40, 44, 48, 52, 56, 60, 64, 100, 104, 108, 112, 116, 120, 124, 128, 132, 136, 140, 144,
        149, 153, 157, 161, 165, 169, 173, 177,
    ];
    for number in 0..=u8::MAX {
        let valid = twenty.contains(&number);
        assert_eq!(
            Channel::ghz5(number, ChannelWidth::Mhz20).is_ok(),
            valid,
            "{number}"
        );
    }
    for pair in twenty.chunks(2) {
        let (lower, upper) = (pair[0], pair[1]);
        let above = Channel::ghz5(lower, ChannelWidth::Mhz40Above).unwrap();
        let below = Channel::ghz5(upper, ChannelWidth::Mhz40Below).unwrap();
        assert_eq!(
            above.center_frequency().mhz(),
            below.center_frequency().mhz()
        );
        assert!(Channel::ghz5(lower, ChannelWidth::Mhz40Below).is_err());
        assert!(Channel::ghz5(upper, ChannelWidth::Mhz40Above).is_err());
    }
    let channel = Channel::ghz5(36, ChannelWidth::Mhz40Above).unwrap();
    assert_eq!(channel.primary_frequency().mhz(), 5_180);
    assert_eq!(channel.center_frequency().mhz(), 5_190);
    assert_eq!(channel.ghz2_4_channel(), None);
    assert!(Ghz2_4Channel::try_from(channel).is_err());
}

#[test]
fn every_channel_selects_its_own_cell_of_an_exact_table() {
    assert_eq!(Channel::ALL.len(), Channel::COUNT);
    let numbers = Channel::ALL.map(|channel| (channel.band(), channel.number(), channel.width()));
    for (index, channel) in Channel::ALL.into_iter().enumerate() {
        assert_eq!(
            channel.select(&numbers),
            &(channel.band(), channel.number(), channel.width())
        );
        assert!(
            Channel::ALL[..index].iter().all(|other| *other != channel),
            "every geometry appears once"
        );
    }
    assert!(Channel::ghz5(255, ChannelWidth::Mhz40Above).is_err());
    assert!(Ghz2_4Channel::mhz20(0).is_err());
}

/// A refusal's message names the band and the width as people write them.
#[test]
fn a_channel_refusal_reads_its_band_and_width() {
    use std::string::ToString;
    assert_eq!(
        ChannelError::InvalidNumber {
            band: Band::Ghz5,
            number: 3
        }
        .to_string(),
        "no 5 GHz channel 3"
    );
    assert_eq!(
        ChannelError::InvalidWidth {
            band: Band::Ghz2_4,
            number: 14,
            width: ChannelWidth::Mhz40Above
        }
        .to_string(),
        "2.4 GHz channel 14 cannot use 40 MHz above geometry"
    );
    assert_eq!(
        Ghz2_4ChannelError::InvalidSecondary {
            primary: 1,
            width: ChannelWidth::Mhz40Below
        }
        .to_string(),
        "primary channel 1 cannot use 40 MHz below secondary-channel geometry"
    );
    assert_eq!(
        Ghz2_4ChannelError::InvalidSecondary {
            primary: 13,
            width: ChannelWidth::Mhz20
        }
        .to_string(),
        "primary channel 13 cannot use 20 MHz secondary-channel geometry"
    );
}

#[test]
fn a_wide_channel_carries_its_primary_alone() {
    let on = |number, width| Channel::ghz2_4(number, width).unwrap();
    let wide = on(6, ChannelWidth::Mhz40Above);
    assert!(wide.carries(wide));
    assert!(wide.carries(on(6, ChannelWidth::Mhz20)));
    assert!(!on(6, ChannelWidth::Mhz20).carries(wide));
    assert!(!wide.carries(on(6, ChannelWidth::Mhz40Below)));
    assert!(!wide.carries(on(10, ChannelWidth::Mhz20)));
    let there = Channel::ghz5(36, ChannelWidth::Mhz20).unwrap();
    assert!(there.carries(there));
    assert!(!there.carries(on(6, ChannelWidth::Mhz20)));
}

/// Every channel's primary one is itself at 20 MHz.
#[test]
fn a_channels_primary_is_its_number_at_20_mhz() {
    let widths = [
        ChannelWidth::Mhz20,
        ChannelWidth::Mhz40Above,
        ChannelWidth::Mhz40Below,
    ];
    let mut channels = 0;
    for band in [Band::Ghz2_4, Band::Ghz5] {
        for (number, width) in (0..=u8::MAX).flat_map(|number| widths.map(|width| (number, width)))
        {
            let Ok(channel) = Channel::new(band, number, width) else {
                continue;
            };
            channels += 1;
            let twenty = Channel::new(band, number, ChannelWidth::Mhz20).unwrap();
            assert_eq!(channel.primary(), twenty);
        }
    }
    assert!(channels > 28 + 25);
}

/// A frequency and a width say the same in the two units, and a width fits itself and a wider one.
#[test]
fn frequencies_and_widths_convert_and_order() {
    let channel = Channel::ghz5(177, ChannelWidth::Mhz40Below).unwrap();
    assert_eq!(channel.center_frequency().khz(), 5_875_000);
    assert_eq!(channel.bandwidth().khz(), 40_000);
    let (narrow, wide) = (Bandwidth::from_mhz(20), channel.bandwidth());
    assert!(narrow.fits(wide) && wide.fits(wide) && !wide.fits(narrow));
}
