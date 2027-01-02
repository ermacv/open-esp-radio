//! Who is admitted: the place a newcomer takes, and the association a client
//! may begin.

use oer_portable_crypto_contracts_engine::{engines::Engines, random::RandomSource};
use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::Instant;
use oer_portable_values_bounded::Index;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_core_security_rsn::{
    Pmk,
    authenticator::{RsnApHandshake, RsnApSuite},
    frames::OwnedAssociationSecurityIes,
    nonce::FreshNonce,
    pmksa::{Pmksa, PmksaCache},
    sae::anti_clogging::SaeTokenKey,
    sae::responder::{SaeProven, SaeResponder},
};
use oer_protocols_ieee80211_wire::ap::{ApAssociationRefusal, ApAssociationSecurityObservation};
use oer_protocols_ieee80211_wire::security::SaePwe;
use oer_protocols_ieee80211_wire::status::StatusCode;

use super::client_of;
use crate::client::{Answer, Authenticated, Client, Peer, Place, Proof, Ready, Start};
use crate::profile::ApClientLimit;
use crate::security_policy::{
    NotOffered, PersonalRequest, PskRequest, RsnOverriding, SaeRequest, admit_open, admit_personal,
    admit_psk, admit_sae,
};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::security::rsn::Akm;

/// What admits a client of a serving network.
pub(super) enum Admission<'m, 'r, const EXCHANGES: usize> {
    Open,
    Wpa2(&'m Pmk),
    Wpa2AndWpa3((&'m Pmk, RsnOverriding), SaeAdmission<'m, 'r, EXCHANGES>),
    Wpa3(SaeAdmission<'m, 'r, EXCHANGES>),
}

/// What admits a client by SAE.
pub(super) struct SaeAdmission<'m, 'r, const EXCHANGES: usize> {
    pub pmksa: &'m mut PmksaCache<IndividualAddress, SaePwe>,
    pub exchanges: &'m mut SaeResponder<'r, EXCHANGES>,
    pub tokens: &'m SaeTokenKey,
}

impl<'m, 'r, const EXCHANGES: usize> Admission<'m, 'r, EXCHANGES> {
    /// Of a network that offers SAE.
    pub(super) const fn sae(&mut self) -> Option<&mut SaeAdmission<'m, 'r, EXCHANGES>> {
        match self {
            Self::Wpa2AndWpa3(_, sae) | Self::Wpa3(sae) => Some(sae),
            Self::Open | Self::Wpa2(_) => None,
        }
    }

    /// The PMK of a client of `address` whose handshake is by `akm`; `None` when the network has none
    /// of it: as many others as the cache holds proved themselves since.
    pub(super) fn pmk(&self, akm: Akm, address: IndividualAddress) -> Option<&Pmk> {
        match (self, akm) {
            (Self::Wpa2(pmk) | Self::Wpa2AndWpa3((pmk, _), _), Akm::Psk | Akm::PskSha256) => {
                Some(pmk)
            }
            (Self::Wpa2AndWpa3(_, sae) | Self::Wpa3(sae), Akm::Sae) => {
                sae.pmksa.of(address).map(Pmksa::pmk)
            }
            (Self::Open, _)
            | (Self::Wpa2(_), Akm::Sae)
            | (Self::Wpa3(_), Akm::Psk | Akm::PskSha256) => None,
        }
    }
}

/// The place a client takes that authenticates with `proof`: a vacant one
/// within the network's limit, of which nothing is on its way as `ready` says, else that of the oldest client which only
/// authenticated, which gives way.
///
/// DEPARTURE: a client that authenticated and did not associate gives its
/// place to a newcomer, the oldest first; an associated client never does.
/// Otherwise as many forged Authentications as there are places close the
/// network for the time an association may take. For the same reason a client
/// that proved itself by SAE, whose frames nobody forges, gives way to another
/// one by SAE alone, and after every one by Open System. SOURCE(esp32s31): the vendor
/// refuses the newcomer while its node table is full (pinned
/// `libnet80211.a[ieee80211_hostap.o]::hostap_auth_open` +0x94..0xd4) and
/// keeps an unassociated node for 15 s (`hostap_handle_timer_process`
/// +0x196..0x1bc). The owner's word, 2026-12-22.
pub(super) fn place_for_newcomer<const CLIENTS: usize>(
    places: &[Occupied<'_, Place>; CLIENTS],
    limit: ApClientLimit<CLIENTS>,
    proof: Proof,
    ready: impl Fn(Index<CLIENTS>) -> Ready,
) -> Option<Index<CLIENTS>> {
    let taken = places
        .iter()
        .filter(|place| !matches!(place.client, Client::Free))
        .count();
    let vacant = Index::<CLIENTS>::every().find(|place| place.entry(places).vacant(ready(*place)));
    if taken < limit.get() && vacant.is_some() {
        return vacant;
    }
    Index::every()
        .filter_map(|index| match &**index.entry(places) {
            Place {
                client: Client::Authenticated(client),
                ..
            } if client.proof <= proof && ready(index).rests() => {
                Some(((client.proof, client.until), index))
            }
            _ => None,
        })
        .min_by_key(|(order, _)| *order)
        .map(|(_, index)| index)
}

/// The station of `proven` knows the password: it has a client's place and may associate until `until`, and its
/// PMK is kept. Without a place its exchange ends.
pub(super) fn admit_proven<const CLIENTS: usize>(
    proven: SaeProven<'_>,
    until: Instant,
    places: &mut [Occupied<'_, Place>; CLIENTS],
    pmksa: &mut PmksaCache<IndividualAddress, SaePwe>,
    limit: ApClientLimit<CLIENTS>,
    ready: impl Fn(Index<CLIENTS>) -> Ready,
) {
    let peer = Peer {
        address: proven.peer(),
        heard: proven.heard(),
    };
    match client_of(places, peer.address.get()) {
        Some(client) => client.slot(places).proven(until),
        None => {
            let Some(client) = place_for_newcomer(places, limit, Proof::Sae, ready) else {
                proven.no_place();
                return;
            };
            client.slot(places).client = Client::Authenticated(Authenticated {
                peer,
                proof: Proof::Sae,
                response: Answer::Given,
                until,
            });
        }
    }
    let accepted = proven.admitted();
    pmksa.insert(Pmksa::new(
        accepted.peer,
        accepted.method,
        accepted.pmk,
        accepted.pmkid,
    ));
}

/// What an admitted association starts with.
pub(super) enum Admitted<'a> {
    Open,
    /// A handshake that proves the PMK, over the request's elements.
    Rsn {
        suite: RsnApSuite,
        pmk: &'a Pmk,
        ies: OwnedAssociationSecurityIes,
        management: FrameProtection,
    },
}

impl Admitted<'_> {
    /// The association's start, with a nonce of `random` and the commitment that is hashed on
    /// `engines`.
    pub(super) fn start<E: Engines, R: RandomSource>(
        self,
        access_point: IndividualAddress,
        address: IndividualAddress,
        (engines, random): (&mut E, &mut R),
    ) -> Result<Start, ApAssociationRefusal> {
        let Self::Rsn {
            suite,
            pmk,
            ies,
            management,
        } = self
        else {
            return Ok(Start::Open);
        };
        // SOURCE: status 17 for what the access point lacks itself: ESP-IDF
        // `4d80c1b29aeabc8e735ffc6e1be9bb23e95d1d5d`
        // `components/wpa_supplicant/esp_supplicant/src/esp_hostap.c`,
        // `hostap_new_assoc_sta` (`WLAN_STATUS_AP_UNABLE_TO_HANDLE_NEW_STA`).
        let lacking = ApAssociationRefusal::Status(StatusCode::DENIED_NO_MORE_STAS);
        let nonce = FreshNonce::draw(random).map_err(|_| lacking)?;
        let binding = pmk
            .bind_association_security_ies(ies.as_bytes(), engines)
            .map_err(|_| lacking)?;
        Ok(Start::Rsn {
            handshake: RsnApHandshake::new(
                suite,
                access_point.get(),
                address.get(),
                nonce,
                binding,
            ),
            management,
        })
    }
}

/// Admit the association that `client` of `address` asks for by `security`,
/// or the status that refuses it.
pub(super) fn admit<'a, const EXCHANGES: usize>(
    admission: &'a Admission<'_, '_, EXCHANGES>,
    client: &Client,
    address: IndividualAddress,
    security: &ApAssociationSecurityObservation<'_>,
) -> Result<Admitted<'a>, StatusCode> {
    let not_offered = |NotOffered| StatusCode::INVALID_ELEMENT;
    match admission {
        Admission::Open => admit_open(security)
            .map(|()| Admitted::Open)
            .map_err(not_offered),
        Admission::Wpa2(pmk) => admit_psk(security)
            .map(|request| by_psk(pmk, request))
            .map_err(not_offered),
        Admission::Wpa2AndWpa3((pmk, overriding), sae) => {
            match admit_personal(security, *overriding).map_err(not_offered)? {
                // A client that proved itself by SAE and asks for the pre-shared key is refused with
                // status 43. It is a rule of ours: no clause of IEEE Std 802.11-2024 names the
                // case: who proved the better one has no reason to ask for less, and the request is
                // open, so another may have sent it. An authorized client is not among them: it is
                // asked first whether it holds its association, and one that lost it may come
                // back by either.
                PersonalRequest::Psk(_) if client.proves_itself_by_sae() => {
                    Err(StatusCode::INVALID_AKMP)
                }
                PersonalRequest::Psk(request) => Ok(by_psk(pmk, request)),
                PersonalRequest::Sae(request) => by_sae(sae, client, address, request),
            }
        }
        Admission::Wpa3(sae) => {
            let request = admit_sae(security).map_err(not_offered)?;
            by_sae(sae, client, address, request)
        }
    }
}

/// The start of an association by the network's `pmk`.
fn by_psk(pmk: &Pmk, request: PskRequest) -> Admitted<'_> {
    Admitted::Rsn {
        suite: request.suite,
        pmk,
        ies: request.ies,
        management: request.management,
    }
}

/// The start of an association by the PMK of an exchange, or the status that refuses it.
fn by_sae<'a, const EXCHANGES: usize>(
    sae: &'a SaeAdmission<'_, '_, EXCHANGES>,
    client: &Client,
    address: IndividualAddress,
    request: SaeRequest<'_>,
) -> Result<Admitted<'a>, StatusCode> {
    let named = request
        .rsn
        .pmkids()
        .find_map(|pmkid| sae.pmksa.find(address, pmkid));
    // One that came by Open System has no PMK but one it names. Any
    // other proved itself by SAE, and one that is associated may have
    // done so again since: the PMK is that of its last exchange.
    // SOURCE: status 53, hostapd
    // `1d20147bd571ca6cc5d9d4a3ba1d5b17ec699d29`
    // `src/ap/ieee802_11.c`, `check_assoc_ies` 7327..7337.
    let shared = named
        .or_else(|| match client {
            Client::Authenticated(Authenticated {
                proof: Proof::Open, ..
            }) => None,
            Client::Free
            | Client::Authenticated(_)
            | Client::Associating(_)
            | Client::Handshaking(_)
            | Client::Authorized(_)
            | Client::Leaving(_)
            | Client::Left(..) => sae.pmksa.of(address),
        })
        .ok_or(StatusCode::INVALID_PMKID)?;
    // DEPARTURE: a client able of hash to element whose PMK came by
    // hunting and pecking is refused: this access point announces
    // both, so somebody hid the better one from it. It is hostapd's
    // check (the same function, 7355..7369), here for a PMK that is
    // resumed too. SOURCE: the open part of the vendor's has none
    // (ESP-IDF `4d80c1b29aeabc8e735ffc6e1be9bb23e95d1d5d`
    // `components/wpa_supplicant/src/ap/wpa_auth_ie.c`,
    // `wpa_validate_wpa_ie`). The owner's word, 2026-12-22.
    if request.sae_h2e && *shared.context() == SaePwe::HuntingAndPecking {
        return Err(StatusCode::UNSPECIFIED_FAILURE);
    }
    Ok(Admitted::Rsn {
        suite: RsnApSuite::Sae(shared.pmkid()),
        pmk: shared.pmk(),
        ies: request.ies,
        management: FrameProtection::Protected,
    })
}
