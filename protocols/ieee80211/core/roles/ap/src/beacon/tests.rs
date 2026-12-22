use oer_protocols_ieee80211_wire::channel::{Channel, ChannelWidth};
use oer_protocols_ieee80211_wire::channel_switch::ChannelSwitchMode;

use super::*;

#[test]
fn an_announced_switch_counts_down_in_each_beacon_until_it_is_due() {
    let target = Channel::ghz2_4(1, ChannelWidth::Mhz40Above).unwrap();
    let switch = ChannelSwitch::to(target, ChannelSwitchMode::Continue, 2);
    assert_eq!(
        ChannelMove::announced(ChannelSwitch { count: 0, ..switch }),
        Err(ZeroCount)
    );
    let mut moving = ChannelMove::announced(switch).unwrap();
    for count in [2, 1] {
        let carried = Some(ChannelSwitch { count, ..switch });
        // A probe response repeats the announcement, and counts nothing.
        assert_eq!(moving.announcement(), carried);
        // Nor does a beacon that was not handed out.
        assert!(moving.beacon().is_some());
        assert_eq!(moving.announcement(), carried);
        assert_eq!(moving.beacon().unwrap().went(), carried);
    }
    // No beacon goes out on the old channel once the switch is due.
    assert_eq!(moving, ChannelMove::Due(switch));
    assert!(moving.beacon().is_none());
    assert_eq!(moving.announcement(), None);
}

#[test]
fn a_network_that_stays_announces_nothing() {
    let mut staying = ChannelMove::Staying;
    assert_eq!(staying.beacon().unwrap().went(), None);
    assert_eq!(staying, ChannelMove::Staying);
    assert_eq!(staying.announcement(), None);
}
