//! What the worker shares with the callers: the running boot, the requests
//! waiting for their answers and the counters.
//!
//! An answer or a refusal goes to the slot of the request that it names. The
//! boot's Hello is the boot's, which the link holds. Everything else
//! (a late answer to a forgotten request, anything the device sent unasked) is counted as
//! unawaited and dropped: the link keeps nothing nobody waits for.

use std::collections::VecDeque;

use oer_protocols_host_link_wire::{Arrival, Frame, Order, RejectReason, RequestNumber, Sent};
use zeroize::Zeroizing;

use crate::log::{Heard, Program};
use crate::{Boot, BootStats, Counters, Health, LinkError};

/// Requests that may wait for their answers at once.
pub const MAX_PENDING: usize = 16;

/// Diagnostic lines kept until taken; the oldest one makes room for a newer
/// and is counted as lost.
pub const NOTES_CAPACITY: usize = 1024;

/// Ended boots whose counters [`Health`] keeps.
pub const PAST_BOOTS: usize = 4;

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
    order: Order,
    running: Option<Running>,
    past: VecDeque<BootStats>,
    pending: Vec<Slot>,
    /// The boots seen.
    boots: u32,
    /// The Hellos heard, of any boot.
    hellos: u64,
    pub(crate) counters: Counters,
    notes: VecDeque<String>,
    program: Program,
    log: VecDeque<Heard>,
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

    /// How many boots were seen.
    pub(crate) const fn boots(&self) -> u32 {
        self.boots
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

    /// Takes a whole frame into the boot accounting, then what it says into its request's slot;
    /// what no slot waits for is counted and dropped.
    pub(crate) fn receive(&mut self, frame: &Frame<'_>) {
        self.counters.frames = self.counters.frames.saturating_add(1);
        let arrival = self.order.take(frame.head);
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
            }
            // It says nothing new.
            Arrival::Again => {
                self.counters.repeated = self.counters.repeated.saturating_add(1);
                return;
            }
            Arrival::Next => {}
        }
        let heard = self.program.read(arrival, &sent);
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
            Sent::Log(_) | Sent::Lost(_) => {
                if let Some(heard) = heard {
                    let displaced = keep(&mut self.log, heard);
                    self.displaced(displaced);
                }
                return;
            }
            Sent::Stage(_) | Sent::Event(_) => {
                self.unawaited();
                return;
            }
        };
        let slot = self
            .pending
            .iter_mut()
            .find(|slot| slot.said.is_none() && slot.request == request);
        match slot {
            Some(slot) => slot.said = Some(said),
            None => self.unawaited(),
        }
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

    /// Keep diagnostic `lines`, displacing the oldest beyond
    /// [`NOTES_CAPACITY`].
    pub(crate) fn note(&mut self, lines: Vec<String>) {
        for line in lines {
            let displaced = keep(&mut self.notes, line);
            self.displaced(displaced);
        }
    }

    /// Count what [`keep`] displaced.
    fn displaced(&mut self, lines: u64) {
        self.notes_lost = self.notes_lost.saturating_add(lines);
        self.notes_unreported = self.notes_unreported.saturating_add(lines);
    }

    /// The kept diagnostic lines and how many were lost since the last call.
    pub(crate) fn take_notes(&mut self) -> crate::DeviceNotes {
        crate::DeviceNotes {
            lines: self.notes.drain(..).collect(),
            log: self.log.drain(..).collect(),
            lost: std::mem::take(&mut self.notes_unreported),
        }
    }
}

/// Keep `line` in `lines`, which hold [`NOTES_CAPACITY`] at the most: how many of the oldest it
/// displaced.
fn keep<T>(lines: &mut VecDeque<T>, line: T) -> u64 {
    let displaced = if lines.len() == NOTES_CAPACITY {
        lines.pop_front();
        1
    } else {
        0
    };
    lines.push_back(line);
    displaced
}

#[cfg(test)]
mod tests;
