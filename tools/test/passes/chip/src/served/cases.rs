//! What an access point's cases have of the port: its clients and the group.

use oer_protocols_ieee80211_wire::data::DataHeaderTemplate;

use crate::port::MPDU;

pub(crate) const CLIENTS: usize = 15;
pub(crate) const PEERS: usize = CLIENTS + 1;
pub(crate) const MSDU: usize = MPDU - DataHeaderTemplate::MAX_PREFIX_LEN;
