//! What a station's cases have of the port: one peer.

use oer_protocols_ieee80211_wire::data::DataHeaderTemplate;

use crate::port::MPDU;

pub(crate) const PEERS: usize = 1;
pub(crate) const MSDU: usize = MPDU - DataHeaderTemplate::MAX_PREFIX_LEN;
