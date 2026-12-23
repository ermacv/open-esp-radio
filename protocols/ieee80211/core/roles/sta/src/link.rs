//! The station's link with its access point, as the station hands it to the
//! data engine (`oer-protocols-ieee80211-core-datapath`), its holder.
//!
//! The station hands its link over as it associated, before any key
//! ([`LinkHandover`], in [`LinkAction::HandOver`]): what the engine knows of
//! the link ([`DataLink`]) and its transmit numbers ([`TxNumbers`]). All of it
//! is known at the association. From then on the engine hears the access
//! point, gives the station its management frames and EAPOL
//! ([`Station::receive`]), and numbers the data and the station's own frames
//! ([`FrameNumber::Link`]).
//!
//! The link carries no data before the station lets it go
//! ([`LinkAction::Release`]): on a protected network once its keys are
//! confirmed, on an open one at once. The station holds it again while it
//! sleeps and while it is away ([`LinkAction::Hold`]). A protected network's
//! link is protected from the first moment, so there is none in which open
//! data goes through it.
//!
//! The link's keys are the engine's: the station asks for each to be
//! installed, and they end with the link ([`LinkAction::Return`]). It
//! asks for that once it left, after the last frame that goes under them, and
//! goes on numbering its own frames where the link left them
//! ([`Station::link_returned`]).
//!
//! Before its ADDBA Request names a TID's starting Sequence Number, the
//! station asks the engine for the TID's next number
//! ([`LinkAction::Sequence`], [`Station::tx_sequence`]); the engine takes no
//! more data of that TID until the request comes or the link is released
//! again, so the number the request names is the next data MPDU's.
//!
//! [`Station::receive`]: crate::machine::Station::receive
//! [`Station::link_returned`]: crate::machine::Station::link_returned
//! [`Station::tx_sequence`]: crate::machine::Station::tx_sequence

use oer_protocols_ieee80211_contracts_lower_mac::{
    Ieee80211Capabilities, StorageTooShort, SupportedEdca,
};
use oer_protocols_ieee80211_wire::frame::MacHeader;
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;
pub use oer_protocols_ieee80211_wire::sequence::SequenceNumber;

use crate::epoch::LinkEpoch;
use crate::machine::{StaFrame, StaTransmit, TxRefusal, sta_frame};
use oer_protocols_ieee80211_core_datapath::numbers::{LinkSpace, TxNumbers};
use oer_protocols_ieee80211_core_datapath::plane::{DataLink, TxWindow};

/// Who numbers a station frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameNumber {
    /// The station numbered it: before its link is and after it ended, and a
    /// frame without Sequence Control (a BlockAckReq).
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

/// Write `sequence`, the number the link's holder took of the frame's space
/// ([`FrameNumber::Link`]), into the Sequence Control of the frame `transmit`
/// and describe the frame again from its bytes. The number is spent whether
/// or not the frame goes later, as the station's own numbering does.
///
/// # Errors
///
/// A buffer whose memory or header no longer holds the frame
/// ([`TxRefusal::Layout`]).
pub fn number<K: Ieee80211Capabilities>(
    transmit: &mut StaTransmit<'_, K>,
    sequence: SequenceNumber,
) -> Result<(), TxRefusal> {
    let length = match &transmit.frame {
        StaFrame::Individual(frame) => frame.len().get(),
        StaFrame::Group(frame) => frame.len().get(),
        // A control frame has no Sequence Control.
        StaFrame::BlockAckRequest { .. } => return Ok(()),
    };
    let short = TxRefusal::Layout(StorageTooShort);
    let bytes = transmit.bytes.get_mut(..length).ok_or(short)?;
    let header = MacHeader::decode(bytes)
        .ok_or(short)?
        .with_sequence_control(sequence.sequence_control());
    header.encode(bytes).map_err(|_| short)?;
    transmit.frame = sta_frame(bytes, transmit.plan).ok_or(short)?;
    Ok(())
}

/// The link of a station that associated: held, and without a key.
pub struct LinkHandover<K> {
    /// The connection the link belongs to.
    pub epoch: LinkEpoch,
    /// What the engine knows of the link.
    pub data: DataLink<K>,
    /// The link's transmit numbers.
    pub numbers: TxNumbers,
}

/// What the station tells its link's holder.
pub enum LinkAction<K> {
    /// Take the link, held: from now on the holder hears the access point and
    /// numbers the link's frames. It carries no data before a
    /// [`Self::Release`].
    HandOver(LinkHandover<K>),
    /// The link carries no data for now: the station sleeps, is away on
    /// another channel or leaves.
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
    /// starts from now on contend by it.
    Edca(SupportedEdca<K>),
    /// End the link, its keys with it: the group's at once, the pairwise key
    /// as [`StaInput::PairwiseKeyEnded`](crate::machine::StaInput::PairwiseKeyEnded)
    /// says. The holder tells the number the station goes on from
    /// ([`Station::link_returned`](crate::machine::Station::link_returned)).
    Return,
    /// Tell the next Sequence Number of `tid`
    /// ([`Station::tx_sequence`](crate::machine::Station::tx_sequence)) and
    /// take no more data of `tid` until the station's ADDBA Request of it
    /// comes or the next [`Self::Release`].
    Sequence(WmmUserPriority),
}
