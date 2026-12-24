//! Promiscuous reception's opening and its end: each edge, one after another.

use oer_portable_machine_mmio::Fence;
use oer_portable_values_bounded::Index;

use crate::mac::tests::same;
use crate::registers::policy::AutoAckDisable;

const POLICY_THREE: Index<4> = Index::constant::<3>();

#[test]
fn the_opening_lets_everything_through_and_answers_nothing() {
    same(
        |mac| mac.open_promiscuous_receive(),
        |mac| {
            let filter = &mut mac.rx_filter;
            filter.modify_policy(POLICY_THREE, |w| {
                w.set_auto_ack_disable(AutoAckDisable::NoAutoAck);
            });
            filter.modify_policy(POLICY_THREE, |w| {
                w.clear_dump_unicast_check_da();
            });
            filter.modify_policy(POLICY_THREE, |w| {
                w.clear_dump_unicast_check_bssid();
            });
            filter.modify_policy(POLICY_THREE, |w| {
                w.clear_dump_broadcast_check_bssid();
            });
            filter.modify_policy(POLICY_THREE, |w| {
                w.clear_abort_group();
            });
            filter.modify_policy(POLICY_THREE, |w| {
                w.clear_receive_unicast_check_bssid();
            });
            filter.modify_policy(POLICY_THREE, |w| {
                w.clear_receive_broadcast_check_bssid()
                    .clear_receive_unicast_check_da();
            });
            filter.modify_misc_packet_policy(|w| {
                w.set_open_misc_packet_classes(0xff);
            });
            filter.order(Fence::All);
        },
    );
}

#[test]
fn the_end_filters_and_answers_again_and_leaves_the_miscellaneous_packets() {
    same(
        |mac| mac.close_promiscuous_receive(),
        |mac| {
            let filter = &mut mac.rx_filter;
            filter.modify_policy(POLICY_THREE, |w| {
                w.set_auto_ack_disable(AutoAckDisable::AutoAck);
            });
            filter.modify_policy(POLICY_THREE, |w| {
                w.set_dump_unicast_check_da();
            });
            filter.modify_policy(POLICY_THREE, |w| {
                w.set_dump_unicast_check_bssid();
            });
            filter.modify_policy(POLICY_THREE, |w| {
                w.set_dump_broadcast_check_bssid();
            });
            filter.modify_policy(POLICY_THREE, |w| {
                w.set_abort_group();
            });
            filter.modify_policy(POLICY_THREE, |w| {
                w.set_receive_unicast_check_bssid();
            });
            filter.modify_policy(POLICY_THREE, |w| {
                w.set_receive_broadcast_check_bssid()
                    .set_receive_unicast_check_da();
            });
        },
    );
}
