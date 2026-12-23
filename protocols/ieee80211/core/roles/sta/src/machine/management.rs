//! PMF state owned by one association, separate from data replay frontiers.

use core::num::NonZeroU8;

use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_security_rsn::{
    bip::BipReceiver,
    frames::RsnIgtk,
    management_ccmp::ManagementCcmpReceiver,
    sa_query::{
        RunningSaQuery, SaQueryDeadlineOverflow, SaQueryMatch, SaQueryNumbers, SaQueryStep,
    },
};
use oer_protocols_ieee80211_wire::bip::MANAGEMENT_MIC_ELEMENT_LEN;
use oer_protocols_ieee80211_wire::management::ReasonCodeField;
use oer_protocols_ieee80211_wire::status::ReasonCode;
use oer_protocols_ieee80211_wire::{
    address::{Bssid, OwnAddress},
    frame::{DecodedHeader, ManagementSubtype},
    management::MANAGEMENT_HEADER_LEN,
    management_protection::SaQuery,
};

/// The station's SA Query: the vendor's 200 ms retry timer, its one-shot
/// 1024 ms timeout, and the ten Requests after which a retry ends the
/// association; with these timers the timeout comes first.
///
/// SOURCE(esp32s31): complete pinned `libnet80211.a[ieee80211_sta.o]::
/// sta_try_sa_query_process` and `sta_sa_query_process_timeout`.
const SA_QUERY: SaQueryNumbers = SaQueryNumbers {
    retry: Duration::from_millis(200),
    timeout: Duration::from_millis(1_024),
    requests: match NonZeroU8::new(10) {
        Some(requests) => requests,
        None => panic!("ten is not zero"),
    },
};

/// Whether the station asks its access point about the association.
enum Query {
    Idle,
    Running(RunningSaQuery),
}

/// All management events returned here were authenticated for this BSS.
pub(super) enum ManagementEvent {
    Disconnect(ReasonCode),
    Query(SaQuery),
    BlockAck(oer_protocols_ieee80211_wire::block_ack::frame::BlockAckAction),
}

pub(super) struct ManagementProtection {
    individual: ManagementCcmpReceiver,
    // The IGTK becomes usable at the corresponding group-install terminal.
    group: Option<BipReceiver>,
    query: Query,
    request: Option<oer_protocols_ieee80211_wire::management_protection::SaQueryTransaction>,
    response: Option<oer_protocols_ieee80211_wire::management_protection::SaQueryTransaction>,
}

impl ManagementProtection {
    pub(super) fn new(temporal_key: Ccmp128Key) -> Self {
        Self {
            individual: ManagementCcmpReceiver::new(temporal_key),
            group: None,
            query: Query::Idle,
            request: None,
            response: None,
        }
    }

    /// The pairwise key is replaced by `temporal_key`, for which the frames of
    /// the old one are refused from now on. The group's key and the queries
    /// under way stay.
    pub(super) fn renew(&mut self, temporal_key: Ccmp128Key) {
        self.individual = ManagementCcmpReceiver::new(temporal_key);
    }

    pub(super) fn install_igtk(&mut self, igtk: &RsnIgtk) {
        match &mut self.group {
            Some(group) => group.rekey(igtk),
            None => self.group = Some(BipReceiver::new(igtk)),
        }
    }

    /// Metadata claiming integrity never bypasses CCMP/BIP verification,
    /// which runs on `engine`; a refusal drops the frame like a MIC failure.
    pub(super) fn receive<E: oer_portable_crypto_contracts_engine::block::Aes128Engine>(
        &mut self,
        engine: &mut E,
        frame: &[u8],
        local: OwnAddress,
        bssid: Bssid,
    ) -> Option<ManagementEvent> {
        let header = DecodedHeader::decode(frame)?;
        let control = header.control();
        let fields = control.fields();
        let disconnect = fields.is_management(ManagementSubtype::Disassociation)
            || fields.is_management(ManagementSubtype::Deauthentication);
        let action = fields.is_management(ManagementSubtype::Action);
        if !(disconnect || action)
            || control.ds() != 0
            || control.more_fragments()
            || header.sequence_control().fragment() != 0
            || header.ht_control().is_some()
            || (header.receiver() != local.get() && header.receiver() != Eui48::BROADCAST)
            || header.transmitter() != bssid.get()
            || header.address3() != bssid.get()
        {
            return None;
        }
        let group = header.receiver() == Eui48::BROADCAST;
        // All management events this machine handles fit in this bounded copy:
        // disconnect (26 + protection), SA Query (28 + protection),
        // ADDBA (33 + protection) and DELBA (30 + protection).
        let mut copied = [0; 96];
        let body = if group {
            // BIP has a clear Protected bit and leaves the body in plaintext.
            if control.protected() {
                return None;
            }
            self.group.as_mut()?.verify(engine, frame).ok()?;
            frame
                .get(MANAGEMENT_HEADER_LEN..frame.len().checked_sub(MANAGEMENT_MIC_ELEMENT_LEN)?)?
        } else {
            let copied = copied.get_mut(..frame.len())?;
            for (destination, source) in copied.iter_mut().zip(frame) {
                *destination = *source;
            }
            self.individual.open(engine, copied).ok()?
        };
        match (disconnect, action) {
            (true, _) => {
                let [lo, hi, ..] = *body else {
                    return None;
                };
                Some(ManagementEvent::Disconnect(
                    ReasonCodeField::from_bytes([lo, hi]).code(),
                ))
            }
            (_, true) if !group => SaQuery::parse(body)
                .map(ManagementEvent::Query)
                .or_else(|| {
                    oer_protocols_ieee80211_wire::block_ack::frame::parse_block_ack_action(body)
                        .map(ManagementEvent::BlockAck)
                }),
            _ => None,
        }
    }

    pub(super) fn start_query(
        &mut self,
        now: Instant,
        nonce: impl FnOnce() -> [u8; 32],
    ) -> Result<(), SaQueryDeadlineOverflow> {
        // A disconnect during a running procedure is ignored, as the vendor
        // ignores it.
        if let Query::Idle = self.query {
            let [a, b, c, d, ..] = nonce();
            let query = RunningSaQuery::begin(now, [a, b, c, d], &SA_QUERY)?;
            self.request = Some(query.transaction());
            self.query = Query::Running(query);
        }
        Ok(())
    }

    pub(super) fn received_query(&mut self, query: SaQuery) {
        match query {
            SaQuery::Request { transaction } => {
                // One response place is reserved. Retransmissions coalesce;
                // additional received requests wait for the peer's retry.
                self.response.get_or_insert(transaction);
            }
            SaQuery::Response { transaction } => {
                if let Query::Running(query) = &self.query
                    && query.matches(transaction) == SaQueryMatch::Answered
                {
                    self.query = Query::Idle;
                    self.request = None;
                }
            }
        }
    }

    pub(super) fn timed_out(&self, now: Instant) -> bool {
        match &self.query {
            Query::Idle => false,
            Query::Running(query) => now >= query.timeout(),
        }
    }

    pub(super) fn pending(&mut self, now: Instant) -> Option<SaQuery> {
        if self.request.is_none()
            && let Query::Running(query) = &mut self.query
        {
            match query.step(now, &SA_QUERY) {
                SaQueryStep::Wait => {}
                SaQueryStep::Request(transaction) => self.request = Some(transaction),
                SaQueryStep::Unanswered => self.query = Query::Idle,
            }
        }
        self.response
            .map(|transaction| SaQuery::Response { transaction })
            .or_else(|| {
                self.request
                    .map(|transaction| SaQuery::Request { transaction })
            })
    }

    pub(super) fn submitted(&mut self, query: SaQuery) {
        match query {
            SaQuery::Request { .. } => self.request = None,
            SaQuery::Response { .. } => self.response = None,
        }
    }

    pub(super) fn deadline(&self, room: super::SendRoom) -> Option<Instant> {
        let Query::Running(query) = &self.query else {
            return None;
        };
        // A pending request waits for its frame's end. Its absolute timeout
        // still runs; an elapsed retry must not keep the service ready-spinning.
        Some(
            if self.request.is_some() || room == super::SendRoom::Blocked {
                query.timeout()
            } else {
                query.next_deadline()
            },
        )
    }
}
