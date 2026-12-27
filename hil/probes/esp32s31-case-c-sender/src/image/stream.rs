//! A stream (`stream`): the host's MSDUs through the data plane over the
//! same book and device as the probe's own frames, one chain at a time,
//! each chain's end settled before the next goes. The plane numbers, lays,
//! aggregates, bounds and retries as in the product; the probe gives it a
//! link, one TID's agreement and the rate the host asks, and counts.
use super::installed::Layout;
use super::rates::{Caps, ampdu_air, single_air};
use super::transmit::{
    Addresses, AggregatePlan, BUFFERS, BYTES, FRAME, ProbePort, Record, Sender, SinglePlan, edca,
    install_key, remove_key, tx_phase,
};
use super::{Duration, Failure, Timer, service, wait_micros};
use core::marker::PhantomData;
use core::num::NonZeroU8;
use oer_ip_espressif_wifi_mac_block::MacAckSnr;
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_contracts_settle::SettleCounter;
use oer_portable_values_bounded::Length;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AggregateEnd, AmpduRate, BackoffDraw, BackoffSource, BlockAckReport, FrameRoom, FrontLength,
    HardwareIs, Ieee80211Capabilities, InterfaceRole, Laying, NoBuffer, NotLaid, OpenGate,
    PortBase, PortRate, PortRates, Protection, Publish, Published, QueueNow, RetryPlan, RetryStage,
    Sent, SentOf, Settlement, SingleEnd, Station, SupportedEdca, TxOutcome, TxPort, TxTypes,
    Waiting,
};
use oer_protocols_ieee80211_core_datapath::AggregateRetry;
use oer_protocols_ieee80211_core_datapath::events::{AggregateSettled, DataEvent};
use oer_protocols_ieee80211_core_datapath::names::QueueOf;
use oer_protocols_ieee80211_core_datapath::numbers::TxNumbers;
use oer_protocols_ieee80211_core_datapath::plane::{
    AggregateRates, BssData, DataLink, DataPlane, HtLimits, NewLink, PeerLink, PlanRates, PpduPlan,
    Publishing, Starting, TxWindow,
};
use oer_protocols_ieee80211_core_datapath::queues::{QueueId, QueueSet};
use oer_protocols_ieee80211_core_datapath::record::NextWindow;
use oer_protocols_ieee80211_core_upper_mac::ccmp::{CcmpPacketNumberStep, CcmpTxPacketNumber};
use oer_protocols_ieee80211_core_upper_mac::protection::BssProtection;
use oer_protocols_ieee80211_core_upper_mac::sequence::SequenceCounter;
use oer_protocols_ieee80211_wire::address::{Bssid, OwnAddress};
use oer_protocols_ieee80211_wire::data::{DataHeaderTemplate, PeerQos};
use oer_protocols_ieee80211_wire::he::{BssColor, HeTxopDurationRtsThreshold};
use oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing;
use oer_protocols_ieee80211_wire::qos::{WmmAccessCategory, WmmUserPriority};
use oer_protocols_ieee80211_wire::security::LinkProtection;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::transmit::{NoDenial, TxLink, TxSent};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::OpenMac;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::dma::transmit::TxRoom;
use oer_soc_espressif_family_radio_ieee80211_transmit_book::Room;
use service::{AmpduAir, Disturb, SingleAir, StreamCipher, StreamEnded, StreamPpdu, Streamed};

/// The time a stream's MSDU has to leave, in TU: longer than its longest
/// aggregate (a PPDU's 5.5 ms) sent as often as the plane retries.
const LIFETIME_TU: u16 = 200;
/// How long a chain's settlement is awaited: its lifetime and as much again
/// for its end to be read.
const BOUND_MS: u32 = 2 * LIFETIME_TU as u32 + 1;
/// The standard's contention with that lifetime.
const EDCA: SupportedEdca<Caps> = edca::<LIFETIME_TU>();
/// How often a frame no answer names goes again: as a member of an
/// aggregate, and as a single.
const ATTEMPTS: NonZeroU8 = match NonZeroU8::new(4) {
    Some(attempts) => attempts,
    None => panic!("a frame goes at least once"),
};
/// The EtherType of a stream's MSDUs: IEEE 802's Local Experimental
/// Ethertype 1 (IEEE Std 802-2014, 9.2.4).
const ETHER_TYPE: [u8; 2] = [0x88, 0xb5];
/// An Ethernet frame of a stream: its header, then the most octets an MSDU
/// of it carries.
pub(super) type Msdu = [u8; ETHERNET + FRAME];
/// An Ethernet header's octets.
const ETHERNET: usize = 14;
static MSDU: static_cell::ConstStaticCell<Msdu> =
    static_cell::ConstStaticCell::new([0; ETHERNET + FRAME]);

/// The place of a stream's MSDU, taken once.
pub(super) fn msdu() -> Result<&'static mut Msdu, Failure> {
    MSDU.try_take().ok_or((tx_phase::PLACE, 4))
}

/// MEASURE (W): the offset of queue 0's `PRIMARY`, which `libpp[hal_mac_tx.o]::hal_mac_tx_is_cbw40`
/// reads.
const PRIMARY: u16 = 0x153c;

/// The most frames of a disturbed stream's first chain: the other buffers
/// are for what waits behind it, of which one is withdrawn.
const FIRST_CHAIN: u16 = 3;

/// What the plane's transmit side saw of the chains' ends.
struct Seen<'s> {
    tally: &'s mut service::StreamTally,
    /// Whether the next answer that acknowledges a frame loses one.
    disturb: Disturb,
    /// The BlockAck the last chain's end carried, as the MAC captured it.
    block_ack: Option<BlockAckReport>,
}

/// What the plane is told of an end `sent`, and the end counted: the one
/// answer to disturb loses its oldest acknowledged frame.
fn seen<'id>(seen: &mut Seen<'_>, sent: TxSent<'id, Caps>) -> TxSent<'id, Caps> {
    let Seen {
        tally,
        disturb,
        block_ack,
    } = seen;
    let add = |count: &mut u16| *count = count.saturating_add(1);
    *block_ack = None;
    match sent {
        Sent::Single { plan, outcome } => {
            add(&mut tally.singles);
            let outcome = match outcome {
                TxOutcome::Ended(SingleEnd::Delivered { air, .. })
                    if *disturb == Disturb::WithdrawAndKeep =>
                {
                    *disturb = Disturb::Nothing;
                    TxOutcome::Ended(SingleEnd::AckTimeout(air))
                }
                TxOutcome::Ended(SingleEnd::Delivered { .. }) => {
                    add(&mut tally.acknowledged);
                    outcome
                }
                TxOutcome::Ended(SingleEnd::AckTimeout(_)) => {
                    add(&mut tally.unanswered);
                    outcome
                }
                _ => {
                    add(&mut tally.other);
                    outcome
                }
            };
            Sent::Single { plan, outcome }
        }
        Sent::Aggregate { plan, outcome } => {
            add(&mut tally.aggregates);
            let outcome = match outcome {
                TxOutcome::Ended(AggregateEnd::Delivered { air, report, ack }) => {
                    *block_ack = Some(report);
                    let told = if *disturb == Disturb::WithdrawAndKeep && report.bitmap != 0 {
                        *disturb = Disturb::Nothing;
                        // The lowest bit set is the oldest frame named.
                        report.bitmap & report.bitmap.wrapping_sub(1)
                    } else {
                        report.bitmap
                    };
                    TxOutcome::Ended(AggregateEnd::Delivered {
                        air,
                        report: BlockAckReport::new(report.start_sequence, told),
                        ack,
                    })
                }
                TxOutcome::Ended(AggregateEnd::AckTimeout(_)) => {
                    add(&mut tally.unanswered);
                    outcome
                }
                _ => {
                    add(&mut tally.other);
                    outcome
                }
            };
            Sent::Aggregate { plan, outcome }
        }
    }
}

/// The plane's transmit side: the book and the device, lent for a call, and
/// what their ends came to.
struct Transmit<'t, 's, 'p, 'a, 'm, 'id, K: SettleCounter> {
    port: &'t mut ProbePort<'p, 'a, 'm, 'id, K>,
    seen: &'t mut Seen<'s>,
    brand: PhantomData<PortRate<'id, Caps>>,
}

impl<'id, K: SettleCounter> PortBase<'id> for Transmit<'_, '_, '_, '_, '_, 'id, K> {
    type Caps = Caps;
    type Layout = Layout;
}

impl<K: SettleCounter> TxTypes for Transmit<'_, '_, '_, '_, '_, '_, K> {
    type Link<I: InterfaceRole> = TxLink<I>;
    type Room = Room<TxRoom<BUFFERS, BYTES>, BUFFERS>;
    type Ack = MacAckSnr;
    type BlockAck = MacAckSnr;
    type Denial = NoDenial;
}

impl<'id, K: SettleCounter>
    TxPort<QueueId<1>, Record, SinglePlan<'id>, AggregatePlan<'id>, BYTES, BUFFERS>
    for Transmit<'_, '_, '_, '_, '_, 'id, K>
{
    fn lend(&mut self, queue: QueueId<1>, front: FrontLength) -> Result<Self::Room, NoBuffer> {
        self.port.lend(queue, front)
    }

    fn lay<'l, I: InterfaceRole, T>(
        &mut self,
        room: Self::Room,
        write: impl FnOnce(QueueId<1>, &mut [u8]) -> Result<Laying<'l, TxLink<I>, Record, BYTES>, T>,
    ) -> Result<(), NotLaid<T>>
    where
        TxLink<I>: 'l,
    {
        self.port.lay::<I, T>(room, write)
    }

    fn unused(&mut self, room: Self::Room) {
        self.port.unused(room);
    }

    fn rooms_out(&self) -> Length<BUFFERS> {
        self.port.rooms_out()
    }

    fn disown(&mut self, queue: QueueId<1>) {
        self.port.disown(queue);
    }

    fn publish<C: Ieee80211Capabilities>(
        &mut self,
        queue: QueueId<1>,
        publication: &mut impl Publish<Record, SinglePlan<'id>, AggregatePlan<'id>, C>,
    ) -> Published<Record> {
        self.port.publish(queue, publication)
    }

    fn settle<T: Settlement<Record>>(
        &mut self,
        ended: impl FnOnce(QueueId<1>, SentOf<Self, SinglePlan<'id>, AggregatePlan<'id>>) -> T,
    ) -> Option<T> {
        let Self { port, seen: at, .. } = self;
        port.settle(|queue, sent| ended(queue, seen(at, sent)))
    }

    fn queue(&self, queue: QueueId<1>) -> QueueNow<BUFFERS> {
        self.port.queue(queue)
    }

    fn air(&self, category: WmmAccessCategory) -> HardwareIs {
        self.port.air(category)
    }

    fn withdraw(&mut self, queue: QueueId<1>) -> Option<Record> {
        self.port.withdraw(queue)
    }

    fn rewrite(&mut self, queue: QueueId<1>, write: impl FnMut(&Record, Waiting<'_>)) {
        self.port.rewrite(queue, write)
    }
}

/// What a stream's MSDUs are laid with: the plane that takes them, the
/// link they go on and its numbers.
struct Source<'f> {
    plane: DataPlane<Caps, TxLink<Station>, (), Station, 1>,
    /// Every MSDU of the stream, one and the same.
    frame: &'f [u8],
    queue: QueueOf<Station, 1>,
    key: Option<CcmpTxPacketNumber>,
    cycles: &'f mut service::CycleSpans,
}

/// What became of a stream's next MSDU.
enum Took {
    Laid,
    /// The plane lets no buffer be lent now, or the book has none.
    Waits,
    /// Its buffer was lent, and the frame was not laid.
    Refused,
}

impl Source<'_> {
    /// The next MSDU: a buffer is lent, the frame is copied there and laid.
    fn lay<K: SettleCounter>(
        &mut self,
        tx: &mut Transmit<'_, '_, '_, '_, '_, '_, K>,
        now: oer_portable_time_values::Instant,
    ) -> Took {
        let Ok(front) = self.plane.may_lend(tx, |_| true, self.queue) else {
            return Took::Waits;
        };
        let Ok(mut room) = tx.lend(self.queue.id(), front) else {
            return Took::Waits;
        };
        let payload = self
            .frame
            .len()
            .checked_sub(ETHERNET)
            .map(Length::<FRAME>::new);
        let place = front
            .get()
            .checked_sub(ETHERNET)
            .and_then(|at| room.octets().get_mut(at..));
        let (Some(Ok(payload)), Some(place)) = (payload, place) else {
            tx.unused(room);
            return Took::Refused;
        };
        oer_portable_values_bounded::copy(place, self.frame);
        let key = self.key.as_mut();
        let laid = self
            .plane
            .lay(tx, self.queue.peer(), room, payload, now, || key);
        match laid {
            Ok(()) => Took::Laid,
            Err(_) => Took::Refused,
        }
    }
}

/// The stream's rates: one of each kind.
struct Rates<'id> {
    single: PortRate<'id, Caps>,
    aggregate: Option<AmpduRate<'id, Caps>>,
}

impl<'id> PlanRates<'id, Caps, 1> for Rates<'id> {
    fn single(&mut self, _plan: PpduPlan<1>) -> RetryPlan<PortRate<'id, Caps>> {
        RetryPlan::new(RetryStage {
            rate: self.single,
            transmissions: ATTEMPTS,
            protection: Protection::None,
        })
    }

    fn aggregate(&mut self, _plan: PpduPlan<1>) -> Option<AggregateRates<'id, Caps>> {
        self.aggregate.map(|rate| AggregateRates { rate })
    }
}

/// No backoff: the stream is alone in its queue, as every frame of the
/// probe.
struct NoBackoff;

impl BackoffSource for NoBackoff {
    fn draw(&mut self) -> BackoffDraw {
        BackoffDraw(0)
    }
}

/// What the plane told of one step.
#[derive(Default)]
struct Told {
    aggregate: Option<AggregateSettled>,
    lost: u16,
}

impl EventSink<DataEvent> for Told {
    fn event(&mut self, event: DataEvent) {
        match event {
            DataEvent::DataLost(_) => self.lost = self.lost.saturating_add(1),
            DataEvent::AggregateSettled(settled) => self.aggregate = Some(settled),
            DataEvent::MsduRefused(_) => {}
        }
    }
}

/// The stream's link from `to`'s transmitter to its BSSID; its TID and
/// that TID's window.
struct Linked {
    link: DataLink<Caps>,
    tid: WmmUserPriority,
    start: SequenceNumber,
    window: Option<TxWindow>,
}

/// The link of `request`, or the refusal of a request outside what the
/// sender sends: a receiver whose address is a group's is no receiver.
fn linked(to: &Addresses, request: &service::Stream) -> Result<Linked, service::Refusal> {
    if !service::STREAM_LENGTHS.contains(&request.length) {
        return Err(service::Refusal::LengthOutOfRange);
    }
    let color = BssColor::new(request.bss.color).ok_or(service::Refusal::NoSuchColor)?;
    let start = SequenceNumber::new(request.start).ok_or(service::Refusal::NoSuchWindow)?;
    let (window, spacing) = match request.ppdu {
        StreamPpdu::Singles { .. } => (None, MinimumMpduStartSpacing::NoRestriction),
        StreamPpdu::Aggregates {
            window, spacing, ..
        } => {
            if !(1..=64).contains(&window) {
                return Err(service::Refusal::NoSuchWindow);
            }
            (
                Some(TxWindow::new(start, u16::from(window))),
                match spacing {
                    service::Spacing::NoRestriction => MinimumMpduStartSpacing::NoRestriction,
                    service::Spacing::Us16 => MinimumMpduStartSpacing::Us16,
                },
            )
        }
    };
    let individual = |address: [u8; 6]| IndividualAddress::new(Eui48::new(address));
    let header = individual(to.transmitter)
        .zip(individual(to.bssid).and_then(Bssid::new))
        .map(|(own, bssid)| {
            DataHeaderTemplate::to_access_point(
                OwnAddress::new(own),
                bssid,
                PeerQos::Qos,
                match request.cipher {
                    StreamCipher::Open => LinkProtection::Open,
                    StreamCipher::Ccmp128 => LinkProtection::Ccmp,
                },
            )
        });
    header
        .zip(WmmUserPriority::new(request.category.tid()))
        .map(|(header, tid)| Linked {
            link: DataLink {
                bss: BssData {
                    edca: EDCA,
                    protection: BssProtection {
                        he_txop_rts_threshold: match request.bss.threshold {
                            service::RtsThreshold::Off => None,
                            // One unit: the plane estimates no duration, and
                            // any threshold protects every HE PPDU.
                            service::RtsThreshold::Every => HeTxopDurationRtsThreshold::new(1),
                        },
                        ..BssProtection::UNPROTECTED
                    },
                    color,
                },
                peer: PeerLink {
                    header,
                    retry: window.map(|_| AggregateRetry {
                        attempts: ATTEMPTS.get(),
                    }),
                    ht: window.map(|_| HtLimits {
                        spacing,
                        max_length: oer_protocols_ieee80211_wire::ampdu::PsduOctets::new(65_535),
                    }),
                    windows: [None; 8],
                    management: oer_protocols_ieee80211_wire::frame::FrameProtection::Unprotected,
                },
            },
            tid,
            start,
            window,
        })
        .ok_or(service::Refusal::NoReceiver)
}

impl<'id> Sender<'_, 'id> {
    /// The host's `request` from `to`'s transmitter to its receiver; what
    /// it came to is written into `streamed`, the caller's place for it.
    pub(super) async fn stream(
        &mut self,
        access: &mut OpenMac,
        timer: &(impl Timer + SettleCounter),
        (to, request, msdu): (&Addresses, &service::Stream, &mut Msdu),
        gate: &OpenGate<'_, 'id>,
        streamed: &mut Streamed,
    ) {
        *streamed = Streamed::of(StreamEnded::Sent);
        oer_protocols_ieee80211_core_datapath::MEASURE_OWN_WIDTH.store(
            request.bound == service::Bound::ItsOwn,
            core::sync::atomic::Ordering::Relaxed,
        );
        oer_soc_espressif_esp32s31_drivers_radio_ieee80211::transmit::MEASURE_ENDS.store(
            match request.ends {
                service::Ends::Ours => 0,
                service::Ends::Two => 1,
                service::Ends::LastAlone => 2,
            },
            core::sync::atomic::Ordering::Relaxed,
        );
        let (link, rates) = match self.planned(to, request) {
            Ok(planned) => planned,
            Err(refusal) => {
                streamed.ended = StreamEnded::Refused(refusal);
                return;
            }
        };
        let sent = match request.cipher {
            StreamCipher::Open => {
                self.chains(
                    access,
                    timer,
                    (to, request, msdu),
                    (link, rates, gate),
                    streamed,
                )
                .await
            }
            StreamCipher::Ccmp128 => match install_key(access, to.receiver) {
                Err(failure) => Err(failure),
                Ok(()) => {
                    let sent = self
                        .chains(
                            access,
                            timer,
                            (to, request, msdu),
                            (link, rates, gate),
                            streamed,
                        )
                        .await;
                    remove_key(access);
                    sent
                }
            },
        };
        streamed.tally.raised = self.raised();
        if let Err((phase, index)) = sent {
            streamed.ended = StreamEnded::Failed(service::Failure { phase, index });
        }
    }

    /// `request`'s link and rates.
    fn planned(
        &self,
        to: &Addresses,
        request: &service::Stream,
    ) -> Result<(Linked, Rates<'id>), service::Refusal> {
        let link = linked(to, request)?;
        // A frame of an aggregating stream with none to join it goes alone.
        let (single, aggregate) = match request.ppdu {
            StreamPpdu::Singles { rate } => (rate, None),
            StreamPpdu::Aggregates { rate, .. } => (
                match rate {
                    AmpduAir::Ht(_) => SingleAir::Legacy(service::Rate::Ofdm24M),
                    AmpduAir::He(rate) => SingleAir::He(rate),
                },
                Some(rate),
            ),
        };
        let port = &self.radio;
        let single = single_air(single)
            .and_then(|rate| port.rate(rate))
            .ok_or(service::Refusal::NoSuchRate)?;
        let aggregate = match aggregate {
            None => None,
            Some(rate) => Some(
                ampdu_air(rate)
                    .and_then(|rate| port.rate(rate))
                    .and_then(|rate| port.ampdu_rate(rate))
                    .ok_or(service::Refusal::NoSuchRate)?,
            ),
        };
        Ok((link, Rates { single, aggregate }))
    }

    /// `f` with the plane's transmit side.
    fn with_transmit<K: SettleCounter, T>(
        &mut self,
        access: &mut OpenMac,
        counter: &K,
        seen: &mut Seen<'_>,
        f: impl FnOnce(&mut Transmit<'_, '_, '_, '_, '_, 'id, K>) -> T,
    ) -> T {
        self.with_port(access.transmit(), counter, |port| {
            f(&mut Transmit {
                port,
                seen,
                brand: PhantomData,
            })
        })
    }

    /// The stream's chains, its key installed: what the host asked laid as
    /// the plane takes it, each chain published and its end settled.
    async fn chains(
        &mut self,
        access: &mut OpenMac,
        timer: &(impl Timer + SettleCounter),
        (to, request, msdu): (&Addresses, &service::Stream, &mut Msdu),
        (link, mut rates, gate): (Linked, Rates<'id>, &OpenGate<'_, 'id>),
        streamed: &mut Streamed,
    ) -> Result<(), Failure> {
        let Linked {
            link,
            tid,
            start,
            window,
        } = link;
        let queue = QueueOf::<Station, 1>::of_tid(tid);
        // The MSDU, every one the same octets: to the receiver, from the
        // transmitter, each octet after the header its offset's low byte.
        let header = [to.receiver, to.transmitter]
            .into_iter()
            .flatten()
            .chain(ETHER_TYPE);
        let body = (0..=u16::MAX).map(|offset| {
            let [low, _] = offset.to_le_bytes();
            low
        });
        for (cell, octet) in msdu.iter_mut().zip(header.chain(body)) {
            *cell = octet;
        }
        let frame = msdu
            .get(..ETHERNET.saturating_add(usize::from(request.length)))
            .ok_or((tx_phase::STREAM, 1))?;
        let (tx_link, key) = match request.cipher {
            StreamCipher::Open => (TxLink::<Station>::OPEN, None),
            StreamCipher::Ccmp128 => (
                TxLink::<Station>::CCMP128,
                Some(CcmpTxPacketNumber::of_new_key(CcmpPacketNumberStep::ONE)),
            ),
        };
        let counter = SequenceCounter::new(start);
        let Streamed {
            tally,
            intake,
            publication,
            chain,
            block_acks,
            ..
        } = streamed;
        let mut seen = Seen {
            tally,
            disturb: request.disturb,
            block_ack: None,
        };
        let mut laying = Source {
            plane: DataPlane::new(link.bss),
            frame,
            queue,
            key,
            cycles: intake,
        };
        let made = NewLink {
            data: link.peer,
            port: tx_link,
            numbers: TxNumbers::new(counter, Some([counter; 8])),
        };
        laying.plane.link(queue.peer(), made, ());
        laying.plane.agreement(queue, window);
        // Whether the disturbed stream's withdrawal is still to come.
        let mut disturb = request.disturb;
        loop {
            let most = match disturb {
                Disturb::WithdrawAndKeep => request.frames.min(FIRST_CHAIN),
                Disturb::Nothing => request.frames,
            };
            self.lay(access, timer, &mut seen, &mut laying, most)?;
            let waiting = self.with_transmit(access, timer, &mut seen, |tx| {
                tx.queue(queue.id()).waiting().get()
            });
            if waiting == 0 {
                if seen.tally.laid >= request.frames {
                    return Ok(());
                }
                return Err((tx_phase::STREAM, 5));
            }
            let head = laying.plane.window(queue).map(|window| window.head);
            let newest = start.wrapping_add(seen.tally.laid.saturating_sub(1));
            let mut told = Told::default();
            let now = timer.now();
            let (went, cycles) = self.with_transmit(access, timer, &mut seen, |tx| {
                let began = timer.sample();
                let went = laying.plane.publish(
                    tx,
                    gate,
                    |_| true,
                    QueueSet::first,
                    Starting {
                        now,
                        rates: &mut rates,
                        draws: &mut NoBackoff,
                    },
                    &mut told,
                );
                (went, timer.sample().since(began))
            });
            seen.tally.lost = seen.tally.lost.saturating_add(told.lost);
            match went {
                Publishing::Went => publication.add(cycles),
                // Every frame that waited had outlived its lifetime.
                Publishing::Dropped => continue,
                Publishing::Nothing => return Err((tx_phase::STREAM, 4)),
            }
            if disturb == Disturb::WithdrawAndKeep {
                // Its chain is on the air, or just ended. What waits behind
                // an aggregate fills the buffers, so the next frame is laid
                // into the one the withdrawal gave.
                self.lay(access, timer, &mut seen, &mut laying, request.frames)?;
                self.with_transmit(access, timer, &mut seen, |tx| tx.withdraw(queue.id()))
                    .ok_or((tx_phase::STREAM, 3))?;
                seen.tally.withdrawn = seen.tally.withdrawn.saturating_add(1);
                self.lay(access, timer, &mut seen, &mut laying, request.frames)?;
                disturb = Disturb::Nothing;
            }
            let end = now
                .checked_add(Duration::from_millis(BOUND_MS))
                .ok_or((tx_phase::END, 0))?;
            let mut told = Told::default();
            let published = timer.sample();
            let window = loop {
                let before = crate::pair::word(PRIMARY);
                let now = timer.now();
                let ended = self.with_transmit(access, timer, &mut seen, |tx| {
                    laying
                        .plane
                        .completed(tx, now, &mut rates, &mut told)
                        .map(|ended| ended.window)
                });
                if let Some(window) = ended {
                    chain.add(timer.sample().since(published));
                    let after = crate::pair::word(PRIMARY);
                    let tally = &mut *seen.tally;
                    tally.primary = [before, after];
                    for (counts, word) in [
                        (&mut tally.width_before, before),
                        (&mut tally.width_after, after),
                    ] {
                        if let Some(count) = counts.get_mut((word >> 25 & 3) as usize) {
                            *count = count.saturating_add(1);
                        }
                    }
                    break window;
                }
                if now >= end {
                    return Err(self.unsettled());
                }
                wait_micros(timer, 50).await;
            };
            let tally = &mut *seen.tally;
            tally.lost = tally.lost.saturating_add(told.lost);
            let Some(settled) = told.aggregate else {
                // A single: the window widens for one kept, and for no other.
                tally.kept = tally
                    .kept
                    .saturating_add(u16::from(window == NextWindow::Widened));
                continue;
            };
            tally.largest = tally.largest.max(settled.members);
            tally.acknowledged = tally
                .acknowledged
                .saturating_add(u16::from(settled.acknowledged));
            tally.kept = tally.kept.saturating_add(u16::from(settled.retried));
            if let Some((report, head)) = seen.block_ack.zip(head) {
                // The stream's first ones are named; the rest are counted.
                let _full = block_acks.push(service::BlockAckSeen {
                    head: head.get(),
                    newest: newest.get(),
                    members: settled.members,
                    start: report.start_sequence.get(),
                    bitmap: report.bitmap,
                });
            }
        }
    }

    /// Lay MSDUs while the plane lets a buffer be lent and the book has one, `most` of the
    /// stream in all. The cycles of a frame are those of the loan, the copy and the lay.
    fn lay(
        &mut self,
        access: &mut OpenMac,
        timer: &(impl Timer + SettleCounter),
        seen: &mut Seen<'_>,
        laying: &mut Source<'_>,
        most: u16,
    ) -> Result<(), Failure> {
        while seen.tally.laid < most {
            let now = timer.now();
            let (took, cycles) = self.with_transmit(access, timer, seen, |tx| {
                let began = timer.sample();
                let took = laying.lay(tx, now);
                (took, timer.sample().since(began))
            });
            match took {
                Took::Laid => {}
                // It is offered again after the next chain's end.
                Took::Waits => break,
                Took::Refused => return Err((tx_phase::STREAM, 2)),
            }
            laying.cycles.add(cycles);
            seen.tally.laid = seen.tally.laid.saturating_add(1);
        }
        Ok(())
    }
}
