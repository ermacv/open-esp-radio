//! What a program hears of the engine's decisions: a type that its composition names, so a program that
//! hears nothing has no code and no octet of it.

use oer_portable_records_contracts_events::EventSink;
use oer_protocols_ieee80211_contracts_lower_mac::{JoinedUnits, MacCounts};
use oer_protocols_ieee80211_core_datapath::engine::{RxRefusals, UnitsInParts};
use oer_protocols_ieee80211_core_datapath::events::{DataEvent, DataLoss};

/// A sink of the engine's events, and what it answers when the application asks. The level makes one for each
/// installation, as it does the engine whose refusals stand beside it.
pub trait Hears: EventSink<DataEvent> + 'static {
    /// What it answers.
    type Word: Copy + Send + 'static;
    /// It, before the first event.
    const NEW: Self;
    fn word(&self) -> Self::Word;
    /// The chains that a word tells of.
    fn chains(word: Self::Word) -> Option<Chains>;
}

/// Nobody hears.
impl Hears for () {
    type Word = ();
    const NEW: Self = ();
    fn word(&self) {}
    fn chains((): ()) -> Option<Chains> {
        None
    }
}

/// What a level counted, as it is asked. `S` is the port's record of the stops that it asked for itself, a type that the
/// composition names: it is handed on unread.
#[derive(Clone, Copy, Debug)]
pub struct Counted<H: Hears, S> {
    /// What the engine refused of what was received, by its reasons and since the installation began. `None`
    /// while no data flows.
    pub refused: Option<RxRefusals>,
    /// The units of which the network got a part before the rest, as long and as `None`.
    pub in_parts: Option<UnitsInParts>,
    /// The units that the port joined of several buffers, since the level began.
    pub joined: JoinedUnits,
    /// Where the MAC's own counters stand; `None` while no radio runs.
    pub mac: Option<MacCounts>,
    /// The word of the program's own sink.
    pub heard: H::Word,
    /// The stops that the port asked for itself, with what it saw at the last. They outlive the runs of the radio, and
    /// are told while none goes.
    pub own_stops: S,
}

/// How many lengths of a chain are counted together, and the bins: up to 32 frames.
pub const FRAMES_A_BIN: u8 = 4;
pub const BINS: usize = 8;

/// The frames of the network's that were lost before they were delivered, each once and by why
/// ([`DataLoss`]): those of a chain that settled, its link ended or not, those that went alone, and those that waited
/// and never went.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Lost {
    pub indeterminate: u32,
    pub expired: u32,
    pub retry_limit: u32,
    pub left_behind: u32,
    pub held_too_long: u32,
}

/// The chains that the station sent, and what the network gave that did not go, since the installation began. Each
/// count saturates.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Chains {
    /// Those that a BlockAck answered, whatever it acknowledged, and those that nothing did.
    pub answered: u32,
    pub unanswered: u32,
    /// What became of the frames of them: acknowledged, back in the queue, dropped. Each that was dropped is among
    /// [`Self::lost`] too.
    pub acknowledged: u32,
    pub retried: u32,
    pub dropped: u32,
    /// The chains by their length: 1 to 4 frames, 5 to 8, and so on to 32 and above.
    pub lengths: [u32; BINS],
    /// The frames that went alone, however that ended.
    pub alone: u32,
    /// Those that the engine gave up.
    pub lost: Lost,
    /// Those that it did not take of the network at all.
    pub not_taken: u32,
}

impl EventSink<DataEvent> for Chains {
    fn event(&mut self, event: DataEvent) {
        match event {
            DataEvent::AggregateSettled(settled) => {
                add(
                    if settled.answered {
                        &mut self.answered
                    } else {
                        &mut self.unanswered
                    },
                    1,
                );
                add(&mut self.acknowledged, settled.acknowledged);
                add(&mut self.retried, settled.retried);
                add(&mut self.dropped, settled.dropped);
                let bin = usize::from(settled.members.saturating_sub(1) / FRAMES_A_BIN);
                if let Some(length) = self.lengths.get_mut(bin.min(BINS - 1)) {
                    add(length, 1);
                }
            }
            DataEvent::AloneSettled { .. } => add(&mut self.alone, 1),
            DataEvent::DataLost(why) => add(
                match why {
                    DataLoss::Indeterminate => &mut self.lost.indeterminate,
                    DataLoss::Expired => &mut self.lost.expired,
                    DataLoss::RetryLimit => &mut self.lost.retry_limit,
                    DataLoss::LeftBehind => &mut self.lost.left_behind,
                    DataLoss::HeldTooLong => &mut self.lost.held_too_long,
                },
                1,
            ),
            DataEvent::MsduRefused(_) => add(&mut self.not_taken, 1),
            DataEvent::BlockAckStartsAhead { .. }
            | DataEvent::BlockAckOverstated { .. }
            | DataEvent::NextChain(_) => {}
        }
    }
}

impl Hears for Chains {
    type Word = Self;
    const NEW: Self = Self {
        answered: 0,
        unanswered: 0,
        acknowledged: 0,
        retried: 0,
        dropped: 0,
        lengths: [0; BINS],
        alone: 0,
        lost: Lost {
            indeterminate: 0,
            expired: 0,
            retry_limit: 0,
            left_behind: 0,
            held_too_long: 0,
        },
        not_taken: 0,
    };
    fn word(&self) -> Self {
        *self
    }
    fn chains(word: Self) -> Option<Chains> {
        Some(word)
    }
}

fn add(count: &mut u32, more: u8) {
    *count = count.saturating_add(u32::from(more));
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_protocols_ieee80211_core_datapath::events::{AggregateSettled, AloneEnd};
    use oer_protocols_ieee80211_core_datapath::plane::IntakeRefusal;
    use oer_protocols_ieee80211_wire::qos::WmmUserPriority;

    fn chain(members: u8, answered: bool) -> DataEvent {
        DataEvent::AggregateSettled(AggregateSettled {
            answered,
            members,
            acknowledged: if answered { members } else { 0 },
            retried: if answered { 0 } else { members },
            ..AggregateSettled::default()
        })
    }

    #[test]
    fn chains_are_told_by_their_length_and_their_end() {
        let mut heard = Chains::NEW;
        for (members, answered) in [(1, true), (4, true), (5, true), (32, true), (64, false)] {
            heard.event(chain(members, answered));
        }
        heard.event(DataEvent::AloneSettled {
            tid: WmmUserPriority::default(),
            end: AloneEnd::Acknowledged,
        });
        let word = Chains::chains(heard.word()).unwrap();
        assert_eq!(word.lengths, [2, 1, 0, 0, 0, 0, 0, 2]);
        assert_eq!((word.answered, word.unanswered, word.alone), (4, 1, 1));
        assert_eq!((word.acknowledged, word.retried, word.dropped), (42, 64, 0));
    }

    /// A frame that the engine gives up is lost once, by its reason, whichever way it ended: in a chain, whose
    /// settlement drops it too, alone, or as it waited. One that it never took is refused.
    #[test]
    fn each_frame_that_did_not_go_is_counted_once_and_by_its_reason() {
        let mut heard = Chains::NEW;
        for why in [DataLoss::RetryLimit, DataLoss::Expired] {
            heard.event(DataEvent::DataLost(why));
        }
        heard.event(DataEvent::AggregateSettled(AggregateSettled {
            members: 2,
            dropped: 2,
            ..AggregateSettled::default()
        }));
        heard.event(DataEvent::DataLost(DataLoss::RetryLimit));
        heard.event(DataEvent::AloneSettled {
            tid: WmmUserPriority::default(),
            end: AloneEnd::Unanswered,
        });
        heard.event(DataEvent::DataLost(DataLoss::Expired));
        for why in [
            DataLoss::Indeterminate,
            DataLoss::LeftBehind,
            DataLoss::HeldTooLong,
        ] {
            heard.event(DataEvent::DataLost(why));
        }
        heard.event(DataEvent::MsduRefused(IntakeRefusal::NotToAGroup));
        let word = Chains::chains(heard.word()).unwrap();
        let expected = Lost {
            indeterminate: 1,
            expired: 2,
            retry_limit: 2,
            left_behind: 1,
            held_too_long: 1,
        };
        assert_eq!((word.lost, word.not_taken), (expected, 1));
        assert_eq!((word.dropped, word.alone), (2, 1));
    }

    /// Who hears nothing answers nothing, and takes no octet.
    #[test]
    fn nobody_costs_nothing() {
        fn asked<H: Hears>(heard: &H) -> Option<Chains> {
            H::chains(heard.word())
        }
        assert_eq!(asked(&()), None);
        assert_eq!(size_of::<((), <() as Hears>::Word)>(), 0);
        const { assert!(!<() as EventSink<DataEvent>>::ENABLED) }
    }
}
