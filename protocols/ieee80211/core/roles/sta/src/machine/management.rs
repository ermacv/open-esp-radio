//! PMF state owned by one association, separate from data replay frontiers.

use core::num::NonZeroU8;

use oer_portable_crypto_contracts_engine::random::{RandomRefused, RandomSource, draw};
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_core_security_rsn::{
    bip::BipReceiver,
    frames::RsnIgtk,
    sa_query::{
        RunningSaQuery, SaQueryDeadlineOverflow, SaQueryMatch, SaQueryNumbers, SaQueryStep,
    },
};
use oer_protocols_ieee80211_core_upper_mac::receive::Integrity;
use oer_protocols_ieee80211_wire::bip::MANAGEMENT_MIC_ELEMENT_LEN;
use oer_protocols_ieee80211_wire::channel_switch::{ChannelSwitch, parse_channel_switch_action};
use oer_protocols_ieee80211_wire::management::ReasonCodeField;
use oer_protocols_ieee80211_wire::status::ReasonCode;
use oer_protocols_ieee80211_wire::{
    address::{Bssid, OwnAddress},
    frame::ManagementSubtype,
    management::MANAGEMENT_HEADER_LEN,
    management_protection::SaQuery,
};

use super::{Management, StaDisconnectReason};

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

/// The access point did not answer an SA Query.
pub(super) struct SaQueryUnanswered;

/// Whether the station asks its access point about the association.
enum Query {
    Idle,
    /// Something asks for it, and it begins as its first Request can go, with this transaction: the
    /// standard counts its time from its beginning, and leaves that to the station (IEEE Std
    /// 802.11-2024, 11.13).
    Asked([u8; 4]),
    Running(RunningSaQuery),
    /// It runs, and the station is silent since then: its time stands still.
    Rests(RunningSaQuery, Instant),
}

/// All management events returned here were authenticated for this BSS.
pub(super) enum ManagementEvent {
    Disconnect(ReasonCode),
    Query(SaQuery),
    BlockAck(oer_protocols_ieee80211_wire::block_ack::frame::BlockAckAction),
    /// The network goes to another channel.
    Switch(ChannelSwitch),
}

pub(super) struct ManagementProtection {
    // The IGTK becomes usable at the corresponding group-install terminal.
    group: Option<BipReceiver>,
    query: Query,
    request: Option<oer_protocols_ieee80211_wire::management_protection::SaQueryTransaction>,
    response: Option<oer_protocols_ieee80211_wire::management_protection::SaQueryTransaction>,
}

impl ManagementProtection {
    pub(super) const fn new() -> Self {
        Self {
            group: None,
            query: Query::Idle,
            request: None,
            response: None,
        }
    }

    pub(super) fn install_igtk(&mut self, igtk: &RsnIgtk) {
        match &mut self.group {
            Some(group) => group.rekey(igtk),
            None => self.group = Some(BipReceiver::new(igtk)),
        }
    }

    /// A frame to the station alone counts when the port says by `integrity` that it was opened
    /// under the pairwise key. One to the group is verified here by its MIC element, on `engine`;
    /// a refusal drops the frame like a MIC failure.
    pub(super) fn receive<E: oer_portable_crypto_contracts_engine::block::Aes128Engine>(
        &mut self,
        engine: &mut E,
        integrity: Integrity,
        management: Management<'_>,
        local: OwnAddress,
        bssid: Bssid,
    ) -> Option<ManagementEvent> {
        let (header, frame) = (management.header(), management.frame());
        let disconnect = match management.subtype() {
            ManagementSubtype::Disassociation | ManagementSubtype::Deauthentication => true,
            ManagementSubtype::Action => false,
            _ => return None,
        };
        if !management.is_of(bssid)
            || (header.receiver() != local.get() && header.receiver() != Eui48::BROADCAST)
        {
            return None;
        }
        let group = header.receiver() == Eui48::BROADCAST;
        let body = if group {
            // BIP has a clear Protected bit and leaves the body in plaintext.
            if header.control().protected() {
                return None;
            }
            self.group.as_mut()?.verify(engine, frame).ok()?;
            frame
                .get(MANAGEMENT_HEADER_LEN..frame.len().checked_sub(MANAGEMENT_MIC_ELEMENT_LEN)?)?
        } else {
            integrity.management_body(header)?
        };
        if disconnect {
            let [lo, hi, ..] = *body else {
                return None;
            };
            let reason = ReasonCodeField::from_bytes([lo, hi]).code();
            return Some(ManagementEvent::Disconnect(reason));
        }
        // It goes to everybody (IEEE Std 802.11-2024, 11.8.8.1 and 11.9.1).
        if let Ok(Some(switch)) = parse_channel_switch_action(body) {
            return Some(ManagementEvent::Switch(switch));
        }
        // The other Actions that the station takes are of one station.
        if group {
            return None;
        }
        SaQuery::parse(body)
            .map(ManagementEvent::Query)
            .or_else(|| {
                oer_protocols_ieee80211_wire::block_ack::frame::parse_block_ack_action(body)
                    .map(ManagementEvent::BlockAck)
            })
    }

    /// The access point is to be asked about the association, with a transaction of `random`, as soon as
    /// a frame can go. What asks for it meanwhile, or while it runs, asks for the same.
    ///
    /// # Errors
    ///
    /// The link ends for this: `random` gave none.
    pub(super) fn start_query<R: RandomSource>(
        &mut self,
        random: &mut R,
    ) -> Result<(), StaDisconnectReason> {
        // A disconnect during a running procedure is ignored, as the vendor
        // ignores it.
        if let Query::Idle = self.query {
            let transaction =
                draw(random).map_err(|RandomRefused| StaDisconnectReason::NoRandom)?;
            self.query = Query::Asked(transaction);
        }
        Ok(())
    }

    /// The station is silent at `now`: a procedure that runs rests.
    pub(super) fn rests(&mut self, now: Instant) {
        if let Query::Running(query) = self.query {
            self.query = Query::Rests(query, now);
        }
    }

    /// The station is silent no more at `now`: the procedure goes on where it stood.
    pub(super) fn goes_on(&mut self, now: Instant) {
        if let Query::Rests(query, since) = self.query {
            self.query = Query::Running(query.delayed(now.saturating_duration_since(since)));
        }
    }

    /// The frame that goes now, since one can: an answer to the access point before a Request of the
    /// station's, the first of which begins the procedure.
    ///
    /// # Errors
    ///
    /// The link ends for this: the answer's deadline does not fit the clock.
    pub(super) fn turn(&mut self, now: Instant) -> Result<Option<SaQuery>, StaDisconnectReason> {
        if self.response.is_none()
            && let Query::Asked(transaction) = self.query
        {
            let query = RunningSaQuery::begin(now, transaction, &SA_QUERY)
                .map_err(|SaQueryDeadlineOverflow| StaDisconnectReason::DeadlineOverflow)?;
            self.request = Some(query.transaction());
            self.query = Query::Running(query);
        }
        Ok(self.pending())
    }

    pub(super) fn received_query(&mut self, query: SaQuery) {
        match query {
            SaQuery::Request { transaction } => {
                // One response place is reserved. Retransmissions coalesce;
                // additional received requests wait for the peer's retry.
                self.response.get_or_insert(transaction);
            }
            SaQuery::Response { transaction } => {
                if let Query::Running(query) | Query::Rests(query, _) = &self.query
                    && query.matches(transaction) == SaQueryMatch::Answered
                {
                    self.query = Query::Idle;
                    self.request = None;
                }
            }
        }
    }

    /// Advance the procedure to `now`: its next Request is owed, or it is over.
    ///
    /// # Errors
    ///
    /// The access point did not answer: the association is over.
    pub(super) fn advance(&mut self, now: Instant) -> Result<(), SaQueryUnanswered> {
        let Query::Running(query) = &mut self.query else {
            return Ok(());
        };
        // A Request that did not go yet is the next one. The procedure's time runs all the same.
        if self.request.is_some() {
            return if now >= query.timeout() {
                Err(SaQueryUnanswered)
            } else {
                Ok(())
            };
        }
        match query.step(now, &SA_QUERY) {
            SaQueryStep::Wait => {}
            SaQueryStep::Request(transaction) => self.request = Some(transaction),
            SaQueryStep::Unanswered => return Err(SaQueryUnanswered),
        }
        Ok(())
    }

    fn pending(&self) -> Option<SaQuery> {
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
