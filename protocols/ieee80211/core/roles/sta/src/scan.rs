//! Station-owned BSS observations and candidate selection.

use core::mem::MaybeUninit;
use oer_portable_crypto_contracts_engine::engines::Engines;

use oer_portable_memory_placement::Occupied;
use oer_portable_values_bounded::Length;
use oer_portable_values_power::Dbm;
use oer_protocols_ieee80211_core_security_rsn::announced::RsnParametersDigest;
use oer_protocols_ieee80211_wire::channel::Channel;
use oer_protocols_ieee80211_wire::element::Element;
use oer_protocols_ieee80211_wire::multiple_bssid::Profile;
use oer_protocols_ieee80211_wire::scan::{ElementList, ScanFrame, ScanRecord};
use oer_protocols_ieee80211_wire::security::overriding::{RsnParameters, RsnVariant};

use crate::security::{StaSecurityPolicy, select_association_rsn};

/// What a scan table did with one frame. Of a frame that tells of several BSSs it is what says most, the last of these that
/// one of them came to.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum ScanObservation {
    /// It is no beacon or probe response of a BSS on a channel, or of none that the scan is for.
    Ignored,
    /// A known BSS's record stayed as it was.
    Duplicate,
    /// A known BSS's record changed.
    Updated,
    /// A new BSS took a free record, behind the others.
    Inserted,
    /// A new BSS found the table full: the result misses at least that one.
    Dropped,
}

/// One BSS observation: the decoded beacon or probe response and its signal
/// level.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BssObservation {
    pub record: ScanRecord,
    /// The primary channel the station takes the BSS to be on: the DS Parameter
    /// Set's, or the receiver's when the frame carries none.
    pub channel: Channel,
    /// The ERP protection the frame's ERP elements ask for
    /// ([`crate::association::erp_protection`]).
    pub erp: oer_protocols_ieee80211_wire::protection::ErpProtection,
    /// Whether elements override its RSN element.
    pub overriding: Overriding,
    /// The received signal level, `None` when the receiver reported
    /// none; an unknown level ranks below every known one.
    pub rssi: Option<Dbm>,
}

/// What is kept of the elements by which an access point overrides its RSN element.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Overriding {
    /// It has none of them.
    Nothing,
    /// The record holds the one that the station takes in the place of the frame's own.
    By {
        /// The element that it is.
        taken: RsnVariant,
        /// All of them, for the access point's Message 3.
        digest: RsnParametersDigest,
    },
}

impl Overriding {
    /// Read `elements`, a BSS's own, of which `record` holds what is its RSN and its RSNXE.
    ///
    /// The first of RSNE Override 2, RSNE Override and the RSN element is taken that `policy` admits, whole
    /// and alone, and the RSNXE Override wherever there is one (Wi-Fi Alliance, WPA3 Specification 4.0,
    /// 15.2.2). An element that is there twice, or that no record has room for, is not taken; the digest has it, so
    /// the access point's Message 3 is compared with it all the same.
    ///
    /// # Errors
    ///
    /// The engine stopped as they were digested: what the access point says is not known.
    fn read<'a, E: Engines>(
        elements: impl Iterator<Item = Element<'a>> + Clone,
        record: &mut ScanRecord,
        policy: StaSecurityPolicy,
        engines: &mut E,
    ) -> Result<Self, E::Stop> {
        let elements = || elements.clone().map(|element| element.bytes);
        let said = |wanted| {
            let mut each = elements()
                .filter_map(RsnParameters::read)
                .filter(move |(is, _)| *is == wanted)
                .map(|(_, said)| said);
            match (each.next(), each.next()) {
                (Some(said), None) => Some(said),
                (None, _) | (_, Some(_)) => None,
            }
        };
        if !elements()
            .filter_map(RsnParameters::read)
            .any(|(is, _)| is.overrides())
        {
            return Ok(Self::Nothing);
        }
        if let Some(said) = said(RsnParameters::RsnxeOverride)
            && record.override_rsnxe(said).is_err()
        {
            // As an RSNXE that no record has room for.
            record.information_elements = ElementList::Truncated;
        }
        let own = record.kept_rsn();
        let taken = [
            (RsnParameters::RsneOverride2, RsnVariant::RsneOverride2),
            (RsnParameters::RsneOverride, RsnVariant::RsneOverride),
        ]
        .into_iter()
        .find_map(|(element, variant)| {
            record.override_rsn_ie(said(element)?).ok()?;
            select_association_rsn(record, policy).ok().map(|_| variant)
        });
        let variant = taken.unwrap_or_else(|| {
            record.keep_rsn(own);
            RsnVariant::Rsne
        });
        Ok(Self::By {
            taken: variant,
            digest: RsnParametersDigest::of(elements(), engines)?,
        })
    }
}

/// For whom a scan is: which BSS enters the table that it does not hold.
#[derive(Clone, Copy)]
enum For<'a> {
    Every,
    /// Those of this name.
    Network(&'a [u8]),
}

/// The place of a [`ScanTable`]'s cells.
pub struct ScanRoom<const N: usize> {
    cells: [MaybeUninit<Cell>; N],
    free: MaybeUninit<Cell>,
}

impl<const N: usize> ScanRoom<N> {
    /// The room with nothing in it.
    pub const EMPTY: Self = Self {
        cells: [const { MaybeUninit::uninit() }; N],
        free: MaybeUninit::uninit(),
    };
}

/// What a cell holds: a network that was heard, or none.
type Cell = Option<BssObservation>;

/// The networks a station heard, at most `N`, in the order it heard them first.
///
/// A frame is decoded in the free cell, where its network stays: the cell takes the position of
/// the network, and what lay there is the free one. So no record is copied.
pub struct ScanTable<'r, const N: usize> {
    /// Each cell lies where it was made, and its handle at the position of its network.
    cells: [Occupied<'r, Cell>; N],
    free: Occupied<'r, Cell>,
    length: Length<N>,
}

impl<'r, const N: usize> ScanTable<'r, N> {
    /// The empty table, its cells made in `room`, one after another.
    pub fn new(room: &'r mut ScanRoom<N>) -> Self {
        Self {
            cells: room.cells.each_mut().map(|cell| Occupied::fill(cell, None)),
            free: Occupied::fill(&mut room.free, None),
            length: Length::ZERO,
        }
    }

    pub fn clear(&mut self) {
        for cell in &mut self.cells {
            **cell = None;
        }
        self.length = Length::ZERO;
    }

    /// Present observations in insertion order.
    pub fn records(&self) -> impl Iterator<Item = &ScanRecord> + Clone {
        self.observations().map(|observation| &observation.record)
    }

    /// Present observations, in insertion order.
    pub fn observations(&self) -> impl Iterator<Item = &BssObservation> + Clone {
        self.cells
            .iter()
            .take(self.length.get())
            .filter_map(|cell| cell.as_ref())
    }

    /// Parse and merge one beacon/probe response by BSSID, received on
    /// `receive_channel`: the BSS that sent it, and each other one that it tells of (IEEE Std 802.11-2024, 11.1.3.8).
    /// Of an access point with RSN overriding the element that `policy` takes is kept.
    ///
    /// # Errors
    ///
    /// The engine stopped as its overriding elements were digested: an access point is not taken for one
    /// without them. The table is as it was, but for the BSSs that the frame told of before that one.
    pub fn observe_management<E: Engines>(
        &mut self,
        frame: &[u8],
        receive_channel: Channel,
        rssi: Option<Dbm>,
        policy: StaSecurityPolicy,
        engines: &mut E,
    ) -> Result<ScanObservation, E::Stop> {
        self.observe(frame, (receive_channel, rssi), policy, For::Every, engines)
    }

    /// As [`Self::observe_management`], but a BSS the table does not hold
    /// yet enters it only when it names `ssid`: a connect's scan keeps its
    /// capacity for its own network wherever other networks crowd the air.
    /// A held BSS is still updated by any of its frames, so a hidden
    /// network's empty-SSID beacon refreshes the record its probe response
    /// made.
    ///
    /// A BSS that another one's frame tells of is not taken: a link to it takes its beacons of that other one, and the
    /// station's link knows its access point's alone.
    ///
    /// # Errors
    ///
    /// As [`Self::observe_management`].
    pub fn observe_network<E: Engines>(
        &mut self,
        frame: &[u8],
        receive_channel: Channel,
        rssi: Option<Dbm>,
        (ssid, policy): (&[u8], StaSecurityPolicy),
        engines: &mut E,
    ) -> Result<ScanObservation, E::Stop> {
        self.observe(
            frame,
            (receive_channel, rssi),
            policy,
            For::Network(ssid),
            engines,
        )
    }

    fn observe<E: Engines>(
        &mut self,
        octets: &[u8],
        heard: (Channel, Option<Dbm>),
        policy: StaSecurityPolicy,
        admit: For<'_>,
        engines: &mut E,
    ) -> Result<ScanObservation, E::Stop> {
        let Some(frame) = ScanFrame::parse(octets) else {
            return Ok(ScanObservation::Ignored);
        };
        let mut most = self.hears(&frame, None, heard, policy, admit, engines)?;
        if let For::Every = admit {
            for profile in frame.profiles() {
                let one = self.hears(&frame, Some(&profile), heard, policy, admit, engines)?;
                most = most.max(one);
            }
        }
        Ok(most)
    }

    /// Take the BSS that sent `frame`, or that of `profile`, one of the frame's.
    fn hears<'a, E: Engines>(
        &mut self,
        frame: &ScanFrame<'a>,
        profile: Option<&Profile<'a>>,
        (receive_channel, rssi): (Channel, Option<Dbm>),
        policy: StaSecurityPolicy,
        admit: For<'_>,
        engines: &mut E,
    ) -> Result<ScanObservation, E::Stop> {
        let bssid = profile.map_or(frame.bssid(), |profile| profile.set().network());
        #[expect(
            clippy::disallowed_methods,
            reason = "the networks lie in a store of fixed size, and this fills its free place"
        )]
        let heard = self.free.insert(BssObservation {
            record: ScanRecord::new(bssid, frame.beacon_interval()),
            channel: receive_channel.primary(),
            erp: crate::association::erp_protection(frame.erp_elements()),
            overriding: Overriding::Nothing,
            rssi,
        });
        let band = receive_channel.band();
        heard.overriding = match profile {
            None => {
                frame.decode(&mut heard.record, band);
                Overriding::read(frame.elements(), &mut heard.record, policy, engines)?
            }
            Some(profile) => {
                frame.decode_profile(profile, &mut heard.record, band);
                Overriding::read(profile.elements(), &mut heard.record, policy, engines)?
            }
        };
        // A frame without a DS Parameter Set names no channel: the BSS is
        // taken to be where the frame was heard. One that names no channel of the band is nowhere.
        match heard.record.ds_channel {
            None => {}
            Some(Ok(channel)) => heard.channel = channel,
            Some(Err(_)) => return Ok(ScanObservation::Ignored),
        }

        for cell in self.cells.iter_mut().take(self.length.get()) {
            let Some(known) = cell.as_mut() else {
                continue;
            };
            if known.record.bssid != heard.record.bssid {
                continue;
            }
            // A BSS record is current control-plane state, not a sample
            // selected by peak RSSI. HT/ERP protection, WMM and Operation
            // elements can change while a BSSID remains the same. Keeping
            // the strongest historical frame would retain stale policy
            // indefinitely whenever a later beacon happened to be even
            // one dB weaker.
            //
            // A hidden-SSID beacon is the one exception to wholesale
            // replacement: preserve an SSID learned from a probe response
            // while still taking every current advertised parameter from
            // the latest complete frame.
            if heard.record.ssid_bytes().is_empty() && !known.record.ssid_bytes().is_empty() {
                heard.record.copy_ssid_from(&known.record);
            }
            if heard.record.information_elements == ElementList::Truncated
                && known.record.information_elements == ElementList::Complete
            {
                // A malformed suffix cannot prove that a previously
                // observed security/protection element disappeared. Keep
                // the complete record, but retain the current signal
                // sample used to select among BSSIDs and this frame's
                // ERP decision: either its ERP elements were checked
                // whole, or their damage asks for protection. The next
                // complete frame sets it anew.
                if known.rssi == heard.rssi && known.erp == heard.erp {
                    return Ok(ScanObservation::Duplicate);
                }
                let BssObservation { rssi, erp, .. } = known;
                (*rssi, *erp) = (heard.rssi, heard.erp);
                return Ok(ScanObservation::Updated);
            }
            if known == heard {
                return Ok(ScanObservation::Duplicate);
            }
            core::mem::swap(cell, &mut self.free);
            return Ok(ScanObservation::Updated);
        }

        if let For::Network(ssid) = admit
            && heard.record.ssid_bytes() != ssid
        {
            return Ok(ScanObservation::Ignored);
        }
        let Some(vacant) = self.cells.get_mut(self.length.get()) else {
            return Ok(ScanObservation::Dropped);
        };
        core::mem::swap(vacant, &mut self.free);
        self.length = self.length.increment();
        Ok(ScanObservation::Inserted)
    }
}

#[cfg(test)]
pub(crate) mod tests;
