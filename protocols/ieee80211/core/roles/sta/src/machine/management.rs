//! PMF state owned by one association, separate from data replay frontiers.

use oer_portable_crypto_contracts_engine::random::{RandomRefused, RandomSource, draw};
use oer_portable_time_values::Instant;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_core_security_rsn::{
    bip::BipReceiver,
    frames::{RsnBigtk, RsnIgtk},
    sa_query::{RunningSaQuery, SaQueryMatch, SaQueryNumbers, SaQueryStep},
};
use oer_protocols_ieee80211_core_upper_mac::receive::Integrity;
use oer_protocols_ieee80211_wire::bip::{IgtkKeyId, MANAGEMENT_MIC_ELEMENT_LEN};
use oer_protocols_ieee80211_wire::channel_switch::{ChannelSwitch, parse_channel_switch_action};
use oer_protocols_ieee80211_wire::color_change::ColorChange;
use oer_protocols_ieee80211_wire::management::ReasonCodeField;
use oer_protocols_ieee80211_wire::spectrum::{DialogToken, SpectrumRequest};
use oer_protocols_ieee80211_wire::status::ReasonCode;
use oer_protocols_ieee80211_wire::transition::transition_request;
use oer_protocols_ieee80211_wire::{
    address::{Bssid, OwnAddress},
    frame::ManagementSubtype,
    management::MANAGEMENT_HEADER_LEN,
    management_protection::{SaQuery, SaQueryTransaction},
};

use super::beacons::Beacons;
use super::{Management, StaDisconnectReason};

/// The access point did not answer an SA Query.
pub(super) struct SaQueryUnanswered;

/// The station's own Request, while a procedure of it runs.
#[derive(Clone, Copy)]
enum Request {
    /// It is to go, as a frame can: the procedure's present transaction.
    Owed,
    /// It went, and the next is not due.
    Went,
}

/// The answer to the access point's Request. There is a place for one: a repeat of it asks for the same, and another
/// that comes meanwhile waits for the peer's retry.
enum Answer {
    Nothing,
    Owed(SaQueryTransaction),
}

/// The frames to the group.
enum Group {
    /// The access point gave no IGTK yet: none is believed.
    Unverified,
    Verified(BipReceiver<IgtkKeyId>),
}

/// Whether the station asks its access point about the association.
enum Query {
    Idle,
    /// Something asks for it, and it begins as its first Request can go, with this transaction: the
    /// standard counts its time from its beginning, and leaves that to the station (IEEE Std
    /// 802.11-2024, 11.13).
    Asked([u8; 4]),
    Running(RunningSaQuery, Request),
    /// It runs, and the station is silent since then: its time stands still.
    Rests(RunningSaQuery, Request, Instant),
}

/// All management events returned here were authenticated for this BSS.
pub(super) enum ManagementEvent<'f> {
    Disconnect(ReasonCode),
    Query(SaQuery),
    BlockAck(oer_protocols_ieee80211_wire::block_ack::frame::BlockAckAction),
    /// The network goes to another channel.
    Switch(ChannelSwitch),
    /// It goes to another color.
    Color(ColorChange),
    /// The access point asks of the station's power or of its channel.
    Spectrum(SpectrumRequest<'f>),
    /// The access point would have the station, and it alone, in another network: the request's number.
    SentAway(DialogToken),
}

pub(super) struct ManagementProtection {
    // The IGTK becomes usable at the corresponding group-install terminal.
    group: Group,
    pub(super) beacons: Beacons,
    query: Query,
    answer: Answer,
}

impl ManagementProtection {
    pub(super) const fn new() -> Self {
        Self {
            group: Group::Unverified,
            beacons: Beacons::Open,
            query: Query::Idle,
            answer: Answer::Nothing,
        }
    }

    /// Take the keys of a group handshake: the IGTK, which takes the place of the one before, and the BIGTK,
    /// which goes beside it.
    pub(super) fn install(&mut self, igtk: Option<&RsnIgtk>, bigtk: Option<&RsnBigtk>) {
        match (&mut self.group, igtk) {
            (Group::Verified(group), Some(igtk)) => group.rekey(igtk),
            (Group::Unverified, Some(igtk)) => self.group = Group::Verified(BipReceiver::new(igtk)),
            (_, None) => {}
        }
        if let Some(bigtk) = bigtk {
            self.beacons.install(bigtk);
        }
    }

    /// A frame to the station alone counts when the port says by `integrity` that it was opened
    /// under the pairwise key. One to the group is verified here by its MIC element, on `engine`;
    /// a refusal drops the frame like a MIC failure.
    pub(super) fn receive<'f, E: oer_portable_crypto_contracts_engine::block::Aes128Engine>(
        &mut self,
        engine: &mut E,
        integrity: Integrity,
        management: Management<'f>,
        local: OwnAddress,
        bssid: Bssid,
    ) -> Option<ManagementEvent<'f>> {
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
            let Group::Verified(keys) = &mut self.group else {
                return None;
            };
            keys.verify(engine, frame).ok()?;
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
        if let Some(change) = ColorChange::of_action(body) {
            return Some(ManagementEvent::Color(change));
        }
        // It may go to everybody too (11.8.7).
        if let Some(request) = SpectrumRequest::parse(body) {
            return Some(ManagementEvent::Spectrum(request));
        }
        // The other Actions that the station takes are of one station.
        if group {
            return None;
        }
        SaQuery::parse(body)
            .map(ManagementEvent::Query)
            .or_else(|| transition_request(body).map(ManagementEvent::SentAway))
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
        if let Query::Running(query, request) = self.query {
            self.query = Query::Rests(query, request, now);
        }
    }

    /// The station is silent no more at `now`: the procedure goes on where it stood.
    pub(super) fn goes_on(&mut self, now: Instant) {
        if let Query::Rests(query, request, since) = self.query {
            let query = query.delayed(now.saturating_duration_since(since));
            self.query = Query::Running(query, request);
        }
    }

    /// The frame that goes now, since one can: an answer to the access point before a Request of the
    /// station's, the first of which begins the procedure.
    pub(super) fn turn(&mut self, now: Instant, numbers: &SaQueryNumbers) -> Option<SaQuery> {
        if let Answer::Nothing = self.answer
            && let Query::Asked(transaction) = self.query
        {
            let query = RunningSaQuery::begin(now, transaction, numbers);
            self.query = Query::Running(query, Request::Owed);
        }
        self.pending()
    }

    /// Whether `query` is the access point's answer to the station's.
    pub(super) fn received_query(&mut self, query: SaQuery) -> SaQueryMatch {
        match query {
            SaQuery::Request { transaction } => {
                if let Answer::Nothing = self.answer {
                    self.answer = Answer::Owed(transaction);
                }
                SaQueryMatch::Another
            }
            SaQuery::Response { transaction } => {
                if let Query::Running(query, _) | Query::Rests(query, ..) = &self.query
                    && query.matches(transaction) == SaQueryMatch::Answered
                {
                    self.query = Query::Idle;
                    return SaQueryMatch::Answered;
                }
                SaQueryMatch::Another
            }
        }
    }

    /// Advance the procedure to `now`: its next Request is owed, or it is over.
    ///
    /// # Errors
    ///
    /// The access point did not answer: the association is over.
    pub(super) fn advance(
        &mut self,
        now: Instant,
        numbers: &SaQueryNumbers,
    ) -> Result<(), SaQueryUnanswered> {
        let Query::Running(query, request) = &mut self.query else {
            return Ok(());
        };
        // A Request that did not go yet is the next one. The procedure's time runs all the same.
        if let Request::Owed = request {
            return if now >= query.timeout() {
                Err(SaQueryUnanswered)
            } else {
                Ok(())
            };
        }
        match query.step(now, numbers) {
            SaQueryStep::Wait => {}
            // The procedure keeps its transaction, by which the Request is made.
            SaQueryStep::Request(_) => *request = Request::Owed,
            SaQueryStep::Unanswered => return Err(SaQueryUnanswered),
        }
        Ok(())
    }

    /// Whether a procedure goes on, or an answer is owed.
    pub(super) const fn is_busy(&self) -> bool {
        !matches!((&self.answer, &self.query), (Answer::Nothing, Query::Idle))
    }

    fn pending(&self) -> Option<SaQuery> {
        match (&self.answer, &self.query) {
            (Answer::Owed(transaction), _) => Some(SaQuery::Response {
                transaction: *transaction,
            }),
            (
                Answer::Nothing,
                Query::Running(query, Request::Owed) | Query::Rests(query, Request::Owed, _),
            ) => Some(SaQuery::Request {
                transaction: query.transaction(),
            }),
            (Answer::Nothing, _) => None,
        }
    }

    pub(super) fn submitted(&mut self, query: SaQuery) {
        match query {
            SaQuery::Request { .. } => {
                if let Query::Running(_, request) | Query::Rests(_, request, _) = &mut self.query {
                    *request = Request::Went;
                }
            }
            SaQuery::Response { .. } => self.answer = Answer::Nothing,
        }
    }

    pub(super) fn deadline(&self, room: super::SendRoom) -> Option<Instant> {
        let Query::Running(query, request) = &self.query else {
            return None;
        };
        // A pending request waits for its frame's end. Its absolute timeout
        // still runs; an elapsed retry must not keep the service ready-spinning.
        Some(
            if matches!(request, Request::Owed) || room == super::SendRoom::Blocked {
                query.timeout()
            } else {
                query.next_deadline()
            },
        )
    }
}
