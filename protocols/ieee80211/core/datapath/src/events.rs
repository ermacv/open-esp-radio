//! What the data plane decided without delivering it: lost data and how
//! each aggregate settled. The plane reports each as a [`DataEvent`] to the
//! sink its caller lends a call ([`oer_portable_records_contracts_events`]), and keeps no
//! count of them.

/// One decision of the data plane.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DataEvent {
    /// The data machine lost one MSDU or MPDU.
    DataLost(DataLoss),
    /// A data aggregate's terminal settled its members.
    AggregateSettled(AggregateSettled),
    /// A chain of one data frame to a peer ended.
    AloneSettled {
        tid: oer_protocols_ieee80211_wire::qos::WmmUserPriority,
        end: AloneEnd,
    },
    /// The engine did not lay a frame the network had written: it is lost.
    MsduRefused(crate::plane::IntakeRefusal),
    /// The BlockAck of an aggregate began past frames of it, so many, and tells nothing of them: they
    /// go again (IEEE Std 802.11-2024, 10.25.6.8).
    BlockAckStartsAhead {
        tid: oer_protocols_ieee80211_wire::qos::WmmUserPriority,
        frames: u8,
    },
    /// A BlockAck of this TID said more than had been sent.
    BlockAckOverstated {
        tid: oer_protocols_ieee80211_wire::qos::WmmUserPriority,
        what: Overstated,
    },
    /// What became of the chain made ready behind the one on the air. One of which nothing is told
    /// behind its [`NextChain::Ready`] was taken back by a change of what it was made of: a key, a
    /// rule, an agreement, the BSS's word, or a frame of it withdrawn.
    NextChain(NextChain),
}

/// What became of a chain made ready behind another.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NextChain {
    /// It is ready.
    Ready,
    /// It went, before the settlement of the one ahead.
    Went,
    /// A frame of the one ahead was not acknowledged, or its answer said more than was sent.
    Missed,
    /// The one ahead had no answer, or did not go.
    Unanswered,
    /// Something goes before it, it may not go now, or a frame of it outlived its time.
    Held,
}

/// How a chain of one data frame ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AloneEnd {
    /// The peer acknowledged it.
    Acknowledged,
    /// It went, and nothing answered.
    Unanswered,
    /// Its RTS found no answer, or the medium was denied it: it did not go.
    NoAir,
    /// Another queue of ours took its slot: it did not go.
    Collided,
    /// The port took it back as it waited for the air.
    Withdrawn,
    /// Whether it went is not known.
    Unknown,
}

/// What a BlockAck said that no frame of ours can have made.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Overstated {
    /// So many numbers were acknowledged before a frame of them went: the frames up to the last of
    /// them go alone.
    Bits(u8),
    /// The recipient's window begins this far behind the newest number that went, past the next one:
    /// our numbers go on from there.
    Window(u16),
}

/// How one data aggregate's members settled.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AggregateSettled {
    /// Its TID.
    pub tid: oer_protocols_ieee80211_wire::qos::WmmUserPriority,
    /// Whether a BlockAck answered it, whatever that acknowledged: its agreement's inactivity counts
    /// from here (IEEE Std 802.11-2024, 11.5.4).
    pub answered: bool,
    /// Its members: the subframes it went with.
    pub members: u8,
    /// Members the BlockAck acknowledged.
    pub acknowledged: u8,
    /// Members back in their queue for a later aggregate.
    pub retried: u8,
    /// Members dropped: their lifetime or the policy's attempts ran out, an
    /// outcome ended them, or their memory was lost.
    pub dropped: u8,
    /// The frames of the chain that its BlockAck left unacknowledged: of a first transmission that
    /// got an answer.
    pub holes: Option<oer_protocols_ieee80211_contracts_lower_mac::FrameSet>,
    /// The rate its last transmission went at; `None` when none reached
    /// the air.
    pub rate: Option<oer_protocols_ieee80211_contracts_lower_mac::PhyRate>,
}

/// Why the data machine retired an MSDU of the current link, or dropped an
/// MPDU, without its delivery.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DataLoss {
    /// The hardware outcome of its transmission is unknown.
    Indeterminate,
    /// Its lifetime expired.
    Expired,
    /// Its aggregates on the air missed it as often as the policy allows.
    RetryLimit,
    /// Its link ended, or its key was removed or replaced and it got no number of the next, before
    /// the peer had it: it was laid, being written, or in a chain on the air that did not deliver it.
    LeftBehind,
    /// Its link was held longest of those with a frame laid, and another's
    /// data needed its buffer.
    HeldTooLong,
}
