//! The host's commands, carried out by the application's ends of the station.

use oer::station::{
    self, Asker, ConnectEnd, Counted, Hears, JoinedUnits, Named as Taken, Network, NetworkName,
    Passphrase, Password, RxRefusals, SaePassword, SaePasswordIdentifier, StaPhyRequest,
    StaProfile, StationRefusal, UnitsInParts,
};
use oer::time::{Clock, Duration, Instant};
use oer_hil_services_station::{
    Beside, ChainCounts, Chains, Commander, Connect, Connected, Counts, DatagramsMoved, Disconnect,
    Disconnected, EndRadio, LostFrames, MoveDatagrams, MoveStream, Moved, NameNetwork, Named,
    RadioEnded, ReadChains, ReadRefused, Refused, Security, Spent, StreamMoved, Streamed,
};
use oer_portable_memory_hand_over::QueueNotify;
use oer_portable_memory_hand_over::exchange::Asking;

use crate::speed::{Idles, whole};
use crate::stands::{linked, why};

/// The end that asks, or none: it is out while its question is in work, and gone with a question that was
/// let go.
enum End<'d, Q, A, N, M> {
    Here(Asking<'d, Q, A, N, M>),
    Out,
}

impl<Q, A, N: QueueNotify, M: QueueNotify> End<'_, Q, A, N, M> {
    /// The answer to `question`; `None` where nobody answers.
    async fn ask(&mut self, question: Q) -> Option<A> {
        let Self::Here(end) = core::mem::replace(self, Self::Out) else {
            return None;
        };
        let (answer, end) = end.ask(question).answered().await;
        *self = Self::Here(end);
        answer.ok()
    }
}

type Wakes = oer_portable_memory_hand_over::AtomicWaker;

/// The station's ends that the host's commands need. `N` tells the radio's level.
///
/// `I` is the account of the console's hart, where the network has one of its own.
pub struct Commands<'d, K, H: Hears, N, C, I> {
    network: End<'d, StaProfile<K>, Taken<K>, Wakes, Wakes>,
    connect: End<'d, (), ConnectEnd, Wakes, Wakes>,
    disconnect: End<'d, (), (), Wakes, Wakes>,
    stop: End<'d, (), (), Wakes, Wakes>,
    counted: End<'d, (), Counted<H>, N, Wakes>,
    speed: End<'d, MoveDatagrams, DatagramsMoved, Wakes, Wakes>,
    streams: End<'d, MoveStream, StreamMoved, Wakes, Wakes>,
    secrets: Asker<'d>,
    phy: StaPhyRequest<K>,
    clock: C,
    beside: I,
}

/// The end that asks the owner of the network's socket for datagrams.
pub type AsksSpeed<'d> = Asking<'d, MoveDatagrams, DatagramsMoved>;

/// The end that asks the owner of the server's seat for a stream.
pub type AsksStream<'d> = Asking<'d, MoveStream, StreamMoved>;

/// The end that asks where the station stands.
pub type AsksStanding<'d> = Asking<'d, (), station::Standing>;

impl<'d, K, H: Hears, N, C, I> Commands<'d, K, H, N, C, I> {
    /// They, over the ends of a station whose links are asked for as `phy` says, and the end for its
    /// standing.
    pub fn over(
        asks: station::Asks<'d, K>,
        secrets: Asker<'d>,
        (counted, speed, streams): (Asking<'d, (), Counted<H>, N>, AsksSpeed<'d>, AsksStream<'d>),
        phy: StaPhyRequest<K>,
        (clock, beside): (C, I),
    ) -> (Self, AsksStanding<'d>) {
        let commands = Self {
            network: End::Here(asks.network),
            connect: End::Here(asks.connect),
            disconnect: End::Here(asks.disconnect),
            stop: End::Here(asks.stop),
            counted: End::Here(counted),
            speed: End::Here(speed),
            streams: End::Here(streams),
            secrets,
            phy,
            clock,
            beside,
        };
        (commands, asks.standing)
    }
}

impl<K, H: Hears, N: QueueNotify, C, I> Commands<'_, K, H, N, C, I> {
    /// What the radio refused since its installation began; `None` where no data flows.
    async fn refused(&mut self) -> Option<Counts> {
        let counted = self.counted.ask(()).await?;
        let mut told = counts(&counted.refused?, counted.in_parts?, counted.joined);
        #[cfg(target_arch = "riscv32")]
        {
            // MEASURE: in the place of the refusals, the units of HT by MCS 0 to 7, without STBC and with it.
            let of = |at: usize| {
                use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::received::TOLD;
                let [low, high, ..] = TOLD
                    .get(at)
                    .map_or(0, |count| count.load(core::sync::atomic::Ordering::SeqCst))
                    .to_le_bytes();
                u16::from_le_bytes([low, high])
            };
            told.no_place_to_wait = of(0);
            told.late = of(1);
            told.fragment = of(2);
            told.link_held = of(3);
            told.no_link = of(4);
            told.foreign = of(5);
            told.unverified = of(6);
            told.no_key = of(7);
            told.earlier_key = of(8);
            told.replayed = of(9);
            told.duplicate = of(10);
            told.own = of(11);
            told.aggregated_eapol = of(12);
            told.undecapsulable = of(13);
            told.amsdu_addresses = of(14);
            told.no_agreement = of(15);
        }
        Some(told)
    }
}

/// What stood as a question for speed came: what the radio had refused, the time, and how long the console's hart had
/// waited.
struct Before {
    refused: Option<Counts>,
    begun: Instant,
    idle: Option<Duration>,
}

impl<K, H: Hears, N: QueueNotify, C: Clock, I: Idles> Commands<'_, K, H, N, C, I> {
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

/// The network of a request; `None` where a length is none's.
fn network(asked: &NameNetwork) -> Option<Network> {
    Some(Network {
        name: NetworkName::new(&asked.name)?,
        password: match &asked.security {
            Security::Wpa2 => Password::Wpa2(Passphrase::new(&asked.password)?),
            Security::Wpa2AndWpa3 => Password::Wpa2AndWpa3(Passphrase::new(&asked.password)?, None),
            Security::Wpa3 => Password::Wpa3(SaePassword::new(&asked.password)?, None),
            Security::Wpa3Named(identifier) => Password::Wpa3(
                SaePassword::new(&asked.password)?,
                Some(SaePasswordIdentifier::new(identifier).ok()?),
            ),
        },
    })
}

impl<K, H: Hears, N: QueueNotify, C: Clock, I: Idles> Commander for Commands<'_, K, H, N, C, I> {
    async fn name_network(&mut self, asked: NameNetwork) -> Named {
        let Some(network) = network(&asked) else {
            return Named::Unfit;
        };
        let begun = self.clock.now();
        let Ok(secret) = self.secrets.secret(network).await else {
            return Named::NoSecret;
        };
        let took = self.clock.now().checked_duration_since(begun);
        let profile = StaProfile {
            ssid: asked.name.clone(),
            security: secret.into(),
            phy: self.phy,
        };
        match self.network.ask(profile).await {
            Some(Ok(())) => Named::Taken {
                secret_us: took.map_or(0, |took| {
                    u32::try_from(took.as_micros()).unwrap_or(u32::MAX)
                }),
            },
            Some(Err(_)) | None => Named::Refused,
        }
    }

    async fn connect(&mut self, Connect: Connect) -> Connected {
        match self.connect.ask(()).await {
            Some(Ok(station::Connected::Linked(link))) => Connected::Linked(linked(&link)),
            Some(Ok(station::Connected::GivenUp(reason))) => Connected::GivenUp(why(reason)),
            Some(Ok(station::Connected::Replaced)) => Connected::Replaced,
            Some(Err(StationRefusal::NoNetwork)) => Connected::NoNetwork,
            Some(Err(_)) | None => Connected::Refused,
        }
    }

    async fn disconnect(&mut self, Disconnect: Disconnect) -> Disconnected {
        match self.disconnect.ask(()).await {
            Some(()) => Disconnected::Done,
            None => Disconnected::Unserved,
        }
    }

    async fn end_radio(&mut self, EndRadio: EndRadio) -> RadioEnded {
        match self.stop.ask(()).await {
            Some(()) => RadioEnded::Done,
            None => RadioEnded::Unserved,
        }
    }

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
}

const fn chains(sent: &station::Chains) -> ChainCounts {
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
