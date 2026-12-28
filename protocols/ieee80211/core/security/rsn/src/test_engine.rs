//! What the tests of this core compute by.

pub(crate) use oer_protocols_ieee80211_testing_model::engines::{
    HashRuns, Refusing, Unstopped, refusing, software,
};

/// The key of `password` for the network `ssid`, by the software.
pub(crate) fn password_key(password: &[u8], ssid: &[u8]) -> crate::Pmk {
    const TURN: crate::RoundsATurn =
        crate::RoundsATurn::new(core::num::NonZeroU16::new(4096).unwrap());
    let mut derivation = crate::PmkDerivation::new(
        &crate::Passphrase::new(password).unwrap(),
        &crate::NetworkName::new(ssid).unwrap(),
        &mut software(),
    )
    .unwrap();
    loop {
        match derivation.step(TURN, &mut software()).done() {
            crate::PmkProgress::Going => {}
            crate::PmkProgress::Derived(pmk) => return pmk,
            crate::PmkProgress::Over => panic!("it gives its key first"),
        }
    }
}

/// A packet that a test keeps, changes and gives again.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Packet(std::vec::Vec<u8>);

impl Packet {
    pub fn of(bytes: &[u8]) -> Self {
        let packet = crate::EapolKeyFrame::parse(bytes).unwrap();
        Self(packet.bytes().to_vec())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn key_frame(&self) -> crate::EapolKeyFrame<'_> {
        crate::EapolKeyFrame::parse(&self.0).unwrap()
    }
}
