//! The filter's end over the generated accessors.

use crate::mac::tests::same;

/// Its three enables go, in one change that keeps what lies beside them. The interrupt enable word is
/// a constant of the MAC's opening: it is not written here.
#[test]
fn the_filter_s_end_clears_its_three_enables_alone() {
    same(
        |mac| mac.disable_sta_beacon_filter(),
        |mac| {
            mac.sta_beacon_filter.modify_sta_beacon_filter_control(|w| {
                w.clear_beacon_filter_enable();
                w.clear_broadcast_wakeup_enable();
                w.clear_unicast_wakeup_enable();
            });
        },
    );
}
