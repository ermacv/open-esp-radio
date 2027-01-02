//! The networks that another network's beacon tells of (IEEE Std 802.11-2024, 11.1.3.8).
//!
//! The access points of a set of BSSIDs send one beacon: that of the *transmitting* one. It has a short profile of
//! each other network, in Multiple BSSID elements, and what a profile leaves out the network has of the frame
//! itself. A frame's profiles are read here where they lie, and nothing is put together: [`Profile::elements`]
//! goes over the elements that are the network's, wherever they come from.
//!
//! Received bytes reach this module; nothing here panics on them.

use oer_portable_values_bounded::Index;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};

use crate::address::Bssid;
use crate::element::{Element, ElementId, ElementIdExtension, Elements};
use crate::management::CapabilityInformation;

/// How many BSSIDs a set has at the most: 2 to 256, a power of two.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BssidSetSize(Index<8>);

impl BssidSetSize {
    /// The size that the MaxBSSID Indicator `n` says, 2^n; `None` for zero and above eight, which no set has
    /// (IEEE Std 802.11-2024, 9.4.2.44).
    pub const fn of_indicator(n: u8) -> Option<Self> {
        match n.checked_sub(1) {
            Some(below) => match Index::try_from_byte(below) {
                Some(below) => Some(Self(below)),
                None => None,
            },
            None => None,
        }
    }

    /// The indicator less one: 0 for two BSSIDs, 7 for 256.
    pub const fn exponent_less_one(self) -> Index<8> {
        self.0
    }

    /// The bits in which the last octets of the set's BSSIDs differ, which is its highest index too.
    pub const fn differ(self) -> u8 {
        // Seven less seven at the most: no bit is shifted out of the octet that is asked.
        u8::MAX.wrapping_shr(7_u32.wrapping_sub(self.0.to_u32()))
    }

    /// How many octets of a traffic map hold the bits of the set's groups: the first 2^n, whole.
    pub(crate) const fn group_octets(self) -> usize {
        // At most 31 and one.
        (self.differ() as usize / 8).saturating_add(1)
    }
}

/// A network's place in a set of BSSIDs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BssidSet {
    size: BssidSetSize,
    transmitting: Bssid,
    network: Bssid,
}

impl BssidSet {
    /// Network `index` of a set of `size` whose beacon `transmitting` sends; `None` where the set has no such
    /// index, or the BSSID were none.
    ///
    /// The network's last octet is the transmitting one's, `index` further around within the bits that the set
    /// differs in (IEEE Std 802.11-2024, 9.4.2.44).
    pub fn new(size: BssidSetSize, index: u8, transmitting: Bssid) -> Option<Self> {
        if index > size.differ() {
            return None;
        }
        let [a, b, c, d, e, last] = transmitting.get().octets();
        let around = last.wrapping_add(index) & size.differ();
        let last = last & !size.differ() | around;
        let network = Eui48::new([a, b, c, d, e, last]);
        Some(Self {
            size,
            transmitting,
            network: Bssid::new(IndividualAddress::new(network)?)?,
        })
    }

    /// The place of `network` in the set of `size` whose beacon `transmitting` sends; `None` where the two differ in more
    /// than the set does.
    pub fn of(size: BssidSetSize, transmitting: Bssid, network: Bssid) -> Option<Self> {
        let [.., theirs] = transmitting.get().octets();
        let [.., own] = network.get().octets();
        let index = own.wrapping_sub(theirs) & size.differ();
        Self::new(size, index, transmitting).filter(|set| set.network == network)
    }

    pub const fn size(self) -> BssidSetSize {
        self.size
    }

    /// Whose beacon tells of the network.
    pub const fn transmitting(self) -> Bssid {
        self.transmitting
    }

    /// The network's own.
    pub const fn network(self) -> Bssid {
        self.network
    }

    /// The network's index: zero is the transmitting one's.
    pub const fn index(self) -> u8 {
        let [.., network] = self.network.get().octets();
        let [.., transmitting] = self.transmitting.get().octets();
        network.wrapping_sub(transmitting) & self.size.differ()
    }
}

/// The BSS of a network, and whose beacons tell of it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NamedBss {
    /// Its access point sends its own.
    Alone(Bssid),
    /// It is in a set of BSSIDs, whose transmitting one sends them for all. The transmitting one is of the set too.
    OfSet(BssidSet),
}

impl NamedBss {
    /// The BSS of the access point at `address`, which sends its own beacons; `None` for an address that is no BSSID.
    pub const fn alone(address: IndividualAddress) -> Option<Self> {
        match Bssid::new(address) {
            Some(bssid) => Some(Self::Alone(bssid)),
            None => None,
        }
    }

    /// The network's own BSSID: that of its data, of its group's frames and of what its access point says to one station.
    pub const fn bssid(&self) -> Bssid {
        match self {
            Self::Alone(bssid) => *bssid,
            Self::OfSet(set) => set.network(),
        }
    }

    /// Whose beacons are the network's.
    pub const fn told_by(&self) -> Bssid {
        match self {
            Self::Alone(bssid) => *bssid,
            Self::OfSet(set) => set.transmitting(),
        }
    }

    pub const fn set(&self) -> Option<BssidSet> {
        match self {
            Self::Alone(_) => None,
            Self::OfSet(set) => Some(*set),
        }
    }
}

/// When a network's group is served, as its profile in a beacon says.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProfileDtim {
    pub period: u8,
    pub count: u8,
}

oer_portable_values_wire::bitfield! {
    /// The eleventh octet of the Extended Capabilities field, which has its bit 80.
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.25, Table 9-192 (Extended Capabilities field).
    struct EleventhCapabilities[1] (little) {
        /// Complete List Of NonTxBSSID Profiles.
        complete_list_of_profiles, with_complete_list_of_profiles: bool = 0..1;
    }
}

/// The Multiple BSSID elements of one frame.
#[derive(Clone, Copy, Debug)]
pub struct MultipleBssid<'a> {
    elements: &'a [u8],
    size: BssidSetSize,
}

impl<'a> MultipleBssid<'a> {
    /// Those of a frame with `elements`, a beacon or a Probe Response; `None` where it has none, and where two of
    /// them say another size, for they shall say the same (IEEE Std 802.11-2024, 11.1.3.8.2).
    pub fn read(elements: &'a [u8]) -> Option<Self> {
        let mut said = Elements::new(elements)
            .filter(|element| element.id == ElementId::MULTIPLE_BSSID)
            .map(|element| element.body.first().copied());
        let first = said.next()?;
        if said.any(|other| other != first) {
            return None;
        }
        Some(Self {
            elements,
            size: BssidSetSize::of_indicator(first?)?,
        })
    }

    pub const fn size(&self) -> BssidSetSize {
        self.size
    }

    /// Whether the frame says that it tells of every network of its set (IEEE Std 802.11-2024, 11.1.3.8.3). One that
    /// does not say so may leave some out.
    pub fn tells_of_all(&self) -> bool {
        Elements::new(self.elements)
            .find(|element| element.id == ElementId::EXTENDED_CAPABILITIES)
            .and_then(|element| element.body.get(10))
            .is_some_and(|octet| {
                EleventhCapabilities::from_bytes([*octet]).complete_list_of_profiles()
            })
    }

    /// The networks that the frame of `transmitting` tells of, beside its own. One whose profile is damaged is left
    /// out, and the others stay.
    pub fn profiles(&self, transmitting: Bssid) -> impl Iterator<Item = Profile<'a>> + use<'a> {
        let (size, frame) = (self.size, self.elements);
        Pieces::new(frame)
            .filter_map(move |pieces| Profile::read(size, transmitting, pieces, frame))
    }
}

/// The profile subelements of one Multiple BSSID element, behind its indicator.
fn profile_subelements(body: &[u8]) -> impl Iterator<Item = &[u8]> {
    // A subelement has the form of an element (IEEE Std 802.11-2024, 9.4.3), and zero names a profile.
    let subelements = body.split_first().map_or(&[][..], |(_, rest)| rest);
    Elements::new(subelements)
        .filter(|subelement| subelement.id.value() == 0)
        .map(|subelement| subelement.body)
}

/// Whether a profile begins with `piece`, and not a piece that goes on with the one before: by its first element,
/// the network's capability.
fn begins(piece: &[u8]) -> bool {
    piece.first() == Some(&ElementId::NONTRANSMITTED_BSSID_CAPABILITY.value())
}

impl<'a> ProfileElements<'a> {
    /// The piece behind this one: the profile goes on in the very next element of the frame, or nowhere (IEEE Std
    /// 802.11-2024, 11.1.3.8.2).
    fn next_piece(&mut self) -> Option<Elements<'a>> {
        let (element, behind) = Element::split(self.behind)?;
        self.behind = &[];
        if element.id != ElementId::MULTIPLE_BSSID {
            return None;
        }
        let mut pieces = profile_subelements(element.body);
        let piece = pieces.next().filter(|piece| !begins(piece))?;
        // Another profile behind it says that this one is over.
        if pieces.next().is_none() {
            self.behind = behind;
        }
        Some(Elements::new(piece))
    }

    /// Whether each piece ends where an element does.
    fn is_whole(&self) -> bool {
        let mut each = self.clone();
        loop {
            if !each.piece.is_whole() {
                return false;
            }
            match each.next_piece() {
                Some(piece) => each.piece = piece,
                None => return true,
            }
        }
    }
}

/// Each place of a frame where a profile begins.
struct Pieces<'a> {
    /// The profile subelements that are left of the element that is read.
    element: &'a [u8],
    /// What stands in the frame behind that element.
    behind: &'a [u8],
}

impl<'a> Pieces<'a> {
    const fn new(frame: &'a [u8]) -> Self {
        Self {
            element: &[],
            behind: frame,
        }
    }
}

/// The elements of one profile, over the pieces that it was cut into.
#[derive(Clone, Debug, Eq, PartialEq)]
struct ProfileElements<'a> {
    piece: Elements<'a>,
    /// What stands in the frame behind the element that has the piece; empty where the profile ends with it.
    behind: &'a [u8],
}

impl<'a> Iterator for Pieces<'a> {
    type Item = ProfileElements<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            while let Some((subelement, rest)) = Element::split(self.element) {
                self.element = rest;
                if subelement.id.value() != 0 || !begins(subelement.body) {
                    continue;
                }
                let last = Elements::new(rest).all(|other| other.id.value() != 0);
                return Some(ProfileElements {
                    piece: Elements::new(subelement.body),
                    behind: if last { self.behind } else { &[] },
                });
            }
            let (element, behind) = Element::split(self.behind)?;
            self.behind = behind;
            self.element = match (element.id, element.body) {
                (ElementId::MULTIPLE_BSSID, [_, subelements @ ..]) => subelements,
                _ => &[],
            };
        }
    }
}

impl<'a> Iterator for ProfileElements<'a> {
    type Item = Element<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            match self.piece.next() {
                // The end of an element that was cut itself (IEEE Std 802.11-2024, 10.28.14). None that is read here
                // is so long: what it goes on with is left, and the elements behind it are read.
                Some(element) if element.id == ElementId::FRAGMENT => {}
                Some(element) => return Some(element),
                None => self.piece = self.next_piece()?,
            }
        }
    }
}

/// A set of octets.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Octets([u32; 8]);

impl Octets {
    const NONE: Self = Self([0; 8]);

    const fn bit(octet: u8) -> u32 {
        1_u32.wrapping_shl(octet as u32 % 32)
    }

    fn insert(&mut self, octet: u8) {
        *Index::residue(usize::from(octet / 32)).slot(&mut self.0) |= Self::bit(octet);
    }

    fn has(&self, octet: u8) -> bool {
        Index::residue(usize::from(octet / 32)).read(&self.0) & Self::bit(octet) != 0
    }
}

/// Which elements a network does not have of the frame that tells of it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Own {
    ids: Octets,
    extensions: Octets,
}

impl Own {
    fn insert(&mut self, element: &Element<'_>) {
        match ElementIdExtension::read(element.bytes) {
            Some(extension) => self.extensions.insert(extension.value()),
            None => self.ids.insert(element.id.value()),
        }
    }

    fn has(&self, element: &Element<'_>) -> bool {
        match ElementIdExtension::read(element.bytes) {
            Some(extension) => self.extensions.has(extension.value()),
            None => self.ids.has(element.id.value()),
        }
    }

    /// Those that a Non-Inheritance element lists behind its extension: IDs behind their number, and extensions
    /// behind theirs (IEEE Std 802.11-2024, 9.4.2.239). `None` for a list that runs past the element.
    fn refuse(&mut self, lists: &[u8]) -> Option<()> {
        let (&count, rest) = lists.split_first()?;
        let (ids, rest) = rest.split_at_checked(usize::from(count))?;
        let (&count, rest) = rest.split_first()?;
        let (extensions, _) = rest.split_at_checked(usize::from(count))?;
        ids.iter().for_each(|id| self.ids.insert(*id));
        extensions
            .iter()
            .for_each(|extension| self.extensions.insert(*extension));
        Some(())
    }
}

/// Whether an element is always the transmitting network's, whatever a profile says (IEEE Std 802.11-2024, 9.4.2.44).
fn is_of_the_transmitting(element: &Element<'_>) -> bool {
    match ElementIdExtension::read(element.bytes) {
        Some(extension) => matches!(
            extension,
            ElementIdExtension::HE_CAPABILITIES
                | ElementIdExtension::HE_OPERATION
                | ElementIdExtension::SPATIAL_REUSE_PARAMETER_SET
                | ElementIdExtension::BSS_COLOR_CHANGE_ANNOUNCEMENT
                | ElementIdExtension::MAX_CHANNEL_SWITCH_TIME
                | ElementIdExtension::MULTIPLE_BSSID_CONFIGURATION
                | ElementIdExtension::HE_6_GHZ_BAND_CAPABILITIES
        ),
        None => matches!(
            element.id,
            ElementId::DSSS_PARAMETER_SET
                | ElementId::TIM
                | ElementId::IBSS_PARAMETER_SET
                | ElementId::COUNTRY
                | ElementId::CHANNEL_SWITCH_ANNOUNCEMENT
                | ElementId::QUIET
                | ElementId::IBSS_DFS
                | ElementId::ERP
                | ElementId::HT_CAPABILITIES
                | ElementId::SUPPORTED_OPERATING_CLASSES
                | ElementId::EXTENDED_CHANNEL_SWITCH_ANNOUNCEMENT
                | ElementId::HT_OPERATION
                | ElementId::VHT_CAPABILITIES
                | ElementId::VHT_OPERATION
                | ElementId::WIDE_BANDWIDTH_CHANNEL_SWITCH
                | ElementId::TRANSMIT_POWER_ENVELOPE
                | ElementId::QUIET_CHANNEL
        ),
    }
}

/// Whether an element is of the profile's own form and says nothing of the network's operation.
fn is_of_the_form(element: &Element<'_>) -> bool {
    matches!(
        element.id,
        ElementId::NONTRANSMITTED_BSSID_CAPABILITY | ElementId::MULTIPLE_BSSID_INDEX
    ) || ElementIdExtension::read(element.bytes) == Some(ElementIdExtension::NON_INHERITANCE)
}

/// A network that another one's frame tells of.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Profile<'a> {
    set: BssidSet,
    capability: CapabilityInformation,
    ssid: &'a [u8],
    dtim: Option<ProfileDtim>,
    elements: ProfileElements<'a>,
    own: Own,
    frame: &'a [u8],
}

impl<'a> Profile<'a> {
    /// The profile with `elements`: the capability, the SSID and the index first, in this order (IEEE Std
    /// 802.11-2024, 9.4.2.44). `None` for one that begins otherwise or is damaged.
    fn read(
        size: BssidSetSize,
        transmitting: Bssid,
        elements: ProfileElements<'a>,
        frame: &'a [u8],
    ) -> Option<Self> {
        if !elements.is_whole() {
            return None;
        }
        let mut each = elements.clone();
        let capability = each
            .next()
            .filter(|element| element.id == ElementId::NONTRANSMITTED_BSSID_CAPABILITY)?;
        let &[c0, c1] = capability.body else {
            return None;
        };
        let ssid = each
            .next()
            .filter(|element| element.id == ElementId::SSID)?
            .body;
        let (&index, dtim) = each
            .next()
            .filter(|element| element.id == ElementId::MULTIPLE_BSSID_INDEX)?
            .body
            .split_first()?;
        // A Probe Response has the index alone (9.4.2.72), and a period of zero is none.
        let dtim = match *dtim {
            [period, count, ..] if period != 0 => Some(ProfileDtim { period, count }),
            _ => None,
        };
        // Zero is the transmitting network's own.
        if index == 0 {
            return None;
        }
        let mut own = Own {
            ids: Octets::NONE,
            extensions: Octets::NONE,
        };
        for element in elements.clone() {
            own.insert(&element);
            if let [extension, lists @ ..] = element.body
                && element.id == ElementId::EXTENSION
                && ElementIdExtension::new(*extension) == ElementIdExtension::NON_INHERITANCE
            {
                own.refuse(lists)?;
            }
        }
        Some(Self {
            set: BssidSet::new(size, index, transmitting)?,
            capability: CapabilityInformation::from_bytes([c0, c1]),
            ssid,
            dtim,
            elements,
            own,
            frame,
        })
    }

    /// Whose network it is, and whose beacon this is.
    pub const fn set(&self) -> BssidSet {
        self.set
    }

    /// What the network has in the place of the frame's Capability Information field (IEEE Std 802.11-2024, 9.4.2.70).
    pub const fn capability(&self) -> CapabilityInformation {
        self.capability
    }

    pub const fn ssid(&self) -> &'a [u8] {
        self.ssid
    }

    /// When its group is served; `None` in a Probe Response.
    pub const fn dtim(&self) -> Option<ProfileDtim> {
        self.dtim
    }

    /// The elements that are the network's: its profile's, and behind them those of the frame that it inherits.
    ///
    /// It inherits an element that its profile has none of, by the ID and the ID extension, and does not refuse
    /// (IEEE Std 802.11-2024, 11.1.3.8.4). So of a vendor's elements it has its own alone, or all of the frame's.
    /// What is always the transmitting network's (9.4.2.44) is taken of the frame, though the profile had one too. The
    /// profiles themselves are nobody's.
    pub fn elements(&self) -> impl Iterator<Item = Element<'a>> + Clone + use<'a> {
        let own = self.own;
        let said = self
            .elements
            .clone()
            .filter(|element| !is_of_the_form(element) && !is_of_the_transmitting(element));
        let inherited = Elements::new(self.frame).filter(move |element| {
            element.id != ElementId::MULTIPLE_BSSID
                && (is_of_the_transmitting(element) || !own.has(element))
        });
        said.chain(inherited)
    }
}

#[cfg(test)]
mod tests;
