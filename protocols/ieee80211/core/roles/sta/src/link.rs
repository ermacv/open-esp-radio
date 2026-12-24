//! The station's link with its access point, as the station hands it to the
//! data engine (`oer-protocols-ieee80211-core-datapath`), its holder.
//!
//! The station hands its link over as it associated, before any key
//! ([`LinkHandover`], in [`LinkAction::HandOver`]): what the engine knows of
//! the link ([`DataLink`]). All of it is known at the association. From then
//! on the engine hears the access point and gives the station its management
//! frames and EAPOL ([`Station::receive`]).
//!
//! The link carries no data before the station lets it go
//! ([`LinkAction::Release`]): on a protected network once its keys are
//! confirmed, on an open one at once. The station holds it again while it
//! sleeps and while it is away ([`LinkAction::Hold`]). A protected network's
//! link is protected from the first moment, so there is none in which open
//! data goes through it.
//!
//! The link's keys are the engine's: the station asks for each to be
//! installed, and they end with the link ([`LinkAction::Return`]). It
//! asks for that once it left, after the last frame that goes under them.
//!
//! The station's own frames are commands
//! ([`StaAction::Command`](crate::machine::StaAction::Command)), before the link, under it and
//! after it: the engine numbers each, by one counter of the interface.
//!
//! [`Station::receive`]: crate::machine::Station::receive

use oer_protocols_ieee80211_contracts_lower_mac::SupportedEdca;

use crate::epoch::LinkEpoch;
use oer_protocols_ieee80211_core_datapath::plane::DataLink;

/// The link of a station that associated: held, and without a key.
pub struct LinkHandover<K> {
    /// The connection the link belongs to.
    pub epoch: LinkEpoch,
    /// What the engine knows of the link.
    pub data: DataLink<K>,
}

/// What the station tells its link's holder.
pub enum LinkAction<K> {
    /// Take the link, held: from now on the holder hears the access point and
    /// numbers the link's frames. It carries no data before a
    /// [`Self::Release`].
    HandOver(LinkHandover<K>),
    /// The link carries no data for now: the station sleeps, is away on
    /// another channel or leaves.
    Hold,
    /// The link carries data again.
    Release,
    /// The access point announced another EDCA set: the chains the holder
    /// starts from now on contend by it.
    Edca(SupportedEdca<K>),
    /// End the link, its keys with it: the group's at once, the pairwise key
    /// as [`StaInput::PairwiseKeyEnded`](crate::machine::StaInput::PairwiseKeyEnded)
    /// says.
    Return,
}
