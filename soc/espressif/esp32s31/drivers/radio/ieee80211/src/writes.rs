//! What the port writes into the MAC for a link and for an interface: its keys, its receive
//! agreements, its receive rule and what it does with sealed frames.
//!
//! The contract's places say which key and which agreement there is, so nothing here can refuse.
//! [`LinkWrites`] keeps of an interface what a later write or a received frame depends on: its rule,
//! its cipher and how many keys it has. The MAC is lent to each write.
//!
//! An interface's cipher has one word, written with its rule and again with each of its keys, as
//! the vendor writes it. It goes back to none with the last key of an interface whose rule is off,
//! or with the rule of one that has no key: so it changes under no key, and under no frame that a
//! key seals.
//!
//! | Whose agreement | Place | Bank |
//! |---|---|---|
//! | the station's | 0 to 7 | the ordinary one's 0 to 7 |
//! | the access point's | 0 to 7 | the second one's 0 to 7 |
//!
//! SOURCE(esp32s31): the complete `ampdu_rx_start.constprop.0` of `libnet80211`'s `ieee80211_ht.o`,
//! `esp32-wifi-lib@5ac14987`, takes an access point's agreement an entry of the second bank first
//! (`ampdu_alloc_extra_softap_rx_ba_index`, eight), then one of the ordinary bank's 4 to 7; a
//! station's has 0 to 3 of the ordinary bank alone (`ampdu_alloc_rx_ba_index`). Ours gives the
//! station the ordinary bank whole, since the access point has a bank of its own.

use oer_ip_espressif_wifi_mac_block::registers::entry_peer_control;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::{Index, Length, bits::U32};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AgreementAt, ChainKey, Ieee80211Capabilities, InterfaceProtection, ReceiveFilter, ReceiveRule,
    Receives, RxCryptoStatus, RxHead, RxHeader, StationReceive, SupportedBlockAck, VifRole,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_wire::{ccmp::GroupKeyId, security::Spp};
use oer_soc_espressif_esp32s31_hal::{
    radio::ieee80211::{
        mac::WifiMacHal,
        registers::{
            MacCcmpKeyIdentity, MacCryptoInterface, MacExtraSoftApRxBlockAckEntryIndex,
            MacInterfaceCipher, MacPlacement, MacRxBlockAckEntryIndex,
            MacRxBlockAckStartingSequence, MacRxBlockAckTid, MacRxBlockAckWindow, MacSppMode,
        },
    },
    types::MacInterface,
};

use crate::{
    staged::Asked,
    transmit::entries::{self, BANK},
};

const ORDINARY: [MacRxBlockAckEntryIndex; BANK] = {
    let mut bank = [match MacRxBlockAckEntryIndex::new(0) {
        Some(entry) => entry,
        None => panic!("the bank has an entry"),
    }; BANK];
    let mut rest: &mut [MacRxBlockAckEntryIndex] = &mut bank;
    let mut next = 0;
    while let [entry, after @ ..] = rest {
        *entry = match MacRxBlockAckEntryIndex::new(next) {
            Some(entry) => entry,
            None => panic!("the bank has the entry"),
        };
        next = next.saturating_add(1);
        rest = after;
    }
    bank
};

const SECOND: [MacExtraSoftApRxBlockAckEntryIndex; BANK] = {
    let mut bank = [match MacExtraSoftApRxBlockAckEntryIndex::new(0) {
        Some(entry) => entry,
        None => panic!("the bank has an entry"),
    }; BANK];
    let mut rest: &mut [MacExtraSoftApRxBlockAckEntryIndex] = &mut bank;
    let mut next = 0;
    while let [entry, after @ ..] = rest {
        *entry = match MacExtraSoftApRxBlockAckEntryIndex::new(next) {
            Some(entry) => entry,
            None => panic!("the bank has the entry"),
        };
        next = next.saturating_add(1);
        rest = after;
    }
    bank
};

/// The window that the MAC is given for every agreement, whatever was agreed: the reorder of the
/// engine keeps the agreed one. The standard's recipient has the smaller of 64 and the agreed size
/// (IEEE Std 802.11-2020, 10.25.6.3). The two differ for a peer alone that sends past its window:
/// its frame is acknowledged, and moves the window of the reorder.
///
/// SOURCE(esp32s31): `libnet80211[ieee80211_ht.o]::ht_recv_action_ba_addba_request` of
/// `esp32-wifi-lib@66c5b501` passes 64 to `ic_add_rx_ba` and `ic_add_extra_softap_rx_ba`
/// (`+0x356`), beside the window that it answers.
const WINDOW: MacRxBlockAckWindow = match MacRxBlockAckWindow::new(64) {
    Some(window) => window,
    None => panic!("the MAC has the window"),
};

/// The most keys an interface has: a key for each entry of the table.
const KEYS: usize = entry_peer_control::COUNT;

/// An interface's receive rule, as the port narrows what the MAC passes to it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Rule {
    Off,
    /// The interface has this address, and receives by these rules: those of a BSS in `bssid`,
    /// when it is in one.
    Set {
        address: Eui48,
        bssid: Option<Eui48>,
        filter: ReceiveFilter,
    },
}

/// The longest that a frame runs on the air: 3 839 octets, the longest MPDU, at 1 Mb/s, and its
/// long preamble and header, rounded up.
///
/// The hardware takes a key as a frame begins (`HW_RX_KEY_TAKEN_AS_THE_FRAME_BEGINS_20261223`), so
/// one that began before a key's removal lands this long after it at the most.
const LONGEST_FRAME: Duration = Duration::from_millis(31);

/// Whether a frame that lies before the rounds may have been verified under a key that is gone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Keys {
    /// None may: no key was removed since the port read its queue down to empty.
    Settled,
    /// A key was removed since the last round opened.
    Removed,
    /// One was, before this instant.
    Since(Instant),
}

impl Keys {
    /// A round opened at `now`.
    fn opened(&mut self, now: Instant) {
        if *self == Self::Removed {
            *self = Self::Since(now);
        }
    }

    /// The queue was read down to empty by the round that opened at `now`.
    fn emptied(&mut self, now: Instant) {
        if let Self::Since(removed) = *self
            && now
                .checked_duration_since(removed)
                .is_some_and(|since| since > LONGEST_FRAME)
        {
            *self = Self::Settled;
        }
    }
}

/// What the MAC holds of one interface.
#[derive(Clone, Copy, Debug)]
struct Interface {
    rule: Rule,
    cipher: MacInterfaceCipher,
    keys: Length<KEYS>,
    pairwise: Keys,
    group: Keys,
}

impl Interface {
    const COLD: Self = Self {
        rule: Rule::Off,
        cipher: MacInterfaceCipher::Bypass,
        keys: Length::ZERO,
        pairwise: Keys::Settled,
        group: Keys::Settled,
    };

    /// Whose removal is of the kind of `at`.
    const fn removed(&mut self, at: ChainKey) -> &mut Keys {
        match at {
            ChainKey::Pairwise(_) => &mut self.pairwise,
            ChainKey::Group(_) => &mut self.group,
        }
    }

    /// Whether the interface's rule asks for `head`.
    fn asks(&self, head: &RxHead) -> Asked {
        let Rule::Set {
            address,
            bssid,
            filter,
        } = self.rule
        else {
            return Asked::ByNone;
        };
        let by = ReceiveRule::admitting(head, address, bssid);
        match filter.intersection(by).is_empty() {
            false => Asked::For,
            true => Asked::ByNone,
        }
    }
}

/// The MAC's names of the interface of `role`.
const fn of(role: VifRole) -> (MacInterface, MacCryptoInterface) {
    match role {
        VifRole::Station => (MacInterface::Station, MacCryptoInterface::Station),
        VifRole::AccessPoint => (MacInterface::AccessPoint, MacCryptoInterface::AccessPoint),
    }
}

const fn cipher_of(protection: InterfaceProtection) -> MacInterfaceCipher {
    match protection {
        InterfaceProtection::Open => MacInterfaceCipher::Bypass,
        InterfaceProtection::Ccmp128(Spp::Negotiated) => {
            MacInterfaceCipher::Ccmp(MacSppMode::Authenticated)
        }
        InterfaceProtection::Ccmp128(Spp::NotNegotiated) => {
            MacInterfaceCipher::Ccmp(MacSppMode::Unauthenticated)
        }
    }
}

/// The port's writes for its interfaces' links, and what it keeps of them. It is as the MAC's
/// block is after its reset: a run begins with a new one.
#[derive(Debug)]
pub struct LinkWrites {
    station: Interface,
    access_point: Interface,
}

impl Default for LinkWrites {
    fn default() -> Self {
        Self::new()
    }
}

impl LinkWrites {
    /// Of a MAC that its reset left without a key, a rule or an agreement.
    pub const fn new() -> Self {
        Self {
            station: Interface::COLD,
            access_point: Interface::COLD,
        }
    }

    const fn interface(&mut self, role: VifRole) -> &mut Interface {
        match role {
            VifRole::Station => &mut self.station,
            VifRole::AccessPoint => &mut self.access_point,
        }
    }

    /// Whether an interface's rule asks for the frame `head`: the MAC passes more than the rules
    /// say.
    pub fn asks(&self, head: &RxHead) -> Asked {
        match (self.station.asks(head), self.access_point.asks(head)) {
            (Asked::ByNone, Asked::ByNone) => Asked::ByNone,
            (Asked::For, _) | (_, Asked::For) => Asked::For,
        }
    }

    /// A round opened at `now`.
    pub fn round_opened(&mut self, now: Instant) {
        for interface in [&mut self.station, &mut self.access_point] {
            interface.pairwise.opened(now);
            interface.group.opened(now);
        }
    }

    /// The round that opened at `now` read the port's queue down to empty.
    pub fn round_emptied(&mut self, now: Instant) {
        for interface in [&mut self.station, &mut self.access_point] {
            interface.pairwise.emptied(now);
            interface.group.emptied(now);
        }
    }

    /// What a checked MIC of the frame `header` says of the keys installed now: that a key of its
    /// kind and its interface was removed lately is all that is known, and the frame is said to be
    /// an earlier key's then, as the contract asks of a port that cannot tell. A key that is
    /// installed where none was removed makes no frame doubtful: nothing was verified before it.
    pub fn verified(&self, header: &RxHeader) -> RxCryptoStatus {
        let group = IndividualAddress::new(header.receiver).is_none();
        let of = |interface: &Interface| {
            let addressed = match interface.rule {
                Rule::Off => return Keys::Settled,
                Rule::Set { address, bssid, .. } => {
                    header.receiver == address || group && bssid == Some(header.transmitter)
                }
            };
            match (addressed, group) {
                (false, _) => Keys::Settled,
                (true, true) => interface.group,
                (true, false) => interface.pairwise,
            }
        };
        match (of(&self.station), of(&self.access_point)) {
            (Keys::Settled, Keys::Settled) => RxCryptoStatus::DecryptedAndIntegrityVerified,
            _ => RxCryptoStatus::VerifiedUnderAnEarlierKey,
        }
    }

    /// Install `key`, a pairwise one of `peer`, at the empty place `at` of the interface of `role`.
    pub fn install_pairwise<M: MacPlacement>(
        &mut self,
        mac: &mut WifiMacHal<'_, M>,
        (role, at): (VifRole, ChainKey),
        peer: IndividualAddress,
        key: &Ccmp128Key,
    ) {
        let peer = peer.get().octets();
        self.install(mac, (role, at), MacCcmpKeyIdentity::Pairwise { peer }, key);
    }

    /// Install `key`, a group one under `key_id`, at the empty place `at` of the interface of
    /// `role`.
    pub fn install_group<M: MacPlacement>(
        &mut self,
        mac: &mut WifiMacHal<'_, M>,
        (role, at): (VifRole, ChainKey),
        key_id: GroupKeyId,
        key: &Ccmp128Key,
    ) {
        let key_id = U32::field::<0>(u32::from(key_id.get()));
        // Outside a BSS a station has no other address. The MAC does not compare it
        // (`HW_WIFIMAC_GROUP_KEY_BY_KEY_ID_20261224`): the BSSID is the vendor's value.
        //
        // SOURCE(esp32s31): `libpp[hal_crypto.o]::hal_crypto_set_key_entry` writes the address it
        // is handed. ESP-IDF@4d80c1b2 hands a station's group key the BSSID (`rsn_supp/wpa.c`)
        // and an access point's the broadcast address (`ap/wpa_auth.c`,
        // `wpa_group_config_group_keys`).
        let address = match (role, self.interface(role).rule) {
            (
                VifRole::Station,
                Rule::Set {
                    bssid: Some(bssid), ..
                },
            ) => bssid,
            (VifRole::Station, Rule::Set { bssid: None, .. } | Rule::Off)
            | (VifRole::AccessPoint, _) => Eui48::BROADCAST,
        };
        let identity = MacCcmpKeyIdentity::Group {
            address: address.octets(),
            key_id,
        };
        self.install(mac, (role, at), identity, key);
    }

    fn install<M: MacPlacement>(
        &mut self,
        mac: &mut WifiMacHal<'_, M>,
        (role, at): (VifRole, ChainKey),
        identity: MacCcmpKeyIdentity,
        key: &Ccmp128Key,
    ) {
        let (_, crypto) = of(role);
        let interface = self.interface(role);
        interface.keys = interface.keys.increment();
        mac.install_ccmp_entry(
            crypto,
            entries::entry(role, at),
            identity,
            key.as_bytes(),
            interface.cipher,
        );
    }

    /// Remove the key at the place `at` of the interface of `role`.
    pub fn remove_key<M: MacPlacement>(
        &mut self,
        mac: &mut WifiMacHal<'_, M>,
        role: VifRole,
        at: ChainKey,
    ) {
        mac.clear_ccmp_entry(entries::entry(role, at));
        let interface = self.interface(role);
        interface.keys = interface.keys.decrement();
        *interface.removed(at) = Keys::Removed;
        if interface.rule == Rule::Off {
            self.end_cipher(mac, role);
        }
    }

    /// The cipher of an interface whose rule is off ends with its last key.
    fn end_cipher<M: MacPlacement>(&mut self, mac: &mut WifiMacHal<'_, M>, role: VifRole) {
        let interface = self.interface(role);
        if interface.keys == Length::ZERO && interface.cipher != MacInterfaceCipher::Bypass {
            interface.cipher = MacInterfaceCipher::Bypass;
            mac.bypass_crypto(of(role).1);
        }
    }

    /// Set the rule of the interface of `role`, which is off: its address, what it receives and
    /// its protection.
    pub fn set_receive<K: Ieee80211Capabilities, M: MacPlacement>(
        &mut self,
        mac: &mut WifiMacHal<'_, M>,
        role: VifRole,
        address: IndividualAddress,
        (rule, protection): (Receives<K>, InterfaceProtection),
    ) {
        let address = address.get();
        self.protect(mac, role, protection);
        if role == VifRole::Station {
            // The access point's address is written with its policy.
            mac.program_interface_address(MacInterface::Station, address.octets());
        }
        self.receive(mac, role, address, rule);
    }

    /// Change the rule of the interface of `role`, which is set, and its protection.
    pub fn change_receive<K: Ieee80211Capabilities, M: MacPlacement>(
        &mut self,
        mac: &mut WifiMacHal<'_, M>,
        role: VifRole,
        (rule, protection): (Receives<K>, InterfaceProtection),
    ) {
        self.protect(mac, role, protection);
        if let Rule::Set { address, .. } = self.interface(role).rule {
            self.receive(mac, role, address, rule);
        }
    }

    /// The interface receives by `rule`.
    fn receive<K: Ieee80211Capabilities, M: MacPlacement>(
        &mut self,
        mac: &mut WifiMacHal<'_, M>,
        role: VifRole,
        address: Eui48,
        rule: Receives<K>,
    ) {
        let (bssid, filter) = match rule {
            Receives::Station(StationReceive::OtherBssManagement) => {
                mac.configure_station_scan_policy(Eui48::BROADCAST.octets());
                (None, ReceiveRule::OtherBssManagement.set())
            }
            Receives::Station(StationReceive::Bss { bssid, filter }) => {
                let (bssid, filter) = (bssid.get(), filter.get());
                if filter.contains(ReceiveRule::OtherBssManagement) {
                    mac.configure_station_scan_policy(bssid.octets());
                } else {
                    mac.configure_station_receive_policy(bssid.octets());
                }
                (Some(bssid), filter)
            }
            Receives::AccessPoint(access_point) => {
                // This policy passes the Probe Requests to everybody too.
                //
                // SOURCE(esp32s31): HW_WIFIMAC_ACCESS_POINT_GETS_PROBE_REQUESTS_20261225.
                mac.configure_access_point_receive_policy(address.octets());
                (Some(address), access_point.filter.get())
            }
        };
        self.interface(role).rule = Rule::Set {
            address,
            bssid,
            filter,
        };
    }

    /// The interface's protection is `protection` from now on: its word is written as it changes,
    /// while it has no key.
    fn protect<M: MacPlacement>(
        &mut self,
        mac: &mut WifiMacHal<'_, M>,
        role: VifRole,
        protection: InterfaceProtection,
    ) {
        let cipher = cipher_of(protection);
        let interface = self.interface(role);
        if interface.cipher == cipher {
            return;
        }
        interface.cipher = cipher;
        match cipher {
            MacInterfaceCipher::Bypass => mac.bypass_crypto(of(role).1),
            MacInterfaceCipher::Ccmp(spp) => mac.configure_ccmp_association(of(role).1, spp),
        }
    }

    /// End the rule of the interface of `role`: it receives nothing, and its address answers
    /// nobody. Its cipher goes with it, or with the last of its keys.
    pub fn end_receive<M: MacPlacement>(&mut self, mac: &mut WifiMacHal<'_, M>, role: VifRole) {
        match role {
            VifRole::Station => mac.disable_station_receive_policy(),
            VifRole::AccessPoint => mac.disable_access_point_receive_policy(),
        }
        self.interface(role).rule = Rule::Off;
        self.end_cipher(mac, role);
    }
}

/// Add `agreement` at the empty place `at` of the interface of `role`.
pub fn add_agreement<K: Ieee80211Capabilities, M: MacPlacement>(
    mac: &mut WifiMacHal<'_, M>,
    role: VifRole,
    at: AgreementAt,
    agreement: &SupportedBlockAck<K>,
) {
    let (peer, tid, start, _) = agreement.get();
    let peer = peer.get().octets();
    let tid = MacRxBlockAckTid::from_bits(U32::field::<0>(u32::from(tid.get())));
    let start = MacRxBlockAckStartingSequence::from_bits(U32::field::<0>(u32::from(start.get())));
    let at: Index<BANK> = at.of();
    let interface = of(role).0;
    match role {
        VifRole::Station => {
            mac.program_rx_block_ack_entry(at.read(&ORDINARY), interface, peer, tid, start, WINDOW);
        }
        VifRole::AccessPoint => mac.program_extra_softap_rx_block_ack_entry(
            at.read(&SECOND),
            interface,
            peer,
            tid,
            start,
            WINDOW,
        ),
    }
}

/// End the agreement at the place `at` of the interface of `role`.
pub fn end_agreement<M: MacPlacement>(mac: &mut WifiMacHal<'_, M>, role: VifRole, at: AgreementAt) {
    let at: Index<BANK> = at.of();
    match role {
        VifRole::Station => mac.delete_rx_block_ack_entry(at.read(&ORDINARY)),
        VifRole::AccessPoint => mac.delete_extra_softap_rx_block_ack_entry(at.read(&SECOND)),
    }
}

#[cfg(test)]
mod tests;
