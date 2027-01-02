//! Zeroizing group-key owners, key-data construction and parsing.
//!
//! Received bytes reach this module; nothing here panics on them.

use super::{
    KdeDataType, RSN_GTK_LEN, RSN_IGTK_LEN, RSN_PLAIN_KEY_DATA_CAPACITY, RsnFrameError, Zeroize,
    ZeroizeOnDrop,
};
use crate::announced::{AnnouncedParameters, RsnParametersDigest};
use crate::bip::BipPacketNumber;
use oer_portable_crypto_contracts_engine::Aes128Key;
use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_crypto_contracts_engine::random::{RandomRefused, RandomSource};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_wire::bip::{BigtkKeyId, BipKeyId, IgtkKeyId};
use oer_protocols_ieee80211_wire::ccmp::GroupKeyId;
use oer_protocols_ieee80211_wire::eapol::{
    GtkKde, GtkKdeInfo, IgtkKde, Kde, KeyDataElements, key_data_padding,
};
use oer_protocols_ieee80211_wire::element::ElementId;
use oer_protocols_ieee80211_wire::security::GroupManagementCipher;
use oer_protocols_ieee80211_wire::security::overriding::RsnParameters;
use oer_protocols_ieee80211_wire::security::transition::PersonalTransition;
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

#[derive(Zeroize, ZeroizeOnDrop)]
pub struct RsnGtk {
    #[zeroize(skip)]
    key_id: GroupKeyId,
    key: Ccmp128Key,
}

impl RsnGtk {
    /// Copy borrowed key data straight into its zeroizing protocol owner.
    pub const fn new(key_id: GroupKeyId, key: &[u8; RSN_GTK_LEN]) -> Self {
        Self {
            key_id,
            key: Ccmp128Key::new(key),
        }
    }

    /// A fresh GTK of `random`; what the draw passed through is erased.
    ///
    /// # Errors
    ///
    /// The source refused the draw.
    pub fn draw<R: RandomSource>(
        key_id: GroupKeyId,
        random: &mut R,
    ) -> Result<Self, RandomRefused> {
        let mut octets = Zeroizing::new([0; RSN_GTK_LEN]);
        random.fill(octets.as_mut_slice())?;
        Ok(Self::new(key_id, &octets))
    }

    pub const fn key_id(&self) -> GroupKeyId {
        self.key_id
    }

    /// The GTK, a CCMP-128 temporal key, lent.
    pub const fn key(&self) -> &Ccmp128Key {
        &self.key
    }

    /// A second owner of the GTK, for its installation.
    pub const fn install_key(&self) -> Ccmp128Key {
        Ccmp128Key::new(self.key.as_bytes())
    }
}

/// The octets of an integrity group temporal key (IGTK, IEEE Std 802.11-2024, 12.7.1.5), the BIP-CMAC-128 key
/// of group-addressed management frames alone, or of a beacon one (BIGTK, 12.7.1.7). Which it is
/// [`RsnIntegrityKey`]'s type says.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct Igtk(Aes128Key);

impl Igtk {
    const fn copy_from(bytes: &[u8; RSN_IGTK_LEN]) -> Self {
        Self(Aes128Key::copy_from(bytes))
    }

    /// Lend the key's octets, for its KDE.
    pub const fn as_bytes(&self) -> &[u8; RSN_IGTK_LEN] {
        self.0.as_bytes()
    }

    /// Lend the key to an AES-128 engine.
    pub const fn aes_key(&self) -> &Aes128Key {
        &self.0
    }

    /// A second zeroizing owner of the same key, for a BIP owner.
    pub(crate) const fn second_owner(&self) -> Self {
        Self::copy_from(self.0.as_bytes())
    }

    /// Whether `other` holds the same key, by the same steps for every pair.
    pub(crate) fn same_as(&self, other: &Self) -> bool {
        self.as_bytes().ct_eq(other.as_bytes()).into()
    }
}

/// Integrity group temporal key of protected management frames, from an
/// IGTK KDE: its key identifier is 4 or 5.
pub type RsnIgtk = RsnIntegrityKey<IgtkKeyId>;

/// Beacon integrity group temporal key, from a BIGTK KDE: its key identifier is 6 or 7.
///
/// It verifies no frame of an IGTK's:
///
/// ```compile_fail,E0308
/// use oer_protocols_ieee80211_core_security_rsn::bip::BipReceiver;
/// use oer_protocols_ieee80211_core_security_rsn::frames::{RsnBigtk, RsnIgtk};
/// fn renewed(igtk: &RsnIgtk, bigtk: &RsnBigtk) {
///     BipReceiver::new(igtk).rekey(bigtk);
/// }
/// ```
pub type RsnBigtk = RsnIntegrityKey<BigtkKeyId>;

/// A key of BIP with its identifier `I`, the packet number the next
/// BIP frame must exceed, and the BIP-CMAC-128 key.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct RsnIntegrityKey<I: BipKeyId> {
    /// Public: only the key material needs erasure.
    #[zeroize(skip)]
    key_id: I,
    #[zeroize(skip)]
    packet_number: BipPacketNumber,
    key: Igtk,
}

impl<I: BipKeyId> RsnIntegrityKey<I> {
    pub const fn new(key_id: I, packet_number: BipPacketNumber, key: &[u8; RSN_IGTK_LEN]) -> Self {
        Self {
            key_id,
            packet_number,
            key: Igtk::copy_from(key),
        }
    }

    /// A fresh key of `random`, none of whose packet numbers was used; what
    /// the draw passed through is erased.
    ///
    /// # Errors
    ///
    /// The source refused the draw.
    pub fn draw<R: RandomSource>(key_id: I, random: &mut R) -> Result<Self, RandomRefused> {
        let mut octets = Zeroizing::new([0; RSN_IGTK_LEN]);
        random.fill(octets.as_mut_slice())?;
        Ok(Self::new(key_id, BipPacketNumber::ZERO, &octets))
    }

    pub const fn key_id(&self) -> I {
        self.key_id
    }

    pub const fn packet_number(&self) -> BipPacketNumber {
        self.packet_number
    }

    pub const fn key(&self) -> &Igtk {
        &self.key
    }
}

/// The group keys one key-data body delivers: the GTK, and the IGTK when
/// the association protects its management frames, with the BIGTK where its access point
/// protects its beacons too. With them what a Message 3 says of its network.
pub struct RsnGroupKeys {
    pub gtk: RsnGtk,
    pub igtk: Option<RsnIgtk>,
    pub bigtk: Option<RsnBigtk>,
    /// Nothing in a Group Message 1, which does not say it.
    pub transition: PersonalTransition,
}

#[derive(Zeroize, ZeroizeOnDrop)]
pub struct RsnPlainKeyData<const N: usize = RSN_PLAIN_KEY_DATA_CAPACITY> {
    bytes: heapless::Vec<u8, N>,
}

impl<const N: usize> RsnPlainKeyData<N> {
    /// Message 3's key data: `elements`, the authenticator's RSN element, its RSNXE and those that
    /// override them, exactly as it advertises them, the GTK KDE and, when management
    /// frames are protected, the IGTK KDE, and what `transition` says, padded as IEEE 802.11 12.7.2
    /// requires.
    pub fn build(
        elements: [&[u8]; 3],
        gtk: &RsnGtk,
        igtk: Option<&RsnIgtk>,
        transition: PersonalTransition,
    ) -> Result<Self, RsnFrameError> {
        // Filled in its place: what a refusal leaves of a key is erased with it.
        let mut data = Self {
            bytes: heapless::Vec::new(),
        };
        for element in elements {
            data.push(element)?;
        }
        data.group_keys(gtk, igtk)?;
        match transition {
            PersonalTransition::Over => data.push(&PersonalTransition::over())?,
            PersonalTransition::Unsaid => {}
        }
        data.padded()
    }

    /// A Group Message 1's key data (IEEE Std 802.11-2024, 12.7.7.2): the GTK and, for a client that protects
    /// its management frames, the IGTK.
    ///
    /// # Errors
    ///
    /// They have no room.
    pub fn group(gtk: &RsnGtk, igtk: Option<&RsnIgtk>) -> Result<Self, RsnFrameError> {
        let mut data = Self {
            bytes: heapless::Vec::new(),
        };
        data.group_keys(gtk, igtk)?;
        data.padded()
    }

    fn group_keys(&mut self, gtk: &RsnGtk, igtk: Option<&RsnIgtk>) -> Result<(), RsnFrameError> {
        self.push(
            &GtkKde {
                info: GtkKdeInfo::new(gtk.key_id),
                key: gtk.key().as_bytes(),
            }
            .encode(),
        )?;
        if let Some(igtk) = igtk {
            self.push(
                &IgtkKde {
                    key_id: igtk.key_id().field(),
                    packet_number: igtk.packet_number().to_bytes(),
                    key: igtk.key().as_bytes(),
                }
                .encode(),
            )?;
        }
        Ok(())
    }

    /// Padded as IEEE Std 802.11-2024, 12.7.2, requires.
    fn padded(mut self) -> Result<Self, RsnFrameError> {
        let padding = key_data_padding(&self.bytes);
        self.push(padding)?;
        Ok(self)
    }

    fn push(&mut self, octets: &[u8]) -> Result<(), RsnFrameError> {
        self.bytes
            .extend_from_slice(octets)
            .map_err(|_| RsnFrameError::CapacityExceeded)
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.bytes.as_slice()
    }
}

/// Which elements a key-data body has to carry beside the group-key KDEs.
enum KeyDataContext<'a> {
    /// Pairwise Message 3: what the access point announced of its RSN parameters.
    Message3(AnnouncedParameters<'a>),
    /// Group Message 1: none.
    GroupMessage1,
}

/// Whether the key data `bytes` of a Message 3 names the network `name`, once.
///
/// # Errors
///
/// It names none, another, or several.
///
/// SOURCE: IEEE Std 802.11-2024, 12.7.6.6: the SSID element "bitwise matches the SSID indicated in the SSID element in
/// the (Re)Association Request frame".
pub(crate) fn is_named(bytes: &[u8], name: &[u8]) -> Result<(), RsnFrameError> {
    let mut named = Err(RsnFrameError::MissingName);
    for element in KeyDataElements::new(bytes) {
        let element = element.map_err(|_| RsnFrameError::MalformedKeyData)?;
        let [first, _, ssid @ ..] = element else {
            return Err(RsnFrameError::MalformedKeyData);
        };
        if ElementId::new(*first) != ElementId::SSID {
            continue;
        }
        if named.is_ok() {
            return Err(RsnFrameError::DuplicateName);
        }
        if ssid != name {
            return Err(RsnFrameError::NameMismatch);
        }
        named = Ok(());
    }
    named
}

/// Parse the decrypted key-data body of pairwise Message 3. With a
/// negotiated `group_management` cipher, the IGTK KDE is required; without
/// one, refused. What else it carries is passed over: a station ignores the
/// elements and KDEs it does not understand (IEEE Std 802.11-2024, 12.7.2).
/// An access point with beacon protection sends the BIGTK's (12.7.6.4). An association that does not
/// protect its management frames has no beacon protection (11.52), and passes it over.
///
/// # Errors
///
/// It is refused, or the engine stopped as what the access point announced was compared.
pub fn parse_gtk_key_data<E: Engines>(
    bytes: &[u8],
    announced: AnnouncedParameters<'_>,
    group_management: Option<GroupManagementCipher>,
    engines: &mut E,
) -> Result<RsnGroupKeys, KeyDataUnread<E::Stop>> {
    if let AnnouncedParameters::Overridden { digest, .. } = &announced {
        let said = KeyDataElements::new(bytes).filter_map(Result::ok);
        if RsnParametersDigest::of(said, engines).map_err(KeyDataUnread::Engine)? != *digest {
            return Err(KeyDataUnread::Frame(RsnFrameError::OverriddenMismatch));
        }
    }
    parse_key_data(bytes, KeyDataContext::Message3(announced), group_management)
        .map_err(KeyDataUnread::Frame)
}

/// Why the key data of a Message 3 gives no keys.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyDataUnread<S> {
    Frame(RsnFrameError),
    /// The engine stopped: whether it has what the access point announced is not known.
    Engine(S),
}

/// Parse the decrypted key-data body of a connected-state Group Message 1.
///
/// Unlike pairwise Message 3, a group rekey need not carry a copy of the
/// association RSN IEs. What it carries beside its group-key KDEs is passed over,
/// as in [`parse_gtk_key_data`].
pub fn parse_group_gtk_key_data(
    bytes: &[u8],
    group_management: Option<GroupManagementCipher>,
) -> Result<RsnGroupKeys, RsnFrameError> {
    parse_key_data(bytes, KeyDataContext::GroupMessage1, group_management)
}

fn parse_key_data(
    bytes: &[u8],
    context: KeyDataContext<'_>,
    group_management: Option<GroupManagementCipher>,
) -> Result<RsnGroupKeys, RsnFrameError> {
    let mut saw_rsn = false;
    let mut saw_rsnxe = false;
    let mut gtk = None;
    let mut igtk = None;
    let mut bigtk = None;
    let mut transition = PersonalTransition::Unsaid;

    for element in KeyDataElements::new(bytes) {
        let element = element.map_err(|_| RsnFrameError::MalformedKeyData)?;
        let Some(&first) = element.first() else {
            return Err(RsnFrameError::MalformedKeyData);
        };
        match (ElementId::new(first), &context) {
            (
                ElementId::RSN,
                KeyDataContext::Message3(AnnouncedParameters::Plain {
                    rsn_ie: expected_rsn_ie,
                    ..
                }),
            ) => {
                if saw_rsn {
                    return Err(RsnFrameError::DuplicateRsnIe);
                }
                if element != *expected_rsn_ie {
                    return Err(RsnFrameError::RsnIeMismatch);
                }
                saw_rsn = true;
            }
            (
                ElementId::RSNX,
                KeyDataContext::Message3(AnnouncedParameters::Plain {
                    rsnxe: expected_rsnxe,
                    ..
                }),
            ) => {
                if saw_rsnxe {
                    return Err(RsnFrameError::DuplicateRsnxe);
                }
                if expected_rsnxe.is_empty() {
                    return Err(RsnFrameError::UnexpectedRsnxe);
                }
                if element != *expected_rsnxe {
                    return Err(RsnFrameError::RsnxeMismatch);
                }
                saw_rsnxe = true;
            }
            (
                ElementId::VENDOR_SPECIFIC,
                KeyDataContext::Message3(AnnouncedParameters::Plain { .. }),
            ) if RsnParameters::read(element).is_some_and(|(is, _)| is.overrides()) => {
                return Err(RsnFrameError::UnexpectedOverride);
            }
            (ElementId::VENDOR_SPECIFIC, _) => {
                if let (KeyDataContext::Message3(_), Some(PersonalTransition::Over)) =
                    (&context, PersonalTransition::read(element))
                {
                    transition = PersonalTransition::Over;
                }
                // Another vendor's element is no KDE.
                let Some(Kde {
                    data_type,
                    data: body,
                }) = Kde::parse(element)
                else {
                    continue;
                };
                match data_type {
                    KdeDataType::GTK => {
                        let GtkKde { info, key } =
                            GtkKde::parse(body).ok_or(RsnFrameError::UnsupportedKeyData)?;
                        if gtk.is_some() {
                            return Err(RsnFrameError::DuplicateGtk);
                        }
                        gtk = Some(RsnGtk::new(info.group_key_id(), key));
                    }
                    KdeDataType::IGTK => {
                        if group_management.is_none() {
                            return Err(RsnFrameError::UnexpectedIgtk);
                        }
                        let IgtkKde {
                            key_id,
                            packet_number,
                            key,
                        } = IgtkKde::parse(body).ok_or(RsnFrameError::UnsupportedKeyData)?;
                        if igtk.is_some() {
                            return Err(RsnFrameError::DuplicateIgtk);
                        }
                        let key_id =
                            IgtkKeyId::from_field(key_id).ok_or(RsnFrameError::InvalidKeyId)?;
                        igtk = Some(RsnIgtk::new(
                            key_id,
                            BipPacketNumber::from_bytes(packet_number),
                            key,
                        ));
                    }
                    KdeDataType::BIGTK if group_management.is_some() => {
                        let IgtkKde {
                            key_id,
                            packet_number,
                            key,
                        } = IgtkKde::parse(body).ok_or(RsnFrameError::UnsupportedKeyData)?;
                        if bigtk.is_some() {
                            return Err(RsnFrameError::DuplicateBigtk);
                        }
                        bigtk = Some(RsnBigtk::new(
                            BigtkKeyId::from_field(key_id).ok_or(RsnFrameError::InvalidKeyId)?,
                            BipPacketNumber::from_bytes(packet_number),
                            key,
                        ));
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    if let KeyDataContext::Message3(AnnouncedParameters::Plain {
        rsnxe: expected_rsnxe,
        ..
    }) = context
    {
        if !saw_rsn {
            return Err(RsnFrameError::MissingRsnIe);
        }
        if !expected_rsnxe.is_empty() && !saw_rsnxe {
            return Err(RsnFrameError::MissingRsnxe);
        }
    }
    let gtk = gtk.ok_or(RsnFrameError::MissingGtk)?;
    if group_management.is_some() && igtk.is_none() {
        return Err(RsnFrameError::MissingIgtk);
    }
    Ok(RsnGroupKeys {
        gtk,
        igtk,
        bigtk,
        transition,
    })
}
