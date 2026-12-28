//! What the worker shares with the callers: the running boot, the requests
//! waiting for their answers and the counters.
//!
//! An answer or a refusal goes to the slot of the request that it names. The
//! boot's Hello is the boot's, which the link holds. An event goes to the stream that it names,
//! behind the answer that opened it. Everything else
//! (a late answer to a forgotten request, anything the device sent unasked) is counted as
//! unawaited and dropped: the link keeps nothing nobody waits for.

use std::{collections::VecDeque, num::NonZeroU16};

use oer_protocols_host_link_wire::{Arrival, Broken, Frame, RejectReason, RequestNumber, Sent};
use zeroize::Zeroizing;

use crate::console::{Came, Noted};
use crate::{Boot, BootStats, Counters, Health, LinkError};

/// Requests that may wait for their answers at once.
pub const MAX_PENDING: usize = 16;

/// What a device says beside its answers, kept until taken; the oldest makes room for a newer
/// and is counted as lost.
pub const NOTES_CAPACITY: usize = 1024;

/// Ended boots whose counters [`Health`] keeps: one link may follow a board over many restarts.
pub const PAST_BOOTS: usize = 64;

/// What the device said to a request.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Said {
    Answer(Zeroizing<Vec<u8>>),
    Refusal(RejectReason),
}

/// A request waiting for its answer.
struct Slot {
    request: RequestNumber,
    said: Option<Said>,
}

/// A stream that a caller opened, and what it gave.
struct Streaming {
    request: RequestNumber,
    /// The events that may come still.
    credit: u16,
    stands: Stands,
}

/// Where a stream stands.
enum Stands {
    /// Its answer did not come. An event before that is of an opening before, whose request may
    /// have had the same number: a host that is gone counted its requests from one as well.
    Asked,
    Open(VecDeque<Zeroizing<Vec<u8>>>),
    /// Behind these events so many frames did not come.
    Ended(VecDeque<Zeroizing<Vec<u8>>>, NonZeroU16),
}

/// What a stream has for who opened it.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Streamed {
    Event(Zeroizing<Vec<u8>>),
    Gap(NonZeroU16),
}

/// Who runs, for who asked a boot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Runs {
    /// Nothing was heard of another boot.
    NoOther,
    /// A frame of another start came; which boot it is, once its Hello did.
    Another { boot_id: Option<u64> },
}

/// The running boot as the link saw it.
struct Running {
    stats: BootStats,
    /// Who it is, once its Hello came.
    boot: Option<Boot>,
}

#[derive(Default)]
pub(crate) struct State {
    running: Option<Running>,
    past: VecDeque<BootStats>,
    pending: Vec<Slot>,
    streams: Vec<Streaming>,
    /// The boots seen.
    boots: u32,
    /// The Hellos heard, of any boot.
    hellos: u64,
    pub(crate) counters: Counters,
    notes: VecDeque<Noted>,
    notes_lost: u64,
    /// Lines lost since the last [`Self::take_notes`].
    notes_unreported: u64,
    failure: Option<LinkError>,
}

impl State {
    pub(crate) fn fail(&mut self, error: LinkError) {
        self.failure.get_or_insert(error);
    }

    pub(crate) fn failure(&self) -> Option<&LinkError> {
        self.failure.as_ref()
    }

    /// How many Hellos were heard.
    pub(crate) const fn hellos(&self) -> u64 {
        self.hellos
    }

    /// Whether another boot than `boot_id` runs.
    pub(crate) fn runs(&self, boot_id: u64) -> Runs {
        match &self.running {
            Some(running) if running.stats.boot_id != Some(boot_id) => Runs::Another {
                boot_id: running.stats.boot_id,
            },
            Some(_) | None => Runs::NoOther,
        }
    }

    /// The running boot's identity, once its Hello said it.
    pub(crate) fn boot_id(&self) -> Option<u64> {
        self.running.as_ref()?.stats.boot_id
    }

    /// Count `asks` for the running boot's Hello against it.
    pub(crate) fn count_hello_asks(&mut self, asks: u32) {
        if let Some(running) = self.running.as_mut() {
            running.stats.hello_asks = running.stats.hello_asks.saturating_add(asks);
        }
    }

    /// The running boot, once its Hello arrived.
    pub(crate) fn hello(&self) -> Option<Boot> {
        self.running.as_ref()?.boot
    }

    pub(crate) fn health(&self) -> Health {
        Health {
            counters: self.counters,
            boots: self.boots,
            running: self.running.as_ref().map(|running| running.stats),
            past: self.past.iter().copied().collect(),
            notes_lost: self.notes_lost,
        }
    }

    /// Another boot runs.
    fn restarted(&mut self, missing: u64) {
        self.boots = self.boots.saturating_add(1);
        let running = Running {
            stats: BootStats {
                missing,
                ..BootStats::default()
            },
            boot: None,
        };
        if let Some(ended) = self.running.replace(running) {
            if self.past.len() == PAST_BOOTS {
                self.past.pop_front();
            }
            self.past.push_back(ended.stats);
        }
    }

    /// Takes what the console's reader gives.
    pub(crate) fn take(&mut self, came: Came<'_>) {
        match came {
            Came::Frame(arrival, frame) => self.receive(arrival, frame),
            // Another version is an image of another protocol.
            Came::Broken(Broken::Version(version), _) => {
                self.fail(LinkError::Protocol(format!(
                    "the device speaks version {version} of the link"
                )));
            }
            // The ROM's text and torn frames show in the counters.
            Came::Broken(broken, octets) => self.counters.count(broken, octets),
            Came::Noted(noted) => self.note(noted),
        }
    }

    /// Takes a whole frame, which stands to the one before it as `arrival` says, into the boot
    /// accounting, then what it says into its request's slot; what no slot waits for is counted
    /// and dropped.
    fn receive(&mut self, arrival: Arrival, frame: &Frame<'_>) {
        self.counters.frames = self.counters.frames.saturating_add(1);
        let sent = match frame.sent() {
            Ok(sent) => sent,
            Err(error) => {
                self.fail(LinkError::Protocol(format!(
                    "a whole frame of the device says nothing: {error:?}"
                )));
                return;
            }
        };
        // Another boot whose start has the number of the last one's, as after a power cycle or
        // 256 starts later: its Hello says so, whatever its own number says of the last boot's.
        let another = match (&sent, self.boot_id()) {
            (Sent::Hello(hello), Some(known)) => known != hello.boot,
            _ => false,
        };
        match arrival {
            Arrival::Started { missed } => self.restarted(missed.into()),
            Arrival::First => self.restarted(0),
            Arrival::After(_) | Arrival::Again | Arrival::Next if another => self.restarted(0),
            Arrival::After(missed) => {
                if let Some(running) = self.running.as_mut() {
                    running.stats.missing =
                        running.stats.missing.saturating_add(missed.get().into());
                }
                for stream in &mut self.streams {
                    if let Stands::Open(events) = &mut stream.stands {
                        stream.stands = Stands::Ended(std::mem::take(events), missed);
                    }
                }
            }
            // It says nothing new.
            Arrival::Again => {
                self.counters.repeated = self.counters.repeated.saturating_add(1);
                return;
            }
            Arrival::Next => {}
        }
        let (request, said) = match sent {
            Sent::Hello(hello) => {
                if hello.boot == 0 {
                    self.fail(LinkError::Protocol(
                        "the device sent the reserved boot identity 0".to_owned(),
                    ));
                    return;
                }
                self.hellos = self.hellos.saturating_add(1);
                if let Some(running) = self.running.as_mut() {
                    running.stats.boot_id = Some(hello.boot);
                    running.boot = Some(Boot {
                        boot_id: hello.boot,
                        start: frame.head.start,
                        hello,
                    });
                }
                return;
            }
            Sent::Answer(answer) => (
                answer.request,
                Said::Answer(Zeroizing::new(answer.payload.to_vec())),
            ),
            Sent::Refusal(refusal) => (refusal.request, Said::Refusal(refusal.reason)),
            // They are shown and answer nothing.
            Sent::Stage(_) | Sent::Log(_) | Sent::Lost(_) | Sent::CrashStack(_) => return,
            Sent::Event(event) => {
                self.event(event.request, event.payload);
                return;
            }
        };
        if matches!(said, Said::Answer(_))
            && let Some(stream) = self.stream(request)
        {
            stream.stands = Stands::Open(VecDeque::new());
        }
        let slot = self
            .pending
            .iter_mut()
            .find(|slot| slot.said.is_none() && slot.request == request);
        match slot {
            Some(slot) => slot.said = Some(said),
            None => self.unawaited(),
        }
    }

    fn stream(&mut self, request: RequestNumber) -> Option<&mut Streaming> {
        self.streams
            .iter_mut()
            .find(|stream| stream.request == request)
    }

    /// Takes the event `payload` of the stream that `request` opened.
    fn event(&mut self, request: RequestNumber, payload: &[u8]) {
        let Some(Streaming {
            credit,
            stands: Stands::Open(events),
            ..
        }) = self.stream(request)
        else {
            self.unawaited();
            return;
        };
        match credit.checked_sub(1) {
            Some(left) => {
                *credit = left;
                events.push_back(Zeroizing::new(payload.to_vec()));
            }
            None => self.fail(LinkError::Protocol(format!(
                "the device sent an event of request {} past its credit",
                request.0
            ))),
        }
    }

    /// Keep the events of the stream that `request` opens, up to `credit` of them.
    pub(crate) fn follow(&mut self, request: RequestNumber, credit: u16) {
        self.streams.push(Streaming {
            request,
            credit,
            stands: Stands::Asked,
        });
    }

    /// So many more events of the stream may come: they are given to the device next.
    pub(crate) fn give(&mut self, request: RequestNumber, more: u16) {
        if let Some(stream) = self.stream(request) {
            stream.credit = stream.credit.saturating_add(more);
        }
    }

    /// The next event of the stream that `request` opened, and behind the last one the gap that
    /// ended it.
    pub(crate) fn next(&mut self, request: RequestNumber) -> Option<Streamed> {
        match &mut self.stream(request)?.stands {
            Stands::Asked => None,
            Stands::Open(events) => events.pop_front().map(Streamed::Event),
            Stands::Ended(events, missed) => {
                let gap = Streamed::Gap(*missed);
                Some(events.pop_front().map_or(gap, Streamed::Event))
            }
        }
    }

    /// Nobody takes the events of the stream any more: a later one is unawaited.
    pub(crate) fn leave(&mut self, request: RequestNumber) {
        self.streams.retain(|stream| stream.request != request);
    }

    fn unawaited(&mut self) {
        if let Some(running) = self.running.as_mut() {
            running.stats.unawaited = running.stats.unawaited.saturating_add(1);
        }
    }

    /// Reserve a slot for the answer to `request`; `false` when [`MAX_PENDING`] requests wait
    /// already.
    pub(crate) fn expect(&mut self, request: RequestNumber) -> bool {
        if self.pending.len() >= MAX_PENDING {
            return false;
        }
        self.pending.push(Slot {
            request,
            said: None,
        });
        true
    }

    /// What the device said to `request`, once it did; the slot stays
    /// reserved until [`Self::forget`].
    pub(crate) fn said(&mut self, request: RequestNumber) -> Option<Said> {
        self.pending
            .iter_mut()
            .find(|slot| slot.request == request)?
            .said
            .take()
    }

    /// Release `request`'s slot: a later answer is unawaited.
    pub(crate) fn forget(&mut self, request: RequestNumber) {
        self.pending.retain(|slot| slot.request != request);
    }

    /// Keep what is shown of the device; beyond [`NOTES_CAPACITY`] it displaces the oldest.
    fn note(&mut self, noted: Noted) {
        if self.notes.len() == NOTES_CAPACITY {
            self.notes.pop_front();
            self.notes_lost = self.notes_lost.saturating_add(1);
            self.notes_unreported = self.notes_unreported.saturating_add(1);
        }
        self.notes.push_back(noted);
    }

    /// What is kept to be shown, and how much was lost since the last call.
    pub(crate) fn take_notes(&mut self) -> crate::DeviceNotes {
        crate::DeviceNotes {
            said: self.notes.drain(..).collect(),
            lost: std::mem::take(&mut self.notes_unreported),
        }
    }
}

#[cfg(test)]
mod tests;
