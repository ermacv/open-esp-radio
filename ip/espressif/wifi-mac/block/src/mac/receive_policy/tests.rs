//! The receive policies: each transaction as the vendor's leaves in their order,
//! each leaf as its edges with literal values.

use crate::{MacAddress, MacBssid};
use oer_portable_values_bounded::Index;

use super::{Keyless, ReceivePolicy, StationAccessPointPlan, StationPolicyMode};
use crate::mac::tests::{Registers, same};
use crate::registers::{
    address_high::RxPolicyEnable, bssid_high::AddressCheckEnable, bssid_low,
    dictionaries::Interface, rx_error_dump_control::InterfaceSelection,
};

const STATION: Index<4> = Index::constant::<0>();
const ACCESS_POINT: Index<4> = Index::constant::<1>();

const BSSID: [u8; 6] = [0x02, 0x11, 0x22, 0x33, 0x44, 0x55];
const STATION_ADDRESS: [u8; 6] = [0x06, 0x61, 0x62, 0x63, 0x64, 0x65];
const ACCESS_POINT_ADDRESS: [u8; 6] = [0x0a, 0xa1, 0xa2, 0xa3, 0xa4, 0xa5];

/// `hal_mac_set_bssid`: `low` and `high` are the address's octets as its two words
/// hold them.
fn bssid(mac: &mut Registers<'_>, bank: Index<4>, low: u32, high: u16) {
    mac.words.modify_bssid_high(bank, |w| {
        w.set_address_check_enable(AddressCheckEnable::Disabled);
    });
    mac.words
        .store_bssid_low(bank, bssid_low::Whole { bytes_0_3: low });
    mac.words.modify_bssid_high(bank, |w| {
        w.set_bssid_high(high);
    });
    mac.words.modify_bssid_high(bank, |w| {
        w.set_address_check_enable(AddressCheckEnable::Enabled);
    });
}

/// No BSSID in `bank`, whose match is off.
fn no_bssid(mac: &mut Registers<'_>, bank: Index<4>) {
    mac.words
        .store_bssid_low(bank, bssid_low::Whole { bytes_0_3: 0 });
    mac.words.modify_bssid_high(bank, |w| {
        w.set_bssid_high(0);
    });
}

/// `ic_set_rx_policy(0, mode, admitted, admitted)`, `mode_two` for mode 2.
fn station_context(mac: &mut Registers<'_>, mode_two: bool, admitted: bool) {
    mac.words.modify_policy(STATION, |w| {
        w.assign_receive_management_not_check_bssid(mode_two)
            .assign_pass_beacon(mode_two);
    });
    mac.words.modify_bssid_high(STATION, |w| {
        w.clear_interface_is_soft_ap();
    });
    mac.words.modify_policy(STATION, |w| {
        w.clear_dump_management_not_check_bssid();
    });
    admission(mac, STATION, admitted);
}

/// `ic_set_rx_policy(1, 0, admitted, admitted)`.
fn access_point_context(mac: &mut Registers<'_>, admitted: bool) {
    mac.words.modify_policy(ACCESS_POINT, |w| {
        w.clear_receive_management_not_check_bssid()
            .clear_pass_beacon();
    });
    mac.words.modify_bssid_high(ACCESS_POINT, |w| {
        w.set_interface_is_soft_ap();
    });
    mac.words.modify_policy(ACCESS_POINT, |w| {
        w.clear_dump_management_not_check_bssid();
    });
    admission(mac, ACCESS_POINT, admitted);
}

fn admission(mac: &mut Registers<'_>, bank: Index<4>, admitted: bool) {
    let (check, policy) = if admitted {
        (AddressCheckEnable::Enabled, RxPolicyEnable::Enabled)
    } else {
        (AddressCheckEnable::Disabled, RxPolicyEnable::Disabled)
    };
    mac.words.modify_bssid_high(bank, |w| {
        w.set_address_check_enable(check);
    });
    mac.words.modify_address_high(bank, |w| {
        w.set_rx_policy_enable(policy);
    });
}

/// `ic_set_rx_policy_ubssid_check(0, on)`.
fn unicast_check(mac: &mut Registers<'_>, on: bool) {
    mac.words.modify_policy(STATION, |w| {
        w.assign_receive_unicast_check_bssid(on);
    });
    mac.words.modify_policy(STATION, |w| {
        w.assign_dump_unicast_check_bssid(on);
    });
}

/// Policy six in `mode_two` or the first mode, of [`BSSID`].
fn policy_six(mac: &mut Registers<'_>, mode_two: bool) {
    bssid(mac, STATION, 0x3322_1102, 0x5544);
    station_context(mac, mode_two, true);
    unicast_check(mac, true);
}

/// Policy eight, of [`ACCESS_POINT_ADDRESS`].
fn policy_eight(mac: &mut Registers<'_>) {
    mac.publish_address(
        Interface::AccessPoint,
        MacAddress::new(ACCESS_POINT_ADDRESS),
    );
    bssid(mac, ACCESS_POINT, 0xa3a2_a10a, 0xa5a4);
    access_point_context(mac, true);
}

/// The access point's half of the dump of errors, `told` or off: its enable, then whose it is. Nothing of the station's.
fn keyless_is(mac: &mut Registers<'_>, told: bool) {
    mac.words.modify_rx_error_dump(Index::constant::<1>(), |w| {
        w.assign_bb_error_code_enable(told);
    });
    mac.words.modify_rx_error_dump_control(|w| {
        w.set_interface_selection(if told {
            InterfaceSelection::SoftAp
        } else {
            InterfaceSelection::None
        });
    });
}

#[test]
fn a_bssid_is_matched_only_when_it_is_whole() {
    for (interface, bank) in [
        (Interface::Station, STATION),
        (Interface::AccessPoint, ACCESS_POINT),
        (Interface::Context2, Index::constant::<2>()),
        (Interface::Context3, Index::constant::<3>()),
    ] {
        same(
            |mac| mac.publish_bssid(interface, MacBssid::new(BSSID)),
            |mac| bssid(mac, bank, 0x3322_1102, 0x5544),
        );
    }
}

/// Thirty-one edges: four on each policy's filter, and five more where the policy
/// is an interface's.
#[test]
fn the_cold_policies_admit_no_interface() {
    same(
        |mac| mac.init_receive_policies(),
        |mac| {
            for (policy, soft_ap) in [
                (STATION, Some(false)),
                (ACCESS_POINT, Some(true)),
                (Index::constant::<2>(), Some(false)),
                (Index::constant::<3>(), None),
            ] {
                mac.words.modify_policy(policy, |w| {
                    w.set_receive_broadcast_check_bssid()
                        .set_receive_unicast_check_da();
                });
                mac.words.modify_policy(policy, |w| {
                    w.clear_receive_management_not_check_bssid();
                });
                mac.words.modify_policy(policy, |w| {
                    w.set_dump_unicast_check_da()
                        .set_dump_broadcast_check_bssid();
                });
                mac.words.modify_policy(policy, |w| {
                    w.clear_check_bssid()
                        .clear_dump_management_not_check_bssid();
                });
                let Some(soft_ap) = soft_ap else { continue };
                mac.words.modify_policy(policy, |w| {
                    w.clear_receive_management_not_check_bssid()
                        .clear_pass_beacon();
                });
                mac.words.modify_bssid_high(policy, |w| {
                    if soft_ap {
                        w.set_interface_is_soft_ap();
                    } else {
                        w.clear_interface_is_soft_ap();
                    }
                });
                mac.words.modify_policy(policy, |w| {
                    w.clear_dump_management_not_check_bssid();
                });
                admission(mac, policy, false);
            }
        },
    );
}

#[test]
fn a_station_s_policy_is_its_bssid_its_context_and_its_unicast_check() {
    for (mode, mode_two) in [
        (StationPolicyMode::Mode1, false),
        (StationPolicyMode::Mode2, true),
    ] {
        same(
            |mac| {
                mac.set_receive_policy(ReceivePolicy::Station {
                    bssid: MacBssid::new(BSSID),
                    mode,
                })
            },
            |mac| policy_six(mac, mode_two),
        );
    }
}

#[test]
fn a_station_s_link_is_the_first_mode_of_its_policy() {
    same(
        |mac| mac.receive_as_station(MacBssid::new(BSSID)),
        |mac| policy_six(mac, false),
    );
}

#[test]
fn a_scan_takes_the_second_mode_and_drops_the_unicast_check() {
    fn scan(mac: &mut Registers<'_>) {
        station_context(mac, true, true);
        unicast_check(mac, false);
    }
    same(|mac| mac.receive_as_scanning_station(), scan);
    same(
        |mac| mac.receive_as_scanning_station_of(MacBssid::new(BSSID)),
        |mac| {
            mac.publish_bssid(Interface::Station, MacBssid::new(BSSID));
            scan(mac);
        },
    );
}

#[test]
fn an_access_point_s_policy_is_its_address_twice_and_its_context_and_then_what_has_no_key() {
    for (keyless, told) in [(Keyless::Told, true), (Keyless::Dropped, false)] {
        same(
            |mac| {
                mac.set_receive_policy(ReceivePolicy::AccessPoint {
                    address: MacAddress::new(ACCESS_POINT_ADDRESS),
                    keyless,
                });
            },
            |mac| {
                policy_eight(mac);
                keyless_is(mac, told);
            },
        );
    }
}

/// Neither end touches the other's context or an address's octets, and each leaves its interface no
/// BSSID behind its closed match.
#[test]
fn each_interface_s_end_is_its_own() {
    same(
        |mac| mac.set_receive_policy(ReceivePolicy::StationDisabled),
        |mac| {
            station_context(mac, false, false);
            unicast_check(mac, false);
            no_bssid(mac, STATION);
        },
    );
    same(
        |mac| mac.set_receive_policy(ReceivePolicy::AccessPointDisabled),
        |mac| {
            access_point_context(mac, false);
            no_bssid(mac, ACCESS_POINT);
            keyless_is(mac, false);
        },
    );
}

/// The station's check ends after the access point's context: policy zero's order.
#[test]
fn both_ends_together_keep_the_order_of_policy_zero() {
    same(
        |mac| mac.disable_receive_policies(),
        |mac| {
            station_context(mac, false, false);
            access_point_context(mac, false);
            unicast_check(mac, false);
        },
    );
}

#[test]
fn a_station_beside_an_access_point_goes_first() {
    same(
        |mac| {
            mac.receive_as_station_and_access_point(StationAccessPointPlan {
                station_address: MacAddress::new(STATION_ADDRESS),
                station_bssid: MacBssid::new(BSSID),
                access_point_address: MacAddress::new(ACCESS_POINT_ADDRESS),
            });
        },
        |mac| {
            mac.publish_address(Interface::Station, MacAddress::new(STATION_ADDRESS));
            policy_six(mac, false);
            policy_eight(mac);
        },
    );
}
