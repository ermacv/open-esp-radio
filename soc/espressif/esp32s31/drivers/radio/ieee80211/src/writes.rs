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

use crate::client::OpenMac;
use crate::places::MacPlaces;
use oer_ip_espressif_modem_pwr_block::{MAC_TIME_RATE, MacTime};
use oer_ip_espressif_wifi_mac_block::registers::dictionaries::Interface as MacInterface;
use oer_ip_espressif_wifi_mac_block::{
    Keyless, MacAddress, MacBssid, MacCcmpKeyIdentity, MacCryptoInterface, MacHeTid,
    MacInterfaceCipher, MacRxAgreementIndex, MacRxAgreementWindow, ReceivePolicy,
    registers::{
        dictionaries::{SppAmsdu, TriggerBasedTid},
        entry_peer_control,
    },
};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::{Length, bits::U32};
use oer_portable_values_counter::{Reading, Ticks};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AgreementAt, ChainKey, Ieee80211Capabilities, InterfaceProtection, ReceiveFilter, ReceiveRule,
    Receives, RxCryptoStatus, RxHead, RxHeader, StationReceive, SupportedBlockAck, VifRole,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_wire::multiple_bssid::NamedBss;
use oer_protocols_ieee80211_wire::qos::Tid;
use oer_protocols_ieee80211_wire::{ccmp::GroupKeyId, security::Spp};

use crate::{staged::Asked, transmit::entries};

/// The window that the MAC is given for every agreement, whatever was agreed: the reorder of the
/// engine keeps the agreed one. The standard's recipient has the smaller of 64 and the agreed size
/// (IEEE Std 802.11-2024, 10.25.6.3). The two differ for a peer alone that sends past its window:
/// its frame is acknowledged, and moves the window of the reorder.
///
/// SOURCE(esp32s31): `libnet80211[ieee80211_ht.o]::ht_recv_action_ba_addba_request` of
/// `esp32-wifi-lib@66c5b501` passes 64 to `ic_add_rx_ba` and `ic_add_extra_softap_rx_ba`
/// (`+0x356`), beside the window that it answers.
const WINDOW: MacRxAgreementWindow = match MacRxAgreementWindow::new(U32::constant::<64>()) {
    Some(window) => window,
    None => panic!("a window is not zero"),
};

/// The most keys an interface has: a key for each entry of the table.
const KEYS: usize = entry_peer_control::COUNT;

/// An interface's receive rule, as the port narrows what the MAC passes to it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Rule {
    Off,
    /// The interface has this address, and receives by these rules: those of a BSS in `bss`,
    /// when it is in one.
    Set {
        address: Eui48,
        bss: Option<NamedBss>,
        filter: ReceiveFilter,
    },
}

/// The longest that a frame runs on the air: 3 839 octets, the longest MPDU, at 1 Mb/s, and its
/// long preamble and header, rounded up.
///
/// The hardware takes a key as a frame begins (`HW_RX_KEY_TAKEN_AS_THE_FRAME_BEGINS_20261223`), so
/// one that began before a key's removal lands this long after it at the most.
const LONGEST_FRAME: Ticks<MacTime> =
    match MAC_TIME_RATE.ticks_up(Duration::from_millis(31)).narrow() {
        Some(ticks) => ticks,
        None => panic!("a frame is shorter than the counter's turn"),
    };

/// What stands between a frame that the MAC opened and the keys that are installed now.
#[derive(Clone, Copy, Debug)]
enum Keys {
    /// No key was removed whose frame may lie before the rounds yet.
    Settled,
    /// One was, the last of them before this reading.
    Removed(Reading<MacTime>),
}

impl Keys {
    /// Whether a frame that began at `began`, and landed before `now`, may be a removed key's:
    /// it is unless it began behind the reading. The two are spans from the reading, modulo the
    /// counter's turn, and nothing is widened.
    ///
    /// An 802.11b frame has no time of its own: its header keeps the start of the last PPDU of
    /// another format, never later than its own. So behind a removal one of the present key's may be
    /// told as the earlier key's and be lost, though it was acknowledged, until a PPDU of another
    /// format is on the air or the doubt ends. The reverse needs a time that stood for a whole turn,
    /// some 71 minutes, and no PPDU of another format in them.
    /// SOURCE(esp32s31): HW_WIFIMAC_RX_TIME_IS_A_PPDU_S_START_20261225.
    fn opened(self, began: Reading<MacTime>, now: Reading<MacTime>) -> bool {
        match self {
            Self::Settled => false,
            Self::Removed(at) => {
                let behind = began.since(at);
                behind.is_zero() || !now.since(at).reaches(behind)
            }
        }
    }

    /// The queue was read down to empty by a round that began at `began`.
    fn emptied(&mut self, began: Reading<MacTime>) {
        if let Self::Removed(at) = *self
            && !LONGEST_FRAME.reaches(began.since(at))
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
    #[optimize(speed)] fn asks(&self, head: &RxHead) -> Asked {
        let Rule::Set {
            address,
            ref bss,
            filter,
        } = self.rule
        else {
            return Asked::ByNone;
        };
        let by = ReceiveRule::admitting(head, address, bss.as_ref());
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
            MacInterfaceCipher::Ccmp(SppAmsdu::Authenticated)
        }
        InterfaceProtection::Ccmp128(Spp::NotNegotiated) => {
            MacInterfaceCipher::Ccmp(SppAmsdu::Unauthenticated)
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
    #[optimize(speed)] pub fn asks(&self, head: &RxHead) -> Asked {
        match (self.station.asks(head), self.access_point.asks(head)) {
            (Asked::ByNone, Asked::ByNone) => Asked::ByNone,
            (Asked::For, _) | (_, Asked::For) => Asked::For,
        }
    }

    const fn removals(&self) -> [Keys; 4] {
        let Self {
            station,
            access_point,
        } = self;
        [
            station.pairwise,
            station.group,
            access_point.pairwise,
            access_point.group,
        ]
    }

    /// The MAC's time, by `now`, where a round's beginning is asked for: while a removed key's frame
    /// may lie before the rounds ([`Self::round_emptied`]).
    #[optimize(speed)] pub fn round_begins(&self, now: impl FnOnce() -> Reading<MacTime>) -> Option<Reading<MacTime>> {
        self.removals()
            .iter()
            .any(|keys| matches!(keys, Keys::Removed(_)))
            .then(now)
    }

    /// The round that began at `began` read the port's queue down to empty.
    pub fn round_emptied(&mut self, began: Reading<MacTime>) {
        for interface in [&mut self.station, &mut self.access_point] {
            interface.pairwise.emptied(began);
            interface.group.emptied(began);
        }
    }

    /// What a checked MIC of the frame `header`, which began at `began`, says of the keys installed
    /// now: it is an earlier key's where it began before the last removal of a key of its kind and
    /// its interface. The hardware takes a key as a frame begins
    /// (`HW_RX_KEY_TAKEN_AS_THE_FRAME_BEGINS_20261223`). `now` reads the MAC's time, and only behind
    /// a removal.
    pub fn verified(
        &self,
        (header, began): (&RxHeader, Reading<MacTime>),
        now: impl FnOnce() -> Reading<MacTime>,
    ) -> RxCryptoStatus {
        let group = IndividualAddress::new(header.receiver).is_none();
        let of = |interface: &Interface| {
            let addressed = match interface.rule {
                Rule::Off => return Keys::Settled,
                Rule::Set {
                    address, ref bss, ..
                } => {
                    let sends = |bss: &NamedBss| bss.bssid().get() == header.transmitter;
                    header.receiver == address || group && bss.as_ref().is_some_and(sends)
                }
            };
            match (addressed, group) {
                (false, _) => Keys::Settled,
                (true, true) => interface.group,
                (true, false) => interface.pairwise,
            }
        };
        let earlier = match (of(&self.station), of(&self.access_point)) {
            (Keys::Settled, Keys::Settled) => false,
            (station, access_point) => {
                let now = now();
                station.opened(began, now) || access_point.opened(began, now)
            }
        };
        if earlier {
            RxCryptoStatus::VerifiedUnderAnEarlierKey
        } else {
            RxCryptoStatus::DecryptedAndIntegrityVerified
        }
    }

    /// Install `key`, a pairwise one of `peer`, at the empty place `at` of the interface of `role`.
    pub fn install_pairwise<M: MacPlaces>(
        &mut self,
        mac: &mut OpenMac<M>,
        (role, at): (VifRole, ChainKey),
        peer: IndividualAddress,
        key: &Ccmp128Key,
    ) {
        let peer = MacAddress::new(peer.get().octets());
        self.install(mac, (role, at), MacCcmpKeyIdentity::Pairwise { peer }, key);
    }

    /// Install `key`, a group one under `key_id`, at the empty place `at` of the interface of
    /// `role`.
    pub fn install_group<M: MacPlaces>(
        &mut self,
        mac: &mut OpenMac<M>,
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
            (VifRole::Station, Rule::Set { bss: Some(bss), .. }) => bss.bssid().get(),
            (VifRole::Station, Rule::Set { bss: None, .. } | Rule::Off)
            | (VifRole::AccessPoint, _) => Eui48::BROADCAST,
        };
        let identity = MacCcmpKeyIdentity::Group {
            address: MacAddress::new(address.octets()),
            key_id,
        };
        self.install(mac, (role, at), identity, key);
    }

    fn install<M: MacPlaces>(
        &mut self,
        mac: &mut OpenMac<M>,
        (role, at): (VifRole, ChainKey),
        identity: MacCcmpKeyIdentity,
        key: &Ccmp128Key,
    ) {
        let (_, crypto) = of(role);
        let interface = self.interface(role);
        interface.keys = interface.keys.increment();
        mac.mac_mut().install_ccmp_entry(
            crypto,
            entries::entry(role, at),
            identity,
            key.as_bytes(),
            interface.cipher,
        );
    }

    /// Remove the key at the place `at` of the interface of `role`.
    pub fn remove_key<M: MacPlaces>(&mut self, mac: &mut OpenMac<M>, role: VifRole, at: ChainKey) {
        mac.mac_mut().clear_ccmp_entry(entries::entry(role, at));
        let interface = self.interface(role);
        interface.keys = interface.keys.decrement();
        // Read behind the write: a frame that began under the key began no later.
        *interface.removed(at) = Keys::Removed(mac.mac_local_time());
        if interface.rule == Rule::Off {
            self.end_cipher(mac, role);
        }
    }

    /// The cipher of an interface whose rule is off ends with its last key.
    fn end_cipher<M: MacPlaces>(&mut self, mac: &mut OpenMac<M>, role: VifRole) {
        let interface = self.interface(role);
        if interface.keys == Length::ZERO && interface.cipher != MacInterfaceCipher::Bypass {
            interface.cipher = MacInterfaceCipher::Bypass;
            mac.mac_mut().bypass_crypto(of(role).1);
        }
    }

    /// Set the rule of the interface of `role`, which is off: its address, what it receives and
    /// its protection.
    pub fn set_receive<K: Ieee80211Capabilities, M: MacPlaces>(
        &mut self,
        mac: &mut OpenMac<M>,
        role: VifRole,
        address: IndividualAddress,
        (rule, protection): (Receives<K>, InterfaceProtection),
    ) {
        let address = address.get();
        self.protect(mac, role, protection);
        if role == VifRole::Station {
            // The access point's address is written with its policy.
            mac.mac_mut()
                .publish_address(MacInterface::Station, MacAddress::new(address.octets()));
        }
        self.receive(mac, role, address, rule);
    }

    /// Change the rule of the interface of `role`, which is set, and its protection.
    pub fn change_receive<K: Ieee80211Capabilities, M: MacPlaces>(
        &mut self,
        mac: &mut OpenMac<M>,
        role: VifRole,
        (rule, protection): (Receives<K>, InterfaceProtection),
    ) {
        self.protect(mac, role, protection);
        if let Rule::Set { address, .. } = self.interface(role).rule {
            self.receive(mac, role, address, rule);
        }
    }

    /// The interface receives by `rule`.
    fn receive<K: Ieee80211Capabilities, M: MacPlaces>(
        &mut self,
        mac: &mut OpenMac<M>,
        role: VifRole,
        address: Eui48,
        rule: Receives<K>,
    ) {
        let (bss, filter) = match rule {
            Receives::Station(StationReceive::OtherBssManagement) => {
                mac.mac_mut().receive_as_scanning_station();
                (None, ReceiveRule::OtherBssManagement.set())
            }
            Receives::Station(StationReceive::Bss { network, filter }) => {
                let (bssid, filter) = (network.bssid().get(), filter.get());
                if filter.contains(ReceiveRule::OtherBssManagement) {
                    mac.mac_mut()
                        .receive_as_scanning_station_of(MacBssid::new(bssid.octets()));
                } else {
                    mac.mac_mut()
                        .receive_as_station(MacBssid::new(bssid.octets()));
                }
                (Some(network), filter)
            }
            Receives::AccessPoint(access_point) => {
                let filter = access_point.filter.get();
                let keyless = if filter.contains(ReceiveRule::Keyless) {
                    Keyless::Told
                } else {
                    Keyless::Dropped
                };
                // This policy passes the Probe Requests to everybody too.
                //
                // SOURCE(esp32s31): HW_WIFIMAC_ACCESS_POINT_GETS_PROBE_REQUESTS_20261225.
                mac.mac_mut()
                    .set_receive_policy(ReceivePolicy::AccessPoint {
                        address: MacAddress::new(address.octets()),
                        keyless,
                    });
                let own = IndividualAddress::new(address).and_then(NamedBss::alone);
                (own, filter)
            }
        };
        self.interface(role).rule = Rule::Set {
            address,
            bss,
            filter,
        };
    }

    /// The interface's protection is `protection` from now on: its word is written as it changes,
    /// while it has no key.
    fn protect<M: MacPlaces>(
        &mut self,
        mac: &mut OpenMac<M>,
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
            MacInterfaceCipher::Bypass => mac.mac_mut().bypass_crypto(of(role).1),
            MacInterfaceCipher::Ccmp(spp) => {
                mac.mac_mut().configure_ccmp_association(of(role).1, spp)
            }
        }
    }

    /// End the rule of the interface of `role`: it receives nothing, and its address answers
    /// nobody. Its cipher goes with it, or with the last of its keys.
    pub fn end_receive<M: MacPlaces>(&mut self, mac: &mut OpenMac<M>, role: VifRole) {
        match role {
            VifRole::Station => mac
                .mac_mut()
                .set_receive_policy(ReceivePolicy::StationDisabled),
            VifRole::AccessPoint => mac
                .mac_mut()
                .set_receive_policy(ReceivePolicy::AccessPointDisabled),
        }
        self.interface(role).rule = Rule::Off;
        self.end_cipher(mac, role);
    }
}

/// Add `agreement` at the empty place `at` of the interface of `role`.
///
/// The window that it begins with is the MAC's from here on, in either bank: it moves with the frames
/// and with a BlockAckReq, whose BlockAck says so, and asks no write for it.
///
/// A station's MAC counts the traffic identifier from here on, behind the entry, so that it answers an
/// MU-BAR for it: the Trigger asks the recipient for its BlockAck, and the recipient shall answer
/// (IEEE Std 802.11-2024, 26.4.5). The vendor counts an identifier for the agreement by which the
/// station transmits, on an HE link alone. A station joined by HT has no identifier of its own in the
/// MAC and answers no Trigger with it either, so the link is not asked. An access point asks and is
/// not asked.
///
/// SOURCE(esp32s31): HW_WIFIMAC_RX_AGREEMENT_MOVES_WITH_A_REQUEST_20261225;
/// HW_WIFIMAC_TRIGGER_ANSWERS_20261224; HW_WIFIMAC_TRIGGER_TID_OF_HT_IS_SILENT_20261227.
pub fn add_agreement<K: Ieee80211Capabilities, M: MacPlaces>(
    mac: &mut OpenMac<M>,
    role: VifRole,
    at: AgreementAt,
    agreement: &SupportedBlockAck<K>,
) {
    let (peer, tid, start, _) = agreement.get();
    let peer = MacAddress::new(peer.get().octets());
    let counted = counted(tid);
    let tid = U32::field::<0>(u32::from(tid.get()));
    let start = U32::field::<0>(u32::from(start.get()));
    let at: MacRxAgreementIndex = at.of();
    let interface = of(role).0;
    match role {
        VifRole::Station => {
            mac.mac_mut()
                .program_rx_block_ack_entry(at, interface, peer, tid, start, WINDOW);
            mac.mac_mut()
                .set_he_trigger_based_tid(counted, TriggerBasedTid::Enabled);
        }
        VifRole::AccessPoint => mac
            .mac_mut()
            .program_extra_softap_rx_block_ack_entry(at, interface, peer, tid, start, WINDOW),
    }
}

/// An agreement's traffic identifier among the MAC's eight, which are all that it has agreements for.
fn counted(tid: Tid) -> MacHeTid {
    MacHeTid::residue(usize::from(tid.get()))
}

/// End the agreement of `tid` at the place `at` of the interface of `role`: a station's MAC counts the
/// identifier no more, then the entry goes.
pub fn end_agreement<M: MacPlaces>(mac: &mut OpenMac<M>, role: VifRole, at: AgreementAt, tid: Tid) {
    let at: MacRxAgreementIndex = at.of();
    match role {
        VifRole::Station => {
            mac.mac_mut()
                .set_he_trigger_based_tid(counted(tid), TriggerBasedTid::Disabled);
            mac.mac_mut().delete_rx_block_ack_entry(at);
        }
        VifRole::AccessPoint => mac.mac_mut().delete_extra_softap_rx_block_ack_entry(at),
    }
}

#[cfg(test)]
mod tests;
