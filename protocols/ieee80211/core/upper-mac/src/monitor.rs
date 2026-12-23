//! Monitor admission above the lower-MAC monitor tap.
//!
//! The tap publishes every frame at its point of the receive path; these
//! values select which frames a monitor keeps.

use oer_portable_values_bounded::Set;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_lower_mac::{
    MonitorFrame, MonitorInjectionChannelBinding, MonitorInjectionRate, MonitorInjectionRequest,
    RxEvidence,
};
pub use oer_protocols_ieee80211_wire::monitor_injection::MonitorInjectionFrameError;
use oer_protocols_ieee80211_wire::{
    frame::{AddressFields, FrameControlFields, FrameType},
    monitor_injection::MonitorInjectionMpdu,
};

/// The injection request of retained no-FCS MPDU bytes, validated again as
/// an injected MPDU before the port sees them.
pub fn stored_injection_request(
    binding: MonitorInjectionChannelBinding,
    rate: MonitorInjectionRate,
    mpdu: &[u8],
) -> Result<MonitorInjectionRequest<'_>, MonitorInjectionFrameError> {
    MonitorInjectionMpdu::from_no_fcs(mpdu)
        .map(|mpdu| MonitorInjectionRequest::new(binding, rate, mpdu))
}

oer_portable_values_bounded::members! {
    /// IEEE 802.11 frame class used by the bounded monitor filter. A set of
    /// them is fixed in size, not an allocated predicate tree: filtering
    /// stays a bounded amount of work in the RX bottom half, before
    /// capture-pool copying.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    #[repr(u8)]
    pub enum MonitorFrameType {
        Management = 0,
        Control = 1,
        Data = 2,
        Extension = 3,
    }
}

/// Allocation-free monitor admission policy.
///
/// All predicates are conjunctive. An RSSI predicate rejects frames whose
/// selected tap has no RSSI evidence. Address matching examines only address
/// fields defined by the decoded IEEE 802.11 frame class, never payload bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MonitorFilter {
    frame_types: Set<MonitorFrameType>,
    minimum_rssi: RssiFloor,
    address: AddressMatch,
}

/// The RSSI a monitored frame must reach.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RssiFloor {
    /// Any frame, with or without RSSI evidence.
    Any,
    /// A frame whose RSSI is observed and at least this many dBm.
    AtLeast(oer_protocols_ieee80211_wire::power::Dbm),
}

/// The address a monitored frame must hold.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AddressMatch {
    /// Any frame.
    Any,
    /// A frame one of whose address fields is this address.
    Exactly(Eui48),
}

impl MonitorFilter {
    pub const fn all() -> Self {
        Self {
            frame_types: Set::all(),
            minimum_rssi: RssiFloor::Any,
            address: AddressMatch::Any,
        }
    }

    pub const fn frame_types(mut self, frame_types: Set<MonitorFrameType>) -> Self {
        self.frame_types = frame_types;
        self
    }

    pub const fn minimum_rssi(mut self, minimum: oer_protocols_ieee80211_wire::power::Dbm) -> Self {
        self.minimum_rssi = RssiFloor::AtLeast(minimum);
        self
    }

    pub const fn any_address(mut self, address: Eui48) -> Self {
        self.address = AddressMatch::Exactly(address);
        self
    }

    pub const fn selected_frame_types(self) -> Set<MonitorFrameType> {
        self.frame_types
    }

    pub const fn selected_minimum_rssi(self) -> RssiFloor {
        self.minimum_rssi
    }

    pub const fn selected_address(self) -> AddressMatch {
        self.address
    }

    pub fn accepts<Rate>(self, frame: &MonitorFrame<'_, Rate>) -> bool {
        let Some(control) = frame_control(frame.bytes) else {
            return false;
        };
        let frame_type = frame_type(control);
        if !self.frame_types.contains(frame_type) {
            return false;
        }
        if let RssiFloor::AtLeast(minimum) = self.minimum_rssi {
            let observed = match frame.metadata.rssi_dbm {
                RxEvidence::HardwareObserved(value) | RxEvidence::ProtocolValidated(value) => value,
                RxEvidence::Unavailable => return false,
            };
            if observed < minimum {
                return false;
            }
        }
        match self.address {
            AddressMatch::Any => true,
            AddressMatch::Exactly(address) => frame_contains_address(frame.bytes, address),
        }
    }
}

impl Default for MonitorFilter {
    fn default() -> Self {
        Self::all()
    }
}

fn frame_control(bytes: &[u8]) -> Option<FrameControlFields> {
    bytes
        .first_chunk::<2>()
        .copied()
        .map(FrameControlFields::from_bytes)
}

fn frame_type(control: FrameControlFields) -> MonitorFrameType {
    match control.kind() {
        FrameType::Management => MonitorFrameType::Management,
        FrameType::Control => MonitorFrameType::Control,
        FrameType::Data => MonitorFrameType::Data,
        FrameType::Extension => MonitorFrameType::Extension,
    }
}

/// Whether `address` is one of the addresses the frame holds; a frame whose
/// address fields cannot be read holds none.
fn frame_contains_address(bytes: &[u8], address: Eui48) -> bool {
    AddressFields::parse(bytes).is_ok_and(|fields| fields.addresses().any(|held| held == address))
}

#[cfg(test)]
mod tests;
