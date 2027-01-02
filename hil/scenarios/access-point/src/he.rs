//! An access point whose image has HE: what goes on the air between it and a client that has HE too.

use std::time::Duration;

use oer_hil_host_air::radiotap::{self, HePpdu};
use oer_hil_host_air::{Fcs, Records};
use oer_hil_host_echo::link::{Goes, OCTETS, from_the_device_at, to_the_device};
use oer_hil_host_harness::{Case, Cx, Failure, check};
use oer_hil_services_access_point::Security;
use oer_lab_records::station::{StationPower, StationSecurity};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::{
    frame::DecodedHeader,
    phy::{FecCoding, PhyRate},
};
use serde_json::json;

use crate::loads::Over;
use crate::network::{KEPT_OF_A_STREAM, Network, heard, the_router_listens};
use crate::others::unread;
use crate::{awaits, ends, halts, none_lost, stands, the_one};

pub const CASES: [Case; 1] = [Case {
    name: "by-he",
    within: Duration::from_secs(420),
    run: by_he,
}];

/// More than HE of 20 MHz carries.
const MORE: (u64, u16) = (130_000_000, OCTETS);

/// The laptop joins, and ten seconds of datagrams go each way. By the router's ear they are HE SU by BCC both ways, and each
/// carries the one color that the network drew.
fn by_he(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, _) = Network::named(cx, Security::Wpa3)?;
    network.serves(cx)?;
    let by = (StationSecurity::Wpa3, StationPower::Awake);
    let laptop = network.joined_by_the_laptop(cx, "laptop", by)?;
    let client = the_one(&awaits(cx, |now| now.iter().count() == 1)?)?;
    let over = Over::the_laptop()?;
    let own = Eui48::new(stands(cx)?.own);
    let listens = the_router_listens(cx, "by-he.pcap", KEPT_OF_A_STREAM)?;
    let (sent, _) = from_the_device_at(cx, &over.socket, over.there, Goes::One, &mut ())?;
    let taken = to_the_device(cx, &over.socket, MORE, &mut ())?;
    let air = Air::of(&heard(listens)?, own, Eui48::new(client.address))?;
    cx.measure(
        "by-he",
        json!({
            "from_the_device": sent,
            "to_the_device": taken.told,
            "on_the_air": format!("{air:?}"),
        }),
    );
    if let Some(refused) = &taken.refused {
        none_lost(refused)?;
    }
    laptop.leaves()?;
    halts(cx)?;
    ends(cx)?;
    check(air.is_he(), format!("{air:?}"))
}

/// The data frames between the access point and one client that an ear took whole, one way.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Way {
    /// In HE SU by BCC.
    he: u32,
    /// However else.
    otherwise: u32,
}

impl Way {
    /// None went by HE, and enough was heard otherwise.
    const fn has_no_he(self) -> bool {
        self.he == 0 && self.otherwise >= 1_000
    }

    /// Enough was heard, and one frame of a hundred at the most went otherwise: a retry may, by the rate's ladder.
    const fn is_he(self) -> bool {
        self.he >= 1_000 && self.otherwise <= self.he / 100
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Air {
    from_it: Way,
    to_it: Way,
    /// The colors of the HE frames, each once.
    colors: std::collections::BTreeSet<Option<u8>>,
}

impl Air {
    /// What went between the access point at `own` and the client at `client`.
    pub fn of(file: &[u8], own: Eui48, client: Eui48) -> Result<Self, Failure> {
        let mut air = Self::default();
        for record in Records::new(file).map_err(unread)? {
            let record = record.map_err(unread)?;
            let Some(received) = radiotap::read(record.octets).filter(|one| one.fcs != Fcs::Failed)
            else {
                continue;
            };
            let Some(header) =
                DecodedHeader::decode(received.frame).filter(|one| one.control().carries_msdu())
            else {
                continue;
            };
            let ends = (header.transmitter(), header.receiver());
            let way = if ends == (own, client) {
                &mut air.from_it
            } else if ends == (client, own) {
                &mut air.to_it
            } else {
                continue;
            };
            let bcc =
                matches!(received.rate, Some(PhyRate::He(rate)) if rate.fec() == FecCoding::Bcc);
            if received.he == Some(HePpdu::Su) && bcc {
                way.he = way.he.saturating_add(1);
                air.colors.insert(received.color);
            } else {
                way.otherwise = way.otherwise.saturating_add(1);
            }
        }
        Ok(air)
    }

    /// Both ways by HE, in one color of a network's (IEEE Std 802.11-2024, 26.17.3.2).
    pub fn is_he(&self) -> bool {
        let mut colors = self.colors.iter();
        let one = matches!((colors.next(), colors.next()), (Some(Some(1..=63)), None));
        self.from_it.is_he() && self.to_it.is_he() && one
    }

    pub const fn has_no_he(&self) -> bool {
        self.from_it.has_no_he() && self.to_it.has_no_he()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_network_goes_by_he_when_both_ways_do_in_one_color_of_its_own() {
        let way = Way {
            he: 1_000,
            otherwise: 10,
        };
        let air = |from_it, to_it, colors: &[Option<u8>]| {
            Air {
                from_it,
                to_it,
                colors: colors.iter().copied().collect(),
            }
            .is_he()
        };
        assert!(air(way, way, &[Some(5)]));
        let few = Way { he: 999, ..way };
        let others = Way {
            otherwise: 11,
            ..way
        };
        assert!(!air(few, way, &[Some(5)]) && !air(way, others, &[Some(5)]));
        for colors in [&[][..], &[None], &[Some(0)], &[Some(5), Some(6)]] {
            assert!(!air(way, way, colors), "{colors:?}");
        }
    }

    #[test]
    fn a_client_of_ht_alone_has_no_frame_of_he_either_way() {
        let none = |from_it, to_it| {
            Air {
                from_it,
                to_it,
                ..Air::default()
            }
            .has_no_he()
        };
        let way = Way {
            he: 0,
            otherwise: 1_000,
        };
        assert!(none(way, way));
        let one = Way { he: 1, ..way };
        let few = Way {
            otherwise: 999,
            ..way
        };
        assert!(!none(one, way) && !none(way, one) && !none(few, way) && !none(way, few));
    }
}
