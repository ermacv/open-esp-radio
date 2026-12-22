//! The link as its holder keeps it.

use super::*;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_wire::address::{Bssid, OwnAddress};

/// The capabilities of the tests' links: the model port's.
type Caps = oer_protocols_ieee80211_testing_model::ModelCaps;

const LOCAL: [u8; 6] = [2, 0, 0, 0, 0, 1];
const BSSID: [u8; 6] = [2, 0, 0, 0, 0, 2];

/// While the link keeps the data plane's state, a new EDCA set and an
/// agreement are recorded in it; once the plane took it, both come back.
#[test]
fn what_the_link_cannot_record_comes_back() {
    let address = OwnAddress::new(IndividualAddress::new(Eui48::new(LOCAL)).unwrap());
    let bssid = Bssid::new(IndividualAddress::new(Eui48::new(BSSID)).unwrap()).unwrap();
    let open = oer_protocols_ieee80211_wire::security::LinkProtection::Open;
    let qos = oer_protocols_ieee80211_wire::data::PeerQos::Qos;
    let set = |wmm| SupportedEdca::<Caps>::received(wmm).unwrap();
    let old = set(oer_protocols_ieee80211_wire::extensions::wmm::WmmParameterSet::DCF);
    let new = set(oer_protocols_ieee80211_wire::extensions::wmm::WmmParameterSet::STANDARD_DEFAULT);
    assert_ne!(old, new);
    let header = oer_protocols_ieee80211_wire::station::StaDataHeaderTemplate::new(
        address, bssid, qos, open,
    )
    .unwrap();
    let mut link = LinkHandover::<(), Caps>::for_test(
        1,
        open,
        qos,
        None,
        Some(DataLink {
            header,
            edca: old,
            retry: None,
            ht: None,
            windows: [None; 8],
            protection: Default::default(),
            management: oer_protocols_ieee80211_wire::frame::FrameProtection::Unprotected,
            color: oer_protocols_ieee80211_wire::he::BssColor::ZERO,
        }),
    );
    let tid = WmmUserPriority::new(5).unwrap();
    let window = Some(TxWindow::new(SequenceNumber::ZERO, 8));

    assert_eq!(link.edca(new), Ok(()));
    assert!(link.agreement(tid, window).is_ok());
    let data = link.take_data().unwrap();
    assert_eq!(data.edca, new);
    assert!(tid.select(&data.windows).is_some());

    assert_eq!(link.edca(old), Err(old));
    assert!(matches!(link.agreement(tid, window), Err(Some(_))));
    assert!(matches!(link.agreement(tid, None), Err(None)));
}
