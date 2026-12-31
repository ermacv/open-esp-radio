//! The host's questions of the link, carried out by the owners of the network's socket and seat, and by the radio's counts.

use oer::radio::{Counted, Hears, JoinedUnits, RxRefusals, UnitsInParts};
use oer::time::{Clock, Duration, Instant};
use oer_hil_services_link::{
    Beside, ChainCounts, Chains, Commander, Counts, DatagramsMoved, LostFrames, Mac, MacLosses,
    MoveDatagrams, MoveStream, Moved, Observer, ReadChains, ReadMac, ReadRefused, Refused, Spent,
    StreamMoved, Streamed,
};
use oer_portable_memory_hand_over::QueueNotify;
use oer_portable_memory_hand_over::exchange::Asking;

use crate::speed::{Idles, whole};

/// The end that asks, or none: it is out while its question is in work, and gone with a question that was
/// let go.
pub enum End<'d, Q, A, N, M> {
    Here(Asking<'d, Q, A, N, M>),
    Out,
}

impl<Q, A, N: QueueNotify, M: QueueNotify> End<'_, Q, A, N, M> {
    /// The answer to `question`; `None` where nobody answers.
    pub async fn ask(&mut self, question: Q) -> Option<A> {
        let Self::Here(end) = core::mem::replace(self, Self::Out) else {
            return None;
        };
        let (answer, end) = end.ask(question).answered().await;
        *self = Self::Here(end);
        answer.ok()
    }
}

type Wakes = oer_portable_memory_hand_over::AtomicWaker;

/// The end that asks the owner of the network's socket for datagrams.
pub type AsksSpeed<'d> = Asking<'d, MoveDatagrams, DatagramsMoved>;

/// The end that asks the owner of the server's seat for a stream.
pub type AsksStream<'d> = Asking<'d, MoveStream, StreamMoved>;

/// Nothing of the link is observed: each question is a command.
pub struct NothingRead;

impl Observer for NothingRead {}

/// The ends that the host's questions of the link need. `N` tells the data's level.
///
/// `I` is the account of the console's hart, where the network has one of its own.
pub struct Moves<'d, H: Hears, N, C, I> {
    counted: End<'d, (), Counted<H>, N, Wakes>,
    speed: End<'d, MoveDatagrams, DatagramsMoved, Wakes, Wakes>,
    streams: End<'d, MoveStream, StreamMoved, Wakes, Wakes>,
    clock: C,
    beside: I,
}

impl<'d, H: Hears, N, C, I> Moves<'d, H, N, C, I> {
    /// They, over the end for the radio's counts and those of the network's users.
    pub fn over(
        counted: Asking<'d, (), Counted<H>, N>,
        (speed, streams): (AsksSpeed<'d>, AsksStream<'d>),
        (clock, beside): (C, I),
    ) -> Self {
        Self {
            counted: End::Here(counted),
            speed: End::Here(speed),
            streams: End::Here(streams),
            clock,
            beside,
        }
    }
}

impl<H: Hears, N: QueueNotify, C, I> Moves<'_, H, N, C, I> {
    /// What the radio refused since its installation began; `None` where no data flows.
    async fn refused(&mut self) -> Option<Counts> {
        let counted = self.counted.ask(()).await?;
        Some(counts(&counted.refused?, counted.in_parts?, counted.joined))
    }
}

/// What stood as a question for speed came: what the radio had refused, the time, and how long the console's hart had
/// waited.
struct Before {
    refused: Option<Counts>,
    begun: Instant,
    idle: Option<Duration>,
}

impl<H: Hears, N: QueueNotify, C: Clock, I: Idles> Moves<'_, H, N, C, I> {
    async fn before(&mut self) -> Before {
        let refused = self.refused().await;
        self.beside.begins();
        Before {
            refused,
            begun: self.clock.now(),
            idle: self.beside.idle(),
        }
    }

    /// The console's hart, what the radio refused, and what the hart did since `before`.
    async fn behind(&mut self, before: Before) -> (Option<Beside>, Option<Counts>, Option<Spent>) {
        let spent = self.beside.spent();
        let us = whole(self.clock.now().saturating_duration_since(before.begun));
        let beside = before
            .idle
            .zip(self.beside.idle())
            .map(|(before, after)| Beside {
                us,
                idle_us: whole(after.saturating_sub(before)),
            });
        // At once: what comes behind the measured time is slower to read, and refused for that.
        let refused = before
            .refused
            .zip(self.refused().await)
            .map(|(earlier, now)| now.since(&earlier));
        (beside, refused, spent)
    }
}

impl<H: Hears, N: QueueNotify, C: Clock, I: Idles> Commander for Moves<'_, H, N, C, I> {
    async fn read_refused(&mut self, ReadRefused: ReadRefused) -> Refused {
        let counted = self.counted.ask(()).await;
        let Some(counted) = counted else {
            return Refused::Unserved;
        };
        match counted.refused.zip(counted.in_parts) {
            Some((refused, in_parts)) => {
                Refused::Counted(counts(&refused, in_parts, counted.joined))
            }
            None => Refused::NoData,
        }
    }

    async fn move_datagrams(&mut self, asked: MoveDatagrams) -> DatagramsMoved {
        let before = self.before().await;
        let moved = self.speed.ask(asked).await;
        let (beside, refused, spent) = self.behind(before).await;
        match moved {
            Some(DatagramsMoved::Moved(moved)) => DatagramsMoved::Moved(Moved {
                beside,
                refused,
                spent,
                ..moved
            }),
            Some(other) => other,
            None => DatagramsMoved::Unserved,
        }
    }

    async fn move_stream(&mut self, asked: MoveStream) -> StreamMoved {
        let before = self.before().await;
        let moved = self.streams.ask(asked).await;
        let (beside, refused, spent) = self.behind(before).await;
        match moved {
            Some(StreamMoved::Moved(moved)) => StreamMoved::Moved(Streamed {
                beside,
                refused,
                spent,
                ..moved
            }),
            Some(other) => other,
            None => StreamMoved::Unserved,
        }
    }

    async fn read_chains(&mut self, ReadChains: ReadChains) -> Chains {
        match self.counted.ask(()).await {
            Some(counted) => H::chains(counted.heard)
                .map_or(Chains::NotCounted, |sent| Chains::Counted(chains(&sent))),
            None => Chains::Unserved,
        }
    }

    async fn read_mac(&mut self, ReadMac: ReadMac) -> Mac {
        match self.counted.ask(()).await {
            Some(counted) => counted.mac.map_or(Mac::NoRadio, |mac| {
                Mac::Counted(MacLosses {
                    spoiled: mac.spoiled.count(),
                    without_a_buffer: mac.without_a_buffer.count(),
                    overflows: mac.overflows.count(),
                })
            }),
            None => Mac::Unserved,
        }
    }
}

const fn chains(sent: &oer::radio::Chains) -> ChainCounts {
    ChainCounts {
        answered: sent.answered,
        unanswered: sent.unanswered,
        acknowledged: sent.acknowledged,
        retried: sent.retried,
        dropped: sent.dropped,
        lengths: sent.lengths,
        alone: sent.alone,
        lost: LostFrames {
            indeterminate: sent.lost.indeterminate,
            expired: sent.lost.expired,
            retry_limit: sent.lost.retry_limit,
            left_behind: sent.lost.left_behind,
            held_too_long: sent.lost.held_too_long,
        },
        not_taken: sent.not_taken,
    }
}

const fn counts(refused: &RxRefusals, in_parts: UnitsInParts, joined: JoinedUnits) -> Counts {
    Counts {
        no_place_to_wait: refused.no_place_to_wait,
        late: refused.late,
        fragment: refused.fragment,
        link_held: refused.link_held,
        no_link: refused.no_link,
        foreign: refused.foreign,
        unverified: refused.unverified,
        no_key: refused.no_key,
        earlier_key: refused.earlier_key,
        replayed: refused.replayed,
        duplicate: refused.duplicate,
        own: refused.own,
        aggregated_eapol: refused.aggregated_eapol,
        undecapsulable: refused.undecapsulable,
        amsdu_addresses: refused.amsdu_addresses,
        no_agreement: refused.no_agreement,
        reorder: refused.reorder,
        joined_two: joined.two,
        joined_three: joined.three,
        joined_lent: joined.lent,
        in_parts: in_parts.begun,
        in_parts_lost: in_parts.lost,
        gave_way: in_parts.gave_way,
    }
}
