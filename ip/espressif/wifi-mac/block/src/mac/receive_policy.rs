//! What each interface's receive policy admits.
//!
//! The MAC has four receive policies. The first three are also the interface
//! contexts; the fourth is promiscuous reception's.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::Index;

use super::{Mac, MacAddress, MacBssid, interface_index};
use crate::registers::{
    address_high::RxPolicyEnable, bssid_high::AddressCheckEnable, bssid_low,
    dictionaries::Interface, policy, rx_error_dump_control::InterfaceSelection,
};

/// The interface of each receive policy at the cold start; the fourth has none.
const COLD_INTERFACES: [Option<Interface>; policy::COUNT] = [
    Some(Interface::Station),
    Some(Interface::AccessPoint),
    Some(Interface::Context2),
    None,
];

/// Whether an interface's control and management frames are admitted: one decision
/// that sets both its BSSID check and its receive-policy enable.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Admission {
    Admitted,
    Closed,
}

/// Whether a unicast frame's BSSID is checked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum UnicastBssidCheck {
    On,
    Off,
}

/// The two complete forms the vendor's `wifi_set_rx_policy(6)` chooses between by
/// a flag of its own (`g_ic + 0x74`), by its numbers. No evidence says what the
/// second is for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StationPolicyMode {
    /// Management frames pass the BSSID check, and beacons go the ordinary way.
    Mode1,
    /// Management frames are not checked for the BSSID, and beacons pass.
    Mode2,
}

/// What becomes of a protected frame to the access point whose key the MAC lacks. It acknowledges each either way.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Keyless {
    /// The MAC drops it.
    Dropped,
    /// Its first octets come, with a receive state of its own.
    Told,
}

/// What one interface receives.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReceivePolicy {
    /// The station's, of one BSS.
    Station {
        bssid: MacBssid,
        mode: StationPolicyMode,
    },
    /// The access point's, whose address is its BSSID.
    AccessPoint {
        address: MacAddress,
        keyless: Keyless,
    },
    /// The station receives nothing and has no BSSID. The access point's policy and
    /// both addresses stay.
    StationDisabled,
    /// The access point receives nothing and has no BSSID. The station's policy and
    /// both addresses stay.
    AccessPointDisabled,
}

/// A station and an access point at once, on one channel: the two interfaces'
/// policies together, and nothing of who has the channel or the beacons.
///
/// The station's mode is the first. The vendor's libraries write its selector in
/// two places, and both write zero, so no run of the vendor's showed the other
/// beside an access point.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StationAccessPointPlan {
    pub station_address: MacAddress,
    pub station_bssid: MacBssid,
    pub access_point_address: MacAddress,
}

impl<P: Placement> Mac<P> {
    /// Publish the BSSID of `interface` and let the MAC match it: matching off, the
    /// low word, the two high octets, matching on.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac.o]::hal_mac_set_bssid`, size `0x5a`.
    pub fn publish_bssid(&mut self, interface: Interface, bssid: MacBssid) {
        let bank = interface_index(interface);
        let words = &mut self.words;
        let (bytes_0_3, high) = bssid.words();
        words.modify_bssid_high(bank, |w| {
            w.set_address_check_enable(AddressCheckEnable::Disabled);
        });
        words.store_bssid_low(bank, bssid_low::Whole { bytes_0_3 });
        words.modify_bssid_high(bank, |w| {
            w.set_bssid_high(high);
        });
        words.modify_bssid_high(bank, |w| {
            w.set_address_check_enable(AddressCheckEnable::Enabled);
        });
    }

    /// Apply the complete four-queue cold policy transaction from `hal_init`.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac.o]::hal_init`,
    /// offsets `0x56..0x90`, and complete `hal_mac_rx_set_policy`.
    /// All 31 fresh-read RMW edges remain separate and in blob order.
    pub(crate) fn init_receive_policies(&mut self) {
        for (queue, interface) in Index::every().zip(COLD_INTERFACES) {
            self.words.modify_policy(queue, |w| {
                w.set_receive_broadcast_check_bssid()
                    .set_receive_unicast_check_da();
            });
            self.words.modify_policy(queue, |w| {
                w.clear_receive_management_not_check_bssid();
            });
            self.words.modify_policy(queue, |w| {
                w.set_dump_unicast_check_da()
                    .set_dump_broadcast_check_bssid();
            });
            self.words.modify_policy(queue, |w| {
                w.clear_check_bssid()
                    .clear_dump_management_not_check_bssid();
            });

            let Some(interface) = interface else {
                continue;
            };
            self.words.modify_policy(queue, |w| {
                w.clear_receive_management_not_check_bssid()
                    .clear_pass_beacon();
            });
            self.words.modify_bssid_high(queue, |w| match interface {
                Interface::AccessPoint => {
                    w.set_interface_is_soft_ap();
                }
                Interface::Station | Interface::Context2 | Interface::Context3 => {
                    w.clear_interface_is_soft_ap();
                }
            });
            self.words.modify_policy(queue, |w| {
                w.clear_dump_management_not_check_bssid();
            });
            self.words.modify_bssid_high(queue, |w| {
                w.set_address_check_enable(AddressCheckEnable::Disabled);
            });
            // The address leaves the receive policy, its octets stay: bit 16
            // cleared alone, the fourth argument zero.
            self.words
                .modify_address_high(interface_index(interface), |w| {
                    w.set_rx_policy_enable(RxPolicyEnable::Disabled);
                });
        }
    }

    /// Receive as a station of `bssid`: the station's policy.
    ///
    /// SOURCE(esp32s31): complete `libnet80211.a::wifi_set_rx_policy`, case six, which the
    /// vendor runs right before its first Authentication frame.
    pub fn receive_as_station(&mut self, bssid: MacBssid) {
        self.set_station_policy(bssid, StationPolicyMode::Mode1);
    }

    /// The station's policy: its BSSID, its context admitted, the BSSID of a unicast
    /// frame checked.
    ///
    /// SOURCE(esp32s31): `libnet80211.a[ieee80211_supplicant.o]::wifi_set_rx_policy`, case six
    /// at `.L272` through `.L279`; a station's authentication captured on hardware
    /// has the filter `0x0001_c387`. Its calls run against this, in both modes:
    /// `BLOB_LIBPP_RX_POLICY_RUN_20261228`.
    fn set_station_policy(&mut self, bssid: MacBssid, mode: StationPolicyMode) {
        self.publish_bssid(Interface::Station, bssid);
        self.set_receive_context(Interface::Station, mode, Admission::Admitted);
        self.check_station_unicast_bssid(UnicastBssidCheck::On);
    }

    /// The policy of a scan of a station without a network: the second mode, and a unicast
    /// frame's BSSID not checked, so that a Probe Response to the station reaches memory though
    /// its BSSID is none the station holds. The BSSID's words keep what they hold.
    ///
    /// SOURCE(esp32s31): `libnet80211.a[ieee80211_scan.o]::scan_start_handler` calls
    /// `wifi_set_rx_policy(3)`, whose case runs `ic_set_rx_policy(0, 2, 1, 1)` and
    /// `ic_set_rx_policy_ubssid_check(0, false)`. A stand run confirmed that the
    /// Probe Response reaches memory only with the dump check clear, and others that it does
    /// with the zeros of a start, with the broadcast address and with a network's in the
    /// BSSID's words: HW_WIFIMAC_SCAN_RULE_WITHOUT_A_BSSID_20261228.
    pub fn receive_as_scanning_station(&mut self) {
        self.set_receive_context(
            Interface::Station,
            StationPolicyMode::Mode2,
            Admission::Admitted,
        );
        self.check_station_unicast_bssid(UnicastBssidCheck::Off);
    }

    /// The same of a station of `bssid`, which it publishes first: a background scan away from
    /// its home channel; the visit home keeps the check. The vendor's scan leaves the BSSID to the
    /// rule before it; a rule of ours says all that it needs, since the one before it may be none.
    /// The pair is `scan-rule`.
    ///
    /// SOURCE(esp32s31): HW_WIFIMAC_SCAN_RULE_WITHOUT_A_BSSID_20261228.
    pub fn receive_as_scanning_station_of(&mut self, bssid: MacBssid) {
        self.publish_bssid(Interface::Station, bssid);
        self.receive_as_scanning_station();
    }

    /// The access point's address and BSSID, then its context admitted. Unlike the
    /// station's it touches no check of a unicast frame's BSSID.
    ///
    /// SOURCE(esp32s31): complete `libnet80211.a::wifi_set_rx_policy`, case eight, executed
    /// with `a0 = 8`: `ic_set_mac(1, ap)`, `ic_set_bssid(1, ap)` and
    /// `ic_set_rx_policy(1, 0, 1, 1)`. The three calls run against this:
    /// `BLOB_LIBPP_RX_POLICY_RUN_20261228`.
    fn set_access_point_policy(&mut self, address: MacAddress) {
        self.publish_address(Interface::AccessPoint, address);
        self.publish_bssid(Interface::AccessPoint, MacBssid::of_access_point(address));
        self.set_receive_context(
            Interface::AccessPoint,
            StationPolicyMode::Mode1,
            Admission::Admitted,
        );
    }

    /// Set what one interface receives.
    ///
    /// SOURCE(esp32s31): complete `libnet80211.a::wifi_set_rx_policy`, cases six, eight, two
    /// (`ic_set_rx_policy(0, 0, 0, 0)`, then `ic_set_rx_policy_ubssid_check(0,
    /// false)`) and nine (`ic_set_rx_policy(1, 0, 0, 0)` alone). An end takes the BSSID
    /// too, which is ours alone ([`Self::end_bssid`]).
    pub fn set_receive_policy(&mut self, policy: ReceivePolicy) {
        match policy {
            ReceivePolicy::Station { bssid, mode } => self.set_station_policy(bssid, mode),
            ReceivePolicy::AccessPoint { address, keyless } => {
                self.set_access_point_policy(address);
                self.set_keyless(keyless);
            }
            ReceivePolicy::StationDisabled => {
                self.close_receive_context(Interface::Station);
                self.check_station_unicast_bssid(UnicastBssidCheck::Off);
                self.end_bssid(Interface::Station);
            }
            ReceivePolicy::AccessPointDisabled => {
                self.close_receive_context(Interface::AccessPoint);
                self.end_bssid(Interface::AccessPoint);
                self.set_keyless(Keyless::Dropped);
            }
        }
    }

    /// Say what becomes of the access point's protected frames without a key: the access point's half of the MAC's
    /// dump of errors, its enable and then who it is for. The station's half stays off.
    ///
    /// **A departure from the vendor**, whose access point never sets it: he is deaf to a client that he has lost and that
    /// sends under its key alone. The owner's word, 2026-12-24. With it some ten damaged units a second come too, on channel 13.
    ///
    /// SOURCE(esp32s31): `HW_WIFIMAC_ERROR_DUMP_OF_A_STRANGER_20261224`; the two words as the complete
    /// `libpp.a[hal_debug.o]::dbg_dump_rx_errors` writes them, which nothing in the two libraries calls.
    fn set_keyless(&mut self, keyless: Keyless) {
        let told = keyless == Keyless::Told;
        self.words
            .modify_rx_error_dump(Index::constant::<1>(), |w| {
                w.assign_bb_error_code_enable(told);
            });
        self.words.modify_rx_error_dump_control(|w| {
            w.set_interface_selection(match keyless {
                Keyless::Told => InterfaceSelection::SoftAp,
                Keyless::Dropped => InterfaceSelection::None,
            });
        });
    }

    /// The BSSID of `interface` is none again, as the cold start leaves it. Its match is off already.
    ///
    /// The vendor leaves the last BSSID there, in both cases of
    /// [`Self::set_receive_policy`]; the end of a rule of ours leaves the words that a start begins
    /// from, by the owner's word of 2026-12-27.
    fn end_bssid(&mut self, interface: Interface) {
        let bank = interface_index(interface);
        let words = &mut self.words;
        let (bytes_0_3, high) = MacBssid::new([0; 6]).words();
        words.store_bssid_low(bank, bssid_low::Whole { bytes_0_3 });
        words.modify_bssid_high(bank, |w| {
            w.set_bssid_high(high);
        });
    }

    /// Neither interface receives: what policy zero does after its two addresses.
    /// The station's check ends after the access point's context.
    ///
    /// SOURCE(esp32s31): complete `libnet80211.a::wifi_set_rx_policy`, case zero:
    /// `ic_set_rx_policy(0, 0, 0, 0)`, `ic_set_rx_policy(1, 0, 0, 0)`, then
    /// `ic_set_rx_policy_ubssid_check(0, false)`.
    pub fn disable_receive_policies(&mut self) {
        // REDUNDANT: eight of these ten changes, all but the end of each address's
        // match. After the cold start they write what stands already: the
        // preparation run over a journal of zeros and over one of ones. Whether a
        // write of the standing value has an effect of its own is not known, and so
        // they stay.
        self.close_receive_context(Interface::Station);
        self.close_receive_context(Interface::AccessPoint);
        // REDUNDANT: both changes, where the block's reset leaves the policy's word
        // zero: the same run over zeros. That the reset does was not read on a board,
        // and so they stay.
        self.check_station_unicast_bssid(UnicastBssidCheck::Off);
    }

    /// Receive as a station and an access point at once: the station's address and
    /// policy, then the access point's.
    pub fn receive_as_station_and_access_point(&mut self, plan: StationAccessPointPlan) {
        self.publish_address(Interface::Station, plan.station_address);
        self.set_station_policy(plan.station_bssid, StationPolicyMode::Mode1);
        self.set_access_point_policy(plan.access_point_address);
    }

    /// `ic_set_rx_policy(interface, 0, 0, 0)`.
    fn close_receive_context(&mut self, interface: Interface) {
        self.set_receive_context(interface, StationPolicyMode::Mode1, Admission::Closed);
    }

    /// `ic_set_rx_policy(interface, mode, control, management)`: five fresh-read
    /// RMW edges in blob order. `mode` is the vendor's 0 or 2; `admission` its last
    /// two arguments, which it always gives alike.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac.o]::hal_mac_rx_set_policy`.
    fn set_receive_context(
        &mut self,
        interface: Interface,
        mode: StationPolicyMode,
        admission: Admission,
    ) {
        let bank = interface_index(interface);
        let unchecked = mode == StationPolicyMode::Mode2;
        let (address_check, rx_policy) = match admission {
            Admission::Admitted => (AddressCheckEnable::Enabled, RxPolicyEnable::Enabled),
            Admission::Closed => (AddressCheckEnable::Disabled, RxPolicyEnable::Disabled),
        };
        self.words.modify_policy(bank, |w| {
            w.assign_receive_management_not_check_bssid(unchecked)
                .assign_pass_beacon(unchecked);
        });
        self.words.modify_bssid_high(bank, |w| {
            w.assign_interface_is_soft_ap(interface == Interface::AccessPoint);
        });
        self.words.modify_policy(bank, |w| {
            w.clear_dump_management_not_check_bssid();
        });
        self.words.modify_bssid_high(bank, |w| {
            w.set_address_check_enable(address_check);
        });
        self.words.modify_address_high(bank, |w| {
            w.set_rx_policy_enable(rx_policy);
        });
    }

    /// `ic_set_rx_policy_ubssid_check(0, check)`: the receive check, then the dump
    /// check, as two ordered RMWs.
    ///
    /// SOURCE(esp32s31): `libpp.a[if_hwctrl.o]::ic_set_rx_policy_ubssid_check` and
    /// `libpp.a[hal_mac.o]::hal_mac_set_rxq_policy`.
    fn check_station_unicast_bssid(&mut self, check: UnicastBssidCheck) {
        let station = interface_index(Interface::Station);
        let on = check == UnicastBssidCheck::On;
        self.words.modify_policy(station, |w| {
            w.assign_receive_unicast_check_bssid(on);
        });
        self.words.modify_policy(station, |w| {
            w.assign_dump_unicast_check_bssid(on);
        });
    }
}

#[cfg(test)]
mod tests;
