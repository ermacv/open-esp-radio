//! Peer authentication, association, sequence spaces and closure.
//! Every method borrows the same service and peer storage; no second owner exists.

use super::{
    AccessPointClientLimit, AccessPointService, ApAssociationCapabilities,
    ApAssociationSecurityError, ApAssociationSecurityObservation, ApHandshake, ApMlmeAction,
    ApPeer, ApPeerBinding, ApPeerClose, ApPeerCloseKind, ApPeerPhase, ApSecurityPolicy,
    ApServiceError, LinkProtection, Pmk, Pmksa, RsnApStart, SppScope, management,
};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::management::AssociationId;
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;
use oer_protocols_ieee80211_wire::security::Pmkid;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_ieee80211_wire::status::StatusCode;

impl<'peers, S: SppScope> AccessPointService<'peers, S> {
    pub fn next_management_sequence(&mut self) -> SequenceNumber {
        self.management_sequence.take()
    }

    /// Consume the non-QoS data sequence space used by the initial EAPOL and
    /// legacy data path. Per-TID sequence spaces are introduced with QoS.
    pub fn next_data_sequence(&mut self) -> SequenceNumber {
        self.data_sequence.take()
    }

    pub const fn current_data_sequence(&self) -> SequenceNumber {
        self.data_sequence.peek()
    }

    /// Consume one per-peer/per-TID sequence for protected data or the
    /// bounded Open QoS A-MSDU path. Security mode does not partition the
    /// receiver's IEEE sequence space.
    pub fn next_qos_sequence(
        &mut self,
        peer: [u8; 6],
        tid: WmmUserPriority,
    ) -> Option<SequenceNumber> {
        let peer = self.checked_peer_mut(peer).ok()?;
        Some(tid.select_mut(&mut peer.qos_sequences).take())
    }

    /// Inspect a peer/TID sequence without consuming it during preflight.
    pub fn current_qos_sequence(
        &self,
        peer: [u8; 6],
        tid: WmmUserPriority,
    ) -> Option<SequenceNumber> {
        let peer = self.checked_peer(peer).ok()?;
        Some(tid.select(&peer.qos_sequences).peek())
    }

    pub fn authenticate_open(
        &mut self,
        peer: [u8; 6],
        now: oer_portable_time::Instant,
    ) -> Result<ApMlmeAction, ApServiceError> {
        let status = self.authenticate(peer, now)?;
        Ok(ApMlmeAction::AuthenticationResponse { peer, status })
    }

    /// Record `peer`'s accepted SAE exchange: the station is authenticated
    /// with its PMK, and the security association is cached for a later
    /// association to resume. Returns the status the station's slot allows.
    pub fn authenticate_sae(
        &mut self,
        peer: [u8; 6],
        pmk: Pmk,
        pmkid: Pmkid,
        now: oer_portable_time::Instant,
    ) -> Result<StatusCode, ApServiceError> {
        if self.security_policy() != ApSecurityPolicy::Wpa3Personal {
            return Err(ApServiceError::SecurityModeMismatch);
        }
        let status = self.authenticate(peer, now)?;
        self.storage_mut()
            .pmksa
            .insert(Pmksa::new(peer, (), pmk.duplicate(), pmkid));
        if status == StatusCode::SUCCESS {
            let existing = self.checked_peer_mut(peer)?;
            existing.pmk = Some(pmk);
            existing.pmkid = Some(pmkid);
        }
        Ok(status)
    }

    /// Give `peer` a fresh Authenticated entry, keeping the AID of an entry
    /// it already had.
    fn authenticate(
        &mut self,
        peer: [u8; 6],
        now: oer_portable_time::Instant,
    ) -> Result<StatusCode, ApServiceError> {
        let existing = self.peer_index(peer).is_some();
        if !existing && self.occupied_count() >= self.client_limit.get() {
            return Ok(StatusCode::DENIED_NO_MORE_STAS);
        }
        let generation = self
            .storage()
            .generation
            .checked_add(1)
            .ok_or(ApServiceError::GenerationExhausted)?;
        let storage = self.storage_mut();
        let Some(((entry, replay), slot_aid)) = storage
            .peers
            .iter_mut()
            .zip(&mut storage.management_replay)
            .zip((1..=u16::from(AccessPointClientLimit::MAX)).filter_map(AssociationId::new))
            .find(|((entry, _), _)| {
                if existing {
                    entry.as_ref().is_some_and(|entry| entry.address == peer)
                } else {
                    entry.is_none()
                }
            })
        else {
            return Ok(StatusCode::DENIED_NO_MORE_STAS);
        };
        let association_id = entry
            .as_ref()
            .map_or(slot_aid, |entry| entry.association_id);
        let replacement = ApPeer::authenticated(peer, association_id, generation, now)?;
        *entry = Some(replacement);
        *replay = management::ApManagementReplay::inactive();
        storage.generation = generation;
        self.revise_status();
        Ok(StatusCode::SUCCESS)
    }

    /// Admit an association into an RSN epoch. A WPA3 station uses the PMK of
    /// its accepted SAE exchange, or resumes a cached one by naming its
    /// PMKID; a station that names only unknown PMKIDs, or that neither
    /// authenticated by SAE nor names a PMKID, is refused with status 53.
    pub fn associate_rsn(
        &mut self,
        peer: [u8; 6],
        security: ApAssociationSecurityObservation<'_>,
        capabilities: ApAssociationCapabilities,
        authenticator_nonce: [u8; 32],
        initial_replay_counter: u64,
        now: oer_portable_time::Instant,
    ) -> Result<ApMlmeAction, ApServiceError> {
        if self.link_protection() != LinkProtection::Ccmp {
            return Err(ApServiceError::SecurityModeMismatch);
        }
        if self.checked_peer(peer)?.phase != ApPeerPhase::Authenticated {
            return Err(ApServiceError::WrongPeerPhase);
        }
        let policy = self.security_policy();
        let association_security = match if (security.information_elements
            == oer_protocols_ieee80211_wire::scan::ElementList::Truncated)
            || (security.legacy_wpa == oer_protocols_ieee80211_wire::scan::ElementPresence::Present)
        {
            Err(ApAssociationSecurityError::InvalidElements)
        } else {
            Self::validated_association_security(policy, security)
        } {
            Ok(admitted) => admitted,
            Err(error) => {
                error.peer_rejection()?;
                return Ok(ApMlmeAction::AssociationResponse {
                    peer,
                    status: StatusCode::INVALID_ELEMENT,
                    association_id: None,
                });
            }
        };
        let akm = association_security.association.akm.akm();
        let resumed = if policy == ApSecurityPolicy::Wpa3Personal {
            match self.resume_sae_pmk(
                peer,
                association_security
                    .element
                    .pmkids()
                    .map_err(ApServiceError::InvalidAssociationSecurity)?,
            )? {
                Some(resumed) => Some(resumed),
                None => {
                    return Ok(ApMlmeAction::AssociationResponse {
                        peer,
                        status: StatusCode::INVALID_PMKID,
                        association_id: None,
                    });
                }
            }
        } else {
            None
        };
        let association_security_binding = match &resumed {
            Some((pmk, _)) => {
                pmk.bind_association_security_ies(association_security.ies.as_bytes())
            }
            None => self
                .peer_pmk(peer)?
                .bind_association_security_ies(association_security.ies.as_bytes()),
        };
        let access_point = self.address;
        let inactive_timeout = self.inactive_timeout.duration();
        let existing = self.checked_peer_mut(peer)?;
        if capabilities.maximum_legacy_rate_500kbps == 0 {
            return Ok(ApMlmeAction::AssociationResponse {
                peer,
                status: StatusCode::DENIED_RATES,
                association_id: None,
            });
        }
        // The checked start is built straight into the holder's variant; the
        // language moves it there by value.
        existing.handshake = ApHandshake::Associated(RsnApStart::new(
            akm,
            Eui48::new(access_point),
            Eui48::new(peer),
            oer_protocols_ieee80211_wire::eapol::Nonce::new(authenticator_nonce),
            oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(initial_replay_counter),
            association_security_binding,
        )?);
        existing.phase = ApPeerPhase::Securing;
        if let Some((pmk, pmkid)) = resumed {
            existing.pmk = Some(pmk);
            existing.pmkid = Some(pmkid);
        }
        existing.maximum_legacy_rate_500kbps = capabilities.maximum_legacy_rate_500kbps;
        existing.preamble = capabilities.preamble;
        existing.ht = capabilities.ht;
        existing.qos = capabilities.qos;
        existing.last_activity = now;
        existing.deadline = now.saturating_add(inactive_timeout);
        let association_id = existing.association_id;
        self.revise_status();
        Ok(ApMlmeAction::AssociationResponse {
            peer,
            status: StatusCode::SUCCESS,
            association_id: Some(association_id),
        })
    }

    /// The PMK a WPA3 association of `peer` uses: of the listed PMKIDs, the
    /// first naming its current SAE association or a cached one, or its SAE
    /// association when it lists none.
    fn resume_sae_pmk(
        &self,
        peer: [u8; 6],
        mut pmkids: impl Iterator<Item = Pmkid>,
    ) -> Result<Option<(Pmk, Pmkid)>, ApServiceError> {
        if self.security_policy() != ApSecurityPolicy::Wpa3Personal {
            return Err(ApServiceError::SecurityModeMismatch);
        }
        let pmksa = &self.storage().pmksa;
        let existing = self.checked_peer(peer)?;
        let mut listed = false;
        let found = pmkids.find_map(|pmkid| {
            listed = true;
            if existing.pmkid == Some(pmkid) {
                existing.pmk.as_ref().map(|pmk| (pmk.duplicate(), pmkid))
            } else {
                pmksa
                    .find(peer, pmkid)
                    .map(|cached| (cached.pmk().duplicate(), pmkid))
            }
        });
        if found.is_some() || listed {
            return Ok(found);
        }
        Ok(existing
            .pmk
            .as_ref()
            .zip(existing.pmkid)
            .map(|(pmk, pmkid)| (pmk.duplicate(), pmkid)))
    }

    /// Admit an association into an explicitly Open AP epoch.
    ///
    /// An empty RSN body is the exact contract: a mixed or WPA-capable
    /// request is not silently downgraded. Authorization is immediate and no
    /// authenticator, PTK, GTK or hardware key owner is created.
    pub fn associate_open(
        &mut self,
        peer: [u8; 6],
        security: ApAssociationSecurityObservation<'_>,
        capabilities: ApAssociationCapabilities,
        now: oer_portable_time::Instant,
    ) -> Result<ApMlmeAction, ApServiceError> {
        if self.link_protection() != LinkProtection::Open {
            return Err(ApServiceError::SecurityModeMismatch);
        }
        let security_matches = self.matches_association_security(security)?;
        let inactive_timeout = self.inactive_timeout.duration();
        let existing = self.checked_peer_mut(peer)?;
        if existing.phase != ApPeerPhase::Authenticated {
            return Err(ApServiceError::WrongPeerPhase);
        }
        if !security_matches {
            return Ok(ApMlmeAction::AssociationResponse {
                peer,
                status: StatusCode::INVALID_ELEMENT,
                association_id: None,
            });
        }
        if capabilities.maximum_legacy_rate_500kbps == 0 {
            return Ok(ApMlmeAction::AssociationResponse {
                peer,
                status: StatusCode::DENIED_RATES,
                association_id: None,
            });
        }
        existing.phase = ApPeerPhase::Authorized;
        existing.handshake = ApHandshake::Absent;
        existing.maximum_legacy_rate_500kbps = capabilities.maximum_legacy_rate_500kbps;
        existing.preamble = capabilities.preamble;
        existing.ht = capabilities.ht;
        // Ordinary Open MSDUs retain the non-QoS sequence space. The bounded
        // A-MSDU owner uses this peer's independent QoS/TID-0 counter only
        // after validating HT and QoS support for both coalesced leases.
        existing.qos = capabilities.qos;
        existing.tx_block_ack.stop_all();
        existing.last_activity = now;
        existing.deadline = now.saturating_add(inactive_timeout);
        let association_id = existing.association_id;
        self.revise_status();
        Ok(ApMlmeAction::AssociationResponse {
            peer,
            status: StatusCode::SUCCESS,
            association_id: Some(association_id),
        })
    }

    pub fn observe_activity(
        &mut self,
        peer: [u8; 6],
        now: oer_portable_time::Instant,
    ) -> Result<(), ApServiceError> {
        let binding = self.bind_peer(peer).ok_or(ApServiceError::UnknownPeer)?;
        self.observe_bound_activity(binding, now)
    }

    /// Refresh activity through a generation-bound O(1) peer identity.
    ///
    /// The RX data path resolves a transmitter once and reuses this capability
    /// across an in-order burst. Slot reuse invalidates the binding before any
    /// replacement peer can inherit the previous activity deadline.
    pub fn observe_bound_activity(
        &mut self,
        binding: ApPeerBinding,
        now: oer_portable_time::Instant,
    ) -> Result<(), ApServiceError> {
        let inactive_timeout = self.inactive_timeout.duration();
        let existing = self
            .bound_peer_mut(binding)
            .ok_or(ApServiceError::UnknownPeer)?;
        if !matches!(
            existing.phase,
            ApPeerPhase::Securing | ApPeerPhase::Authorized
        ) {
            return Err(ApServiceError::WrongPeerPhase);
        }
        existing.last_activity = now;
        existing.deadline = now.saturating_add(inactive_timeout);
        Ok(())
    }

    /// Coalesced equivalent of [`Self::observe_bound_activity`] for admitted
    /// data frames whose only role is keeping an already-associated peer live.
    pub fn observe_bound_data_activity(
        &mut self,
        binding: ApPeerBinding,
        now: oer_portable_time::Instant,
    ) -> Result<(), ApServiceError> {
        let inactive_timeout = self.inactive_timeout.duration();
        let refresh_margin =
            oer_portable_time::Duration::from_micros(inactive_timeout.as_micros() / 2);
        let existing = self
            .bound_peer_mut(binding)
            .ok_or(ApServiceError::UnknownPeer)?;
        if !matches!(
            existing.phase,
            ApPeerPhase::Securing | ApPeerPhase::Authorized
        ) {
            return Err(ApServiceError::WrongPeerPhase);
        }
        if existing.deadline <= now.saturating_add(refresh_margin) {
            existing.last_activity = now;
            existing.deadline = now.saturating_add(inactive_timeout);
        }
        Ok(())
    }

    pub fn next_peer_deadline(&self) -> Option<oer_portable_time::Instant> {
        self.storage()
            .peers
            .iter()
            .flatten()
            .filter(|peer| peer.phase != ApPeerPhase::Closing)
            .map(|peer| peer.deadline)
            .min()
    }

    pub fn begin_due_peer_close(&mut self, now: oer_portable_time::Instant) -> Option<ApPeerClose> {
        let peer = self
            .storage_mut()
            .peers
            .iter_mut()
            .flatten()
            .find(|peer| peer.phase != ApPeerPhase::Closing && peer.deadline <= now)?;
        let was_associated = matches!(peer.phase, ApPeerPhase::Securing | ApPeerPhase::Authorized);
        let close = ApPeerClose {
            peer: peer.address,
            kind: if was_associated {
                ApPeerCloseKind::InactivityTimeout
            } else {
                ApPeerCloseKind::AuthenticationTimeout
            },
            was_associated,
            maximum_legacy_rate_500kbps: peer.maximum_legacy_rate_500kbps,
        };
        peer.phase = ApPeerPhase::Closing;
        self.revise_status();
        Some(close)
    }

    pub fn begin_wpa2_failure_close(
        &mut self,
        peer_address: [u8; 6],
    ) -> Result<ApPeerClose, ApServiceError> {
        let peer = self.checked_peer_mut(peer_address)?;
        if peer.phase != ApPeerPhase::Securing {
            return Err(ApServiceError::WrongPeerPhase);
        }
        peer.wpa2_retry.cancel();
        peer.wpa2_retry_alarm = None;
        let close = ApPeerClose {
            peer: peer.address,
            kind: ApPeerCloseKind::Wpa2HandshakeFailure,
            was_associated: true,
            maximum_legacy_rate_500kbps: peer.maximum_legacy_rate_500kbps,
        };
        peer.phase = ApPeerPhase::Closing;
        self.revise_status();
        Ok(close)
    }

    pub fn begin_stop_peer(&mut self) -> Option<ApPeerClose> {
        let peer = self
            .storage_mut()
            .peers
            .iter_mut()
            .flatten()
            .find(|peer| peer.phase != ApPeerPhase::Closing)?;
        let was_associated = matches!(peer.phase, ApPeerPhase::Securing | ApPeerPhase::Authorized);
        let close = ApPeerClose {
            peer: peer.address,
            kind: ApPeerCloseKind::AccessPointStop,
            was_associated,
            maximum_legacy_rate_500kbps: peer.maximum_legacy_rate_500kbps,
        };
        peer.phase = ApPeerPhase::Closing;
        self.revise_status();
        Some(close)
    }

    pub fn remove_peer(&mut self, peer: [u8; 6]) -> Result<ApMlmeAction, ApServiceError> {
        let storage = self.storage_mut();
        let (entry, replay) = storage
            .peers
            .iter_mut()
            .zip(&mut storage.management_replay)
            .find(|(entry, _)| entry.as_ref().is_some_and(|entry| entry.address == peer))
            .ok_or(ApServiceError::UnknownPeer)?;
        // Refuse exhaustion before releasing peer state or invalidating its binding.
        let generation = storage
            .generation
            .checked_add(1)
            .ok_or(ApServiceError::GenerationExhausted)?;
        *entry = None;
        *replay = management::ApManagementReplay::inactive();
        storage.generation = generation;
        self.revise_status();
        Ok(ApMlmeAction::PeerRemoved { peer })
    }
}
