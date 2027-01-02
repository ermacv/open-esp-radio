//! What a station asks an access point for, and what it negotiates with it
//! from its scan record before any frame: the format once, then the width.

use oer_portable_values_bounded::Set;
use oer_portable_values_power::Dbm;
use oer_protocols_ieee80211_contracts_lower_mac::{
    Channel, HeBssColor, Ieee80211Capabilities, InstanceChannel, PhyFormat, Width,
};
use oer_protocols_ieee80211_core_upper_mac::phy_mode::{
    HePeer, NegotiatedPhy, PeerFormat, PhyMode,
};
use oer_protocols_ieee80211_core_upper_mac::protection::{
    BasicRates, BssProtection, TxopRtsThreshold, Widest,
};
use oer_protocols_ieee80211_wire::channel::ChannelWidth;
use oer_protocols_ieee80211_wire::channel_switch::OperatingClassSaid;
use oer_protocols_ieee80211_wire::coexistence::HtWidth;
use oer_protocols_ieee80211_wire::he::{
    HeCapabilities, HeOperation, parse_he_capabilities, parse_he_operation,
};
use oer_protocols_ieee80211_wire::phy::{
    HtGuardInterval, HtRate, LegacyRate, PhyRate, PpduBandwidth,
};
use oer_protocols_ieee80211_wire::rates::{MembershipSelector, membership_selectors};
use oer_protocols_ieee80211_wire::station::{HeUlMuPowerCapability, StaPowerCapability};
use oer_protocols_ieee80211_wire::station_beacon::HtOperationSaid;
use oer_protocols_ieee80211_wire::status::StatusCode;

use crate::policy::UnmetHe;

/// Whether the station meets what its network's basic HE set asks of its members.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HeDemand {
    /// It does, or the link is one without HE, of which nothing of HE is asked.
    Met,
    /// It does not, and neither does the access point: it was disregarded ([`UnmetHe::Disregarded`]).
    Disregarded,
}

/// How a station over a port of `K` is an HE one in the BSS of these: the access point has one
/// stream of HE both ways, and the port has each HE-MCS and each stream that the BSS asks of its
/// members, both ways. A station that lacks one does not join as an HE one
/// (IEEE Std 802.11-2024, 26.17.1), unless the access point lacks one of them itself and `unmet` disregards
/// that. `None`: it is none.
fn he_serves<K: Ieee80211Capabilities>(
    capabilities: HeCapabilities,
    operation: HeOperation,
    unmet: UnmetHe,
) -> Option<HeDemand> {
    let asked = operation.basic_mcs_nss();
    if !capabilities.has_one_stream() {
        return None;
    }
    if asked.is_within(K::CAPS.he_one_stream()) {
        return Some(HeDemand::Met);
    }
    let its_own = asked.is_met_by(capabilities.receive_mcs_map)
        && asked.is_met_by(capabilities.transmit_mcs_map);
    match unmet {
        UnmetHe::Disregarded if !its_own => Some(HeDemand::Disregarded),
        UnmetHe::Disregarded | UnmetHe::Binding => None,
    }
}

/// Whether `access_point` offers HE as a station over a port of `K` needs it: both of its elements, which
/// parse and say what [`he_serves`] asks.
fn he_offered<K: Ieee80211Capabilities>(
    access_point: &oer_protocols_ieee80211_wire::scan::ScanRecord,
    unmet: UnmetHe,
) -> bool {
    let capabilities = parse_he_capabilities(access_point.he_capability_ie_bytes());
    let operation = parse_he_operation(access_point.he_operation_ie_bytes());
    match (capabilities, operation) {
        (Ok(capabilities), Ok(operation)) => {
            he_serves::<K>(capabilities, operation, unmet).is_some()
        }
        _ => false,
    }
}

/// The first of what the BSS of `access_point` asks of its members that a station of `format` in it does
/// not meet. A selector that is not known is one of them: with it the station does not try to join
/// (IEEE Std 802.11-2024, 11.1.4.6).
///
/// Hash to element is met whatever key the join takes: the station has it, and networks that take a
/// pre-shared key beside SAE ask for it too.
fn not_met(
    access_point: &oer_protocols_ieee80211_wire::scan::ScanRecord,
    format: PhyFormat,
) -> Option<MembershipSelector> {
    membership_selectors(
        access_point.supported_rates_bytes(),
        access_point.extended_supported_rates_bytes(),
    )
    .find(|asked| match *asked {
        MembershipSelector::HT => format == PhyFormat::NonHt,
        MembershipSelector::HE => format != PhyFormat::He,
        MembershipSelector::SAE_HASH_TO_ELEMENT => false,
        _ => true,
    })
}

/// Why no PHY was negotiated with an access point.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotNegotiated {
    /// It offers no format the request admits.
    NoAdmittedFormat,
    /// It asks this of its members, which the station does not meet in the format that it would join
    /// with, or does not know.
    NotAMember(MembershipSelector),
    /// It offers HE and lacks HT Capabilities with a one-stream MCS, which every HE
    /// station of its band has: its elements contradict each other, and no other
    /// format is taken in place of HE.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 4.3.16: in the 2.4 GHz band an HE STA is also
    /// an HT STA.
    HeWithoutHtCapabilities,
}

/// The power elements an HE Association Request carries on one channel:
/// the Power Capability and the HE UL-MU power capability, which the
/// composition computes from that channel's transmit ceiling
/// ([`crate::machine::ScanChannel`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaHePower {
    pub power_capability: StaPowerCapability,
    pub ul_mu_power: HeUlMuPowerCapability,
}

/// Why the powers of a channel have no elements.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HePowerError {
    /// The most that is sent at is less than the least that the radio sends at.
    BelowTheLeast,
    /// An HE-MCS has more power than HE-MCS 0.
    AboveMcs0,
}

impl StaHePower {
    /// Of `least`, the least that the radio sends at, and the most of each HE-MCS from 0 to 9 on the
    /// channel.
    ///
    /// # Errors
    ///
    /// [`HePowerError`].
    pub const fn new(least: Dbm, powers: [Dbm; 10]) -> Result<Self, HePowerError> {
        let [first, ..] = powers;
        let Ok(power_capability) = StaPowerCapability::new(least, first) else {
            return Err(HePowerError::BelowTheLeast);
        };
        let Ok(ul_mu_power) = HeUlMuPowerCapability::new(powers) else {
            return Err(HePowerError::AboveMcs0);
        };
        Ok(Self {
            power_capability,
            ul_mu_power,
        })
    }
}

/// What a station asks an access point for: the formats it admits and the
/// widest width it may use, checked against what the chip `K` offers. A
/// request of constants is built in a const item, where one outside the
/// chip does not compile; one that arrives at run time gets the same answer
/// as a handled error. The power elements an HE request carries are the
/// station's fact ([`StaConfig::he_power`](crate::machine::StaConfig::he_power)).
pub struct StaPhyRequest<K> {
    formats: Set<PhyFormat>,
    widest: Width,
    brand: core::marker::PhantomData<fn() -> K>,
}

impl<K> PartialEq for StaPhyRequest<K> {
    fn eq(&self, other: &Self) -> bool {
        self.formats == other.formats && self.widest == other.widest
    }
}

impl<K> Eq for StaPhyRequest<K> {}

impl<K> core::fmt::Debug for StaPhyRequest<K> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("StaPhyRequest")
            .field("formats", &self.formats)
            .field("widest", &self.widest)
            .finish()
    }
}

impl<K> Clone for StaPhyRequest<K> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K> Copy for StaPhyRequest<K> {}

/// Why a request is none.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaPhyRequestError {
    /// It admits no format.
    NoFormat,
    /// It admits a format the chip offers at no width.
    FormatNotOffered(PhyFormat),
    /// No format it admits is offered at its widest width.
    WidthNotOffered(Width),
}

impl<K: Ieee80211Capabilities> StaPhyRequest<K> {
    /// A request of `formats` up to `widest`: each format offered by the
    /// chip at some width, and the widest width offered for one of them.
    pub const fn new(formats: Set<PhyFormat>, widest: Width) -> Result<Self, StaPhyRequestError> {
        let offered = K::CAPS.formats;
        let mut admitted_widest = false;
        let mut any = false;
        let mut remaining: &[PhyFormat] = &[PhyFormat::NonHt, PhyFormat::Ht, PhyFormat::He];
        while let [format, rest @ ..] = remaining {
            remaining = rest;
            let format = *format;
            if !formats.includes(format.set()) {
                continue;
            }
            any = true;
            let widths = offered.of(format);
            if widths.is_empty() {
                return Err(StaPhyRequestError::FormatNotOffered(format));
            }
            admitted_widest = admitted_widest || widths.includes(widest.set());
        }
        if !any {
            return Err(StaPhyRequestError::NoFormat);
        }
        if !admitted_widest {
            return Err(StaPhyRequestError::WidthNotOffered(widest));
        }
        Ok(Self {
            formats,
            widest,
            brand: core::marker::PhantomData,
        })
    }
}

impl<K> StaPhyRequest<K> {
    /// The formats it admits.
    pub const fn formats(&self) -> Set<PhyFormat> {
        self.formats
    }

    /// The widest width it may use.
    pub const fn widest(&self) -> Width {
        self.widest
    }
}

impl<K: Ieee80211Capabilities> StaPhyRequest<K> {
    /// The width that it asks HT at.
    const fn ht_width(self) -> Width {
        match self.widest {
            Width::Mhz40 if K::CAPS.formats.ht.includes(Width::Mhz40.set()) => Width::Mhz40,
            _ => Width::Mhz20,
        }
    }

    /// Those of `wide` that a join under it may take.
    pub(crate) fn wide<C>(self, wide: &[C]) -> &[C] {
        match self.ht_width() {
            Width::Mhz40 if self.formats.includes(PhyFormat::Ht.set()) => wide,
            _ => &[],
        }
    }

    /// The most that a station under it is before it has a network, `wide` its 40 MHz channels: what
    /// it says of itself to whoever it asks. One that admits HE says HE, and 20 MHz with it: an HE station
    /// that is not able of 40 MHz with HE says the same of HT beside it (IEEE Std 802.11-2024, 26.17.1),
    /// though it may join as an HT one of 40 MHz.
    pub(crate) fn unassociated<C>(self, wide: &[C]) -> PhyMode {
        if self.formats.contains(PhyFormat::He) {
            PhyMode::HE
        } else if self.formats.contains(PhyFormat::Ht) {
            PhyMode::ht(if self.wide(wide).is_empty() {
                Width::Mhz20
            } else {
                Width::Mhz40
            })
        } else {
            PhyMode::NON_HT
        }
    }
}

/// The PHY and channel a join of `access_point`, scanned on `scanned`,
/// takes under `request`, decided from its scan record before any frame.
///
/// The format first: HE where the request admits it and the access point
/// offers it, at 20 MHz on `scanned`, with the station's
/// `he_power`, which a set with HE has for each channel ([`crate::machine::ScanChannel`]); else HT where both
/// admit it, with 40 MHz where the request's widest width, the widths HT is offered at and the access
/// point's HT Capabilities allow it and one of `wide` has `scanned`'s primary, else with 20 MHz. That is what the
/// station **can**, which its request says and which holds for the link; the channel is what the network
/// **runs at**: the one of `wide` whose secondary its HT elements name, and `scanned` where they name none. The link
/// follows the network from there ([`StaAssociatedPeer::widest`]); else non-HT where the request admits it. An HT Capabilities element
/// that does not parse, or names no one-stream MCS, is none. Where the BSS's Basic HT-MCS Set names
/// one that the station's port does not send, the station is no HT station there, and no HE one
/// (IEEE Std 802.11-2024, 6.5.4.2.4), and joins at 40 MHz only with each of them at that width
/// (11.15.2). Where its Basic HE-MCS And NSS Set names what the port has not, the station is no HE
/// station there and joins as an HT one, whose request says nothing of HE; where the access point itself has
/// not all of that set, `unmet` says what the demand is.
///
/// The network may ask of its members what the format that is chosen so does not meet
/// ([`NotNegotiated::NotAMember`]).
///
/// A station that sends at 40 MHz in the 2.4 GHz band has to have a means of noticing devices that are
/// not IEEE 802.11 (11.15.4.1). The port's carrier sense is that means: it holds the channel busy by
/// the energy on it, whoever sends.
///
/// # Errors
///
/// [`NotNegotiated`].
pub fn negotiate<C: InstanceChannel>(
    request: &StaPhyRequest<C::Caps>,
    (he_power, unmet): (Option<HeUlMuPowerCapability>, UnmetHe),
    access_point: &oer_protocols_ieee80211_wire::scan::ScanRecord,
    wide: &[C],
    scanned: C,
) -> Result<(C, NegotiatedPhy), NotNegotiated> {
    let (channel, phy) = chosen(*request, (he_power, unmet), access_point, wide, scanned)?;
    match not_met(access_point, phy.mode().format()) {
        Some(asked) => Err(NotNegotiated::NotAMember(asked)),
        None => Ok((channel, phy)),
    }
}

/// The format and the width of [`negotiate`], whatever the network asks of its members.
fn chosen<C: InstanceChannel>(
    request: StaPhyRequest<C::Caps>,
    (he_power, unmet): (Option<HeUlMuPowerCapability>, UnmetHe),
    access_point: &oer_protocols_ieee80211_wire::scan::ScanRecord,
    wide: &[C],
    scanned: C,
) -> Result<(C, NegotiatedPhy), NotNegotiated> {
    let formats = request.formats();
    let peer = access_point.ht_peer_capabilities();
    let basic = access_point.basic_ht_mcs();
    let has_basic = |on: Channel, bandwidth| {
        basic.is_none_or(|basic| {
            basic.is_within(|mcs| {
                HtRate::new(mcs, bandwidth, HtGuardInterval::Normal)
                    .is_some_and(|rate| C::Caps::CAPS.supports_rate(PhyRate::Ht(rate), on))
            })
        })
    };
    let is_ht = has_basic(scanned.channel(), PpduBandwidth::Mhz20);
    if formats.contains(PhyFormat::He)
        && is_ht
        && he_offered::<C::Caps>(access_point, unmet)
        && let Some(he_power) = he_power
    {
        return Ok((
            scanned,
            NegotiatedPhy::He {
                peer: peer.ok_or(NotNegotiated::HeWithoutHtCapabilities)?,
                he_ul_mu_power: he_power,
            },
        ));
    }
    if formats.contains(PhyFormat::Ht)
        && is_ht
        && let Some(peer) = peer
    {
        let primary = scanned.channel();
        let mut own = request.wide(wide).iter().copied().filter(|channel| {
            let channel = channel.channel();
            channel.band() == primary.band()
                && channel.primary() == primary.primary()
                && has_basic(channel, PpduBandwidth::Mhz40)
        });
        let (channel, able) = match access_point.wide_channel(primary) {
            Some(operates) => match own.find(|channel| channel.channel() == operates) {
                Some(channel) => (channel, true),
                None => (scanned, false),
            },
            None => (scanned, peer.supports_40_mhz() && own.next().is_some()),
        };
        let width = match able {
            true => Width::Mhz40,
            false => Width::Mhz20,
        };
        return Ok((channel, NegotiatedPhy::Ht { width, peer }));
    }
    formats
        .contains(PhyFormat::NonHt)
        .then_some((scanned, NegotiatedPhy::NonHt))
        .ok_or(NotNegotiated::NoAdmittedFormat)
}

/// The ERP protection one frame's ERP elements ask for: the station's one
/// fold for scan results and beacons alike. A BSS sends one ERP element;
/// repeats are malformed, and protection fails closed while the rest of the
/// frame stays usable: every bit any of them asserts counts. No element asks
/// for nothing. Elements that cannot be read ask for Use Protection and long
/// preambles. Each frame decides on its own; a later frame's elements
/// replace an earlier one's.
pub fn erp_protection(
    elements: Result<
        oer_protocols_ieee80211_wire::protection::ErpElements<'_>,
        oer_protocols_ieee80211_wire::protection::ErpElementsError,
    >,
) -> oer_protocols_ieee80211_wire::protection::ErpProtection {
    use oer_protocols_ieee80211_wire::protection::ErpProtection;
    match elements {
        Ok(elements) => elements
            .information()
            .map(ErpProtection::new)
            .fold(ErpProtection::NONE, ErpProtection::or),
        Err(_) => ErpProtection::new(
            oer_protocols_ieee80211_wire::protection::ErpInformation::from_bytes([0])
                .with_use_protection(true)
                .with_barker(true),
        ),
    }
}

/// What a station keeps of an access point that it associated with by HE.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaHePeer {
    pub peer: HePeer,
    /// What the station's MAC follows of the association: what the access point's HE elements said as it was made, the
    /// AID and the access point's Minimum MPDU Start Spacing, in the color that the BSS has now.
    pub association: oer_protocols_ieee80211_contracts_lower_mac::HeAssociation,
}

/// What an associated station knows of its access point: what it receives in the
/// format of the link and the facts its transmitter follows, from the
/// access point's scan record and its Association Response.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaAssociatedPeer {
    pub format: PeerFormat<StaHePeer>,
    pub legacy_rates: oer_protocols_ieee80211_core_upper_mac::rate_control::NegotiatedLegacyRates,
    /// The protection facts of the BSS as the association found them; its beacons change them.
    pub protection: oer_protocols_ieee80211_core_upper_mac::protection::BssProtection,
    /// How far its beacons are apart, as the scan found them; the last of them says it anew.
    pub beacons: oer_protocols_ieee80211_wire::tsf::BeaconInterval,
    /// For how long it keeps a station that sends it nothing, where it said so.
    pub max_idle: Option<oer_protocols_ieee80211_wire::management::MaxIdlePeriod>,
    /// What it said last of the network's width.
    pub width: NetworkWidth,
    /// Whether the station meets what its basic HE set asks.
    pub demand: HeDemand,
}

/// What an access point said last of how wide its network is, in two elements that come apart.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NetworkWidth {
    /// By its HT Operation element.
    pub operates: ChannelWidth,
    /// By the operating class that it named, 20 MHz until it names one (IEEE Std 802.11-2024,
    /// 11.15.4.2, the variable 40MHzOperatingClass).
    pub class: Width,
}

impl NetworkWidth {
    /// What it is behind a frame of the access point that says this; an element that the frame has not
    /// changes nothing.
    pub fn hears(&mut self, operation: HtOperationSaid, class: OperatingClassSaid) {
        if let HtOperationSaid::Operates { width, .. } = operation {
            self.operates = width;
        }
        if let OperatingClassSaid::Operates(class) = class {
            self.class = if class.is_40_mhz() {
                Width::Mhz40
            } else {
                Width::Mhz20
            };
        }
    }
}

/// Why the associated peer could not be derived.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaAssociatedPeerError {
    /// The Association Response refused the association with this status.
    Rejected(StatusCode),
    /// The access point has no non-HT rate that the station's port sends on their channel:
    /// nothing could go to it, control frames and retries among it.
    NoCommonRate,
    /// An HE association whose Association Response's HE Capabilities do
    /// not parse.
    HeCapabilities(oer_protocols_ieee80211_wire::he::HeElementError),
    /// An HE association whose Association Response's HE Operation does not
    /// parse.
    HeOperation(oer_protocols_ieee80211_wire::he::HeElementError),
    /// An HE association whose Association Response's HE elements give no
    /// peer state.
    HePeer(oer_protocols_ieee80211_wire::he::HeElementError),
    /// An HE association whose Association Response's HE Capabilities no
    /// longer have HE-MCS 0 to 7 of one stream both ways, or whose HE Operation asks of the members
    /// what the station's port has not: a change from the scanned access point.
    HeUnsupported,
    /// An HE association whose Association Response repeats an HE element or
    /// carries one longer than the station keeps.
    HeElementsUnusable,
    /// An HE association whose AID or HE parameters lie outside their
    /// fields.
    HeAssociation(oer_protocols_ieee80211_contracts_lower_mac::HeAssociationError),
    /// The Association Response to an HT request has no HT Capabilities, and the station's request
    /// admits no non-HT link.
    HtNotGranted,
}

impl StaAssociatedPeerError {
    /// Whether the access point did not set up the HE association the
    /// station asked for.
    pub const fn he(self) -> bool {
        matches!(
            self,
            Self::HeCapabilities(_)
                | Self::HeOperation(_)
                | Self::HePeer(_)
                | Self::HeUnsupported
                | Self::HeElementsUnusable
                | Self::HeAssociation(_)
        )
    }
}

impl StaAssociatedPeer {
    /// Its network has the color `color` from now on; without HE it has none.
    pub(crate) const fn hears_color(&mut self, color: HeBssColor) {
        if let PeerFormat::He { he, .. } = &mut self.format {
            he.association = he.association.in_color(color);
        }
    }

    /// What the station's rate control knows of its access point.
    pub fn rate_peer(&self) -> oer_protocols_ieee80211_core_upper_mac::rate_control::RatePeer {
        oer_protocols_ieee80211_core_upper_mac::rate_control::RatePeer {
            legacy_rates: self.legacy_rates,
            format: self.format.map(|he| he.peer),
        }
    }

    /// How wide a PPDU to it may be on `channel`. At 40 MHz one goes only where the access point
    /// receives that width, its network is that wide on the station's own two channels, and it named an
    /// operating class of 40 MHz (IEEE Std 802.11-2024, 11.15.4.2).
    pub fn widest(&self, channel: Channel) -> Widest {
        let stands = channel.width();
        let takes = self.format.ht().is_some_and(|ht| ht.supports_40_mhz());
        let wide = self.width.operates == stands && self.width.class == Width::Mhz40 && takes;
        if stands == ChannelWidth::Mhz20 || wide {
            Widest::Channel
        } else {
            Widest::Mhz20
        }
    }

    /// The channel of `stands`'s primary on which the network runs, where that is not `stands` and the station may send
    /// there: a wider one, or one on the other side. `None` where the port hears all that comes: a network that narrowed is
    /// heard on the wider channel as well. An association that is not able of 40 MHz has none.
    pub fn wider(&self, stands: Channel) -> Option<Channel> {
        let operates = self.width.operates;
        if operates == ChannelWidth::Mhz20
            || operates == stands.width()
            || self.format.mode().ht_width() != HtWidth::Mhz40
        {
            return None;
        }
        Channel::new(stands.band(), stands.number(), operates).ok()
    }

    /// The peer `access_point`, whose ERP elements ask for `erp`, became by
    /// `response` to an association with `phy`, of a station whose request admits `formats`. The HT
    /// elements of the response are the link's, and the scan's chose the request; where a response to
    /// an HT request has no HT Capabilities the link is a non-HT one, if the request admits that. An HE20 association takes
    /// its HE facts from the response's HE elements, which must admit HE20
    /// as the scanned ones did, by the same `unmet`; the scan's HE elements serve other modes. The
    /// packet padding is the HE association's, read with its peer state; an
    /// association without HE reads none.
    ///
    /// Of its non-HT rates the station keeps those that its port sends on `channel`. So a
    /// linked access point always has a rate, whatever its rate controller answers.
    ///
    /// # Errors
    ///
    /// What the association lacks: a rate both sides have among it.
    pub fn derive<C: InstanceChannel>(
        access_point: &oer_protocols_ieee80211_wire::scan::JoinRecord,
        erp: oer_protocols_ieee80211_wire::protection::ErpProtection,
        response: &oer_protocols_ieee80211_wire::station::AssociationResponse,
        (formats, phy, unmet): (Set<PhyFormat>, NegotiatedPhy, UnmetHe),
        channel: C,
    ) -> Result<Self, StaAssociatedPeerError> {
        use oer_protocols_ieee80211_wire::{he::parse_he_peer_state, protection::HtProtectionMode};
        if response.status_code != StatusCode::SUCCESS {
            return Err(StaAssociatedPeerError::Rejected(response.status_code));
        }
        let mut demand = HeDemand::Met;
        let mut he_txop_rts_threshold = TxopRtsThreshold::Off;
        let format = match phy {
            NegotiatedPhy::NonHt => PeerFormat::NonHt,
            NegotiatedPhy::Ht { width, .. } => match response.ht_peer {
                Some(ht) => PeerFormat::Ht { width, ht },
                None if formats.contains(PhyFormat::NonHt) => PeerFormat::NonHt,
                None => return Err(StaAssociatedPeerError::HtNotGranted),
            },
            NegotiatedPhy::He { peer, .. } => {
                let peer = response.ht_peer.unwrap_or(peer);
                let he = &response.he;
                if he.unusable() {
                    return Err(StaAssociatedPeerError::HeElementsUnusable);
                }
                let (capability, operation) = (he.capability(), he.operation());
                // One that is missing does not parse.
                let capabilities = parse_he_capabilities(capability)
                    .map_err(StaAssociatedPeerError::HeCapabilities)?;
                let said =
                    parse_he_operation(operation).map_err(StaAssociatedPeerError::HeOperation)?;
                demand = he_serves::<C::Caps>(capabilities, said, unmet)
                    .ok_or(StaAssociatedPeerError::HeUnsupported)?;
                let state =
                    parse_he_peer_state(operation).map_err(StaAssociatedPeerError::HePeer)?;
                he_txop_rts_threshold = TxopRtsThreshold::Off.after(state.rts_threshold());
                // SOURCE(esp32s31): complete pinned `libnet80211.a[wl_cnx.o]::ic_set_sta`
                // +0x140..0x150 passes the peer's A-MPDU Parameters bits 4:2 (its
                // Minimum MPDU Start Spacing, IEEE Std 802.11-2024, 9.4.2.54.3) and
                // the AID to `hal_he_set_mmss_and_aid`.
                let association = oer_protocols_ieee80211_contracts_lower_mac::HeAssociation::new(
                    &state,
                    response.association_id,
                    peer.ampdu_parameters().spacing(),
                )
                .map_err(StaAssociatedPeerError::HeAssociation)?;
                PeerFormat::He {
                    ht: peer,
                    he: StaHePeer {
                        peer: HePeer {
                            capabilities,
                            extended_range_single_user_permitted: state
                                .extended_range_single_user_permitted(),
                        },
                        association,
                    },
                }
            }
        };
        // In a 40 MHz BSS DSSS and CCK go only where its access point allows them
        // (IEEE Std 802.11-2024, 11.15.8).
        let ofdm_alone = matches!(
            format,
            PeerFormat::Ht { width: Width::Mhz40, ht } if !ht.allows_dsss_cck_in_40_mhz()
        );
        let sent = |rate: LegacyRate| {
            (rate.is_ofdm() || !ofdm_alone)
                && C::Caps::CAPS.supports_rate(PhyRate::Legacy(rate), channel.channel())
        };
        let operation = match response.ht_operation {
            HtOperationSaid::Nothing => access_point.ht_operation,
            said @ HtOperationSaid::Operates { .. } => said,
        };
        let mut width = NetworkWidth {
            operates: ChannelWidth::Mhz20,
            class: Width::Mhz20,
        };
        width.hears(operation, response.class);
        Ok(Self {
            format,
            width,
            demand,
            beacons: access_point.beacon_interval,
            max_idle: response.max_idle,
            legacy_rates:
                oer_protocols_ieee80211_core_upper_mac::rate_control::NegotiatedLegacyRates::from_rate_elements(
                    access_point.supported_rates_bytes(),
                    access_point.extended_supported_rates_bytes(),
                )
                .and_then(|rates| rates.carried(sent))
                .ok_or(StaAssociatedPeerError::NoCommonRate)?,
            protection: BssProtection {
                erp,
                ht: match operation {
                    HtOperationSaid::Nothing => HtProtectionMode::None,
                    HtOperationSaid::Operates { protection, .. } => protection,
                },
                he_txop_rts_threshold,
                basic_rates: BasicRates::from_rate_elements(
                    access_point.supported_rates_bytes(),
                    access_point.extended_supported_rates_bytes(),
                ),
                short_preamble: access_point.capability_info
                .short_preamble(),
            },
        })
    }

    /// The EDCA parameters the station's interface contends with: those
    /// of the Association Response's WMM Parameter element, else those the
    /// scan heard, else the standard defaults of a QoS BSS, or the DCF's
    /// in a BSS without WMM.
    pub fn granted_edca(
        access_point: &oer_protocols_ieee80211_wire::scan::JoinRecord,
        response: &oer_protocols_ieee80211_wire::station::AssociationResponse,
    ) -> oer_protocols_ieee80211_wire::extensions::wmm::WmmParameterSet {
        use oer_protocols_ieee80211_wire::extensions::wmm::WmmParameterSet;
        let said = response.wmm_parameters;
        match said.or_else(|| access_point.wmm_parameters()) {
            Some(parameters) => parameters,
            None if access_point.wmm_ie_bytes().is_empty() => WmmParameterSet::DCF,
            None => WmmParameterSet::WMM_DEFAULT,
        }
    }
}

#[cfg(test)]
mod tests;
