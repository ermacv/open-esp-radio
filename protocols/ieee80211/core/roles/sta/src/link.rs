//! The station's link with its access point, as the station hands it to
//! the holder that carries its data.
//!
//! A connected station hands its link over once ([`LinkHandover`], in
//! [`LinkAction::HandOver`]): its transmit numbers ([`TxNumbers`]: each
//! TID's QoS sequence space, the station's own space, which management
//! frames and non-QoS data share, and the pairwise key's CCMP packet
//! numbers), whether it is protected, and the data plane's state of the
//! link ([`DataLink`]). From then on the holder numbers both the data and
//! the station's own frames ([`FrameNumber::Link`]).
//!
//! What the link receives is the data engine's
//! (`oer-protocols-ieee80211-core-datapath`): it checks a frame's address,
//! key, packet number and retries once, gives the network its data, and the
//! station its management frames and EAPOL ([`Station::receive`]). The
//! station keeps no check of its own beside it.
//!
//! The station tells the holder when the link stops
//! and starts carrying data ([`LinkAction::Hold`], [`LinkAction::Release`]:
//! sleep, absences and the key confirmation), each change of a TID's
//! transmit agreement ([`LinkAction::Agreement`]) and when it wants the link
//! back ([`LinkAction::Return`]); the holder returns it ([`LinkReturn`],
//! [`Station::link_returned`]) with everything the station needs to number
//! its frames again.
//!
//! The pairwise key is the engine's: the station hands over whether the
//! link is protected, never the key, and the engine draws the packet number
//! of every protected frame.
//!
//! Before its ADDBA Request names a TID's starting Sequence Number, the
//! station asks the holder for the TID's next number
//! ([`LinkAction::Sequence`], [`Station::tx_sequence`]); the holder takes no
//! more data of that TID until the request comes or the link is released
//! again, so the number the request names is the next data MPDU's.
//!
//! [`Station::receive`]: crate::machine::Station::receive
//! [`Station::link_returned`]: crate::machine::Station::link_returned
//! [`Station::tx_sequence`]: crate::machine::Station::tx_sequence

use oer_protocols_ieee80211_contracts_port::{
    Ieee80211Capabilities, StorageTooShort, SupportedEdca,
};
use oer_protocols_ieee80211_core_upper_mac::sequence::SequenceCounter;
use oer_protocols_ieee80211_wire::frame::MacHeader;
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;
use oer_protocols_ieee80211_wire::security::LinkProtection;
pub use oer_protocols_ieee80211_wire::sequence::SequenceNumber;

use crate::epoch::LinkEpoch;
use crate::machine::{StaFrame, StaTransmit, TxRefusal, sta_frame};
use oer_protocols_ieee80211_core_datapath::numbers::{LinkSpace, TxNumbers};
use oer_protocols_ieee80211_core_datapath::plane::{DataLink, TxWindow};

/// Whether a lent link carries data: from its handover it is held until
/// the station releases it ([`LinkAction::Release`]), and held again at
/// each [`LinkAction::Hold`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Carriage {
    Carries,
    Held,
}

/// Who numbers a station frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameNumber {
    /// The station numbered it: before its link exists and after the link
    /// came back, and a frame without Sequence Control (a BlockAckReq).
    Open,
    /// The link's holder numbers it as it submits it: its Sequence Number
    /// from `space` and, `protected`, its CCMP packet number from the
    /// link's pairwise key. The station wrote zero in its place.
    Link {
        /// Its sequence space.
        space: LinkSpace,
        /// It goes under the link's pairwise key.
        protected: bool,
    },
}

/// Number one station frame of the link from `numbers`: a frame the
/// station left to the link ([`FrameNumber::Link`]) takes the next Sequence
/// Number of its space, written into its MAC header in its buffer and into
/// its frame description; any other frame stays as the station wrote it.
/// The number is taken whether or not the frame goes later, as the
/// station's own numbering does. Its packet number is the caller's to draw
/// from the link's key ([`LinkHandover::key`]), once its rate is known.
///
/// # Errors
///
/// A TID's space on a non-QoS BSS ([`TxRefusal::LinkChanged`]), or a
/// buffer whose memory or header no longer holds the frame
/// ([`TxRefusal::Layout`]).
pub fn number<K: Ieee80211Capabilities>(
    numbers: &mut TxNumbers,
    transmit: &mut StaTransmit<'_, K>,
) -> Result<(), TxRefusal> {
    number_frame(
        numbers,
        transmit.number,
        &mut transmit.frame,
        transmit.bytes,
        transmit.plan,
    )
}

/// Number one station frame of the link from its parts, as [`number`]
/// does for a whole transmission: the frame's description `frame`, the
/// `bytes` holding it, its rate `plan` and who numbers it (`number`).
///
/// # Errors
///
/// As [`number`].
pub fn number_frame<K: Ieee80211Capabilities>(
    numbers: &mut TxNumbers,
    number: FrameNumber,
    frame: &mut StaFrame<K>,
    bytes: &mut [u8],
    plan: crate::machine::StaRatePlan,
) -> Result<(), TxRefusal> {
    let FrameNumber::Link { space, .. } = number else {
        // The station numbered it.
        return Ok(());
    };
    let sequence = numbers.take(space).ok_or(TxRefusal::LinkChanged)?;
    renumber(frame, bytes, plan, sequence)
}

/// Write `sequence` into the Sequence Control of the frame `bytes` hold
/// and describe the frame again from its bytes.
fn renumber<K: Ieee80211Capabilities>(
    frame: &mut StaFrame<K>,
    bytes: &mut [u8],
    plan: crate::machine::StaRatePlan,
    sequence: SequenceNumber,
) -> Result<(), TxRefusal> {
    let length = match frame {
        StaFrame::Individual(frame) => frame.len().get(),
        StaFrame::Group(frame) => frame.len().get(),
        // A control frame has no Sequence Control.
        StaFrame::BlockAckRequest { .. } => return Ok(()),
    };
    let short = TxRefusal::Layout(StorageTooShort);
    let bytes = bytes.get_mut(..length).ok_or(short)?;
    let header = MacHeader::decode(bytes)
        .ok_or(short)?
        .with_sequence_control(sequence.sequence_control());
    header.encode(bytes).map_err(|_| short)?;
    *frame = sta_frame(bytes, plan).ok_or(short)?;
    Ok(())
}

/// The link a station hands over at connect: its connection, the data
/// plane's state of it (`None` for a BSSID the station sends no data to),
/// its transmit numbers and how it is protected. The holder keeps it
/// until the station asks for it back ([`Self::into_return`]).
pub struct LinkHandover<P, K> {
    epoch: LinkEpoch,
    data: Option<DataLink<K>>,
    numbers: TxNumbers,
    /// The holder's pairwise key, whose packet numbers the link's protected
    /// frames draw; `None` on an open connection.
    key: Option<P>,
    protection: LinkProtection,
    /// Whether the link carries data now, as the station last said.
    carriage: Carriage,
}

impl<K: Ieee80211Capabilities> LinkHandover<(), K> {
    pub(crate) const fn new(
        epoch: LinkEpoch,
        data: Option<DataLink<K>>,
        numbers: TxNumbers,
        protection: LinkProtection,
    ) -> Self {
        Self {
            epoch,
            data,
            numbers,
            key: None,
            protection,
            carriage: Carriage::Held,
        }
    }

    /// The link with the holder's pairwise `key`, which numbers its
    /// protected frames: the station hands over none, the key is the
    /// engine's. A link of an open connection takes `None`.
    pub fn with_key<P>(self, key: Option<P>) -> LinkHandover<P, K> {
        let Self {
            epoch,
            data,
            numbers,
            key: _none,
            protection,
            carriage,
        } = self;
        // The station hands over no key.
        LinkHandover {
            epoch,
            data,
            numbers,
            key,
            protection,
            carriage,
        }
    }

    /// Whether the link is protected: its holder adds its pairwise key
    /// ([`Self::with_key`]).
    pub const fn protection(&self) -> LinkProtection {
        self.protection
    }
}

impl<P, K: Ieee80211Capabilities> LinkHandover<P, K> {
    /// The connection the link belongs to.
    pub const fn epoch(&self) -> LinkEpoch {
        self.epoch
    }

    /// Whether the link carries data now: it is held from its handover to
    /// the station's first [`LinkAction::Release`], and from each
    /// [`LinkAction::Hold`] to the next release.
    pub const fn carriage(&self) -> Carriage {
        self.carriage
    }

    /// Take a [`LinkAction::Hold`] ([`Carriage::Held`]) or
    /// [`LinkAction::Release`] ([`Carriage::Carries`]).
    pub fn carry(&mut self, carriage: Carriage) {
        self.carriage = carriage;
    }

    /// The data plane's state of the link, until the holder hands it to its
    /// plane.
    pub fn data_mut(&mut self) -> Option<&mut DataLink<K>> {
        self.data.as_mut()
    }

    /// Hand the data plane's state of the link to the plane, once.
    pub fn take_data(&mut self) -> Option<DataLink<K>> {
        self.data.take()
    }

    /// Record a [`LinkAction::Edca`] in the data plane's state of the link
    /// while the holder keeps it. Once the plane holds it, or for a link
    /// without one, nothing is recorded and the set comes back: the plane
    /// takes it itself
    /// ([`DataPlane::edca`](oer_protocols_ieee80211_core_datapath::plane::DataPlane::edca)).
    pub fn edca(&mut self, edca: SupportedEdca<K>) -> Result<(), SupportedEdca<K>> {
        match self.data.as_mut() {
            Some(data) => {
                data.edca = edca;
                Ok(())
            }
            None => Err(edca),
        }
    }

    /// Record a [`LinkAction::Agreement`] in the data plane's state of the
    /// link while the holder keeps it. Once the plane holds it, or for a
    /// link without one, nothing is recorded and `tid`'s window comes back:
    /// the plane takes the agreement itself
    /// ([`DataPlane::agreement`](oer_protocols_ieee80211_core_datapath::plane::DataPlane::agreement)).
    pub fn agreement(
        &mut self,
        tid: WmmUserPriority,
        window: Option<TxWindow>,
    ) -> Result<(), Option<TxWindow>> {
        match self.data.as_mut() {
            Some(data) => {
                *tid.select_mut(&mut data.windows) = window;
                Ok(())
            }
            None => Err(window),
        }
    }

    /// The link's transmit numbers.
    pub const fn numbers(&self) -> &TxNumbers {
        &self.numbers
    }

    /// The link's transmit numbers, to number a frame from.
    pub fn numbers_mut(&mut self) -> &mut TxNumbers {
        &mut self.numbers
    }

    /// The holder's pairwise key; `None` on an open connection.
    pub const fn key(&self) -> Option<&P> {
        self.key.as_ref()
    }

    /// The numbers and the key together, to draw a data MPDU's from.
    pub fn numbers_and_key(&mut self) -> (&mut TxNumbers, Option<&mut P>) {
        (&mut self.numbers, self.key.as_mut())
    }

    /// An open link of the connection `sequence` for a host test of its
    /// holder: its `protection`, QoS sequence spaces for a `qos` peer, the
    /// holder's pairwise `key`, and the data plane's state of it.
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test(
        sequence: u64,
        protection: LinkProtection,
        qos: oer_protocols_ieee80211_wire::data::PeerQos,
        key: Option<P>,
        data: Option<DataLink<K>>,
    ) -> Self {
        Self {
            epoch: LinkEpoch::for_test(sequence),
            data,
            numbers: TxNumbers::new(
                SequenceCounter::new(SequenceNumber::ZERO),
                (qos == oer_protocols_ieee80211_wire::data::PeerQos::Qos)
                    .then_some([SequenceCounter::new(SequenceNumber::ZERO); 8]),
            ),
            key,
            protection,
            carriage: Carriage::Held,
        }
    }

    /// Give the link back to the station: what it needs to number its
    /// frames again. The holder keeps its key.
    pub fn into_return(self) -> (LinkReturn, Option<P>) {
        let (station, tids) = self.numbers.into_parts();
        (LinkReturn { station, tids }, self.key)
    }
}

/// The link as its holder gives it back
/// ([`Station::link_returned`](crate::machine::Station::link_returned)): its
/// sequence spaces, which go on in the station.
pub struct LinkReturn {
    pub(crate) station: SequenceCounter,
    pub(crate) tids: Option<[SequenceCounter; 8]>,
}

/// What the station tells its link's holder.
pub enum LinkAction<K> {
    /// Take the link: from now on the holder numbers the link's frames. It
    /// carries no data before a [`Self::Release`].
    HandOver(LinkHandover<(), K>),
    /// The link carries no data for now: the station sleeps, is away on
    /// another channel or its keys are not confirmed yet.
    Hold,
    /// The link carries data again.
    Release,
    /// The transmit agreement of `tid` started, moved or ended.
    Agreement {
        /// Its TID.
        tid: WmmUserPriority,
        /// Its window; `None` once it ended.
        window: Option<TxWindow>,
    },
    /// The access point announced another EDCA set: the chains the holder
    /// starts from now on contend by it ([`LinkHandover::edca`]).
    Edca(SupportedEdca<K>),
    /// Give the link back ([`LinkHandover::into_return`]).
    Return,
    /// Tell the next Sequence Number of `tid`
    /// ([`Station::tx_sequence`](crate::machine::Station::tx_sequence)) and
    /// take no more data of `tid` until the station's ADDBA Request of it
    /// comes or the next [`Self::Release`].
    Sequence(WmmUserPriority),
}

#[cfg(test)]
mod tests;
