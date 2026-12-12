//! What the worker shares with the callers: the running boot, the requests
//! waiting for their responses and the counters.
//!
//! A device message goes to the slot of the request that waits for it. The
//! boot's Hello is the boot's, which the link holds. Every other message
//! (a late answer to a forgotten request, an answer of another key or
//! another session, anything the device sent unasked) is counted as
//! unawaited and dropped: the link keeps no message nobody waits for.

use std::collections::VecDeque;

use oer_protocols_hil_protocol::{Key, Message, base::Hello};

use crate::{Boot, BootStats, Health, LinkError, Received};

/// Requests that may wait for their responses at once.
pub const MAX_PENDING: usize = 16;

/// Diagnostic lines kept until taken; the oldest one makes room for a newer
/// and is counted as lost.
pub const NOTES_CAPACITY: usize = 1024;

/// Ended boots whose counters [`Health`] keeps.
pub const PAST_BOOTS: usize = 4;

/// A request waiting for its response.
struct Slot {
    boot_id: u64,
    request_id: u32,
    response: Key,
    message: Option<Received>,
}

/// The running boot as the link saw it.
struct Running {
    stats: BootStats,
    hello: Option<Hello>,
    /// The device sequence number the next message carries.
    sequence: u32,
}

impl Running {
    fn new(message: &Received) -> Self {
        Self {
            stats: BootStats {
                boot_id: message.boot_id,
                ..BootStats::default()
            },
            hello: None,
            sequence: message.message_sequence,
        }
    }
}

#[derive(Default)]
pub(crate) struct State {
    running: Option<Running>,
    past: VecDeque<BootStats>,
    pending: Vec<Slot>,
    boots: u32,
    pub(crate) counters: oer_protocols_hil_protocol::DecodeCounters,
    notes: VecDeque<String>,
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

    /// The running boot's identity, once a frame showed it.
    pub(crate) fn boot_id(&self) -> Option<u64> {
        self.running.as_ref().map(|running| running.stats.boot_id)
    }

    /// Count `asks` of `base::GetHello` against the running boot, whose
    /// Hello they waited for.
    pub(crate) fn count_hello_asks(&mut self, asks: u32) {
        if let Some(running) = self.running.as_mut() {
            running.stats.hello_asks = running.stats.hello_asks.saturating_add(asks);
        }
    }

    /// The running boot, once its Hello arrived.
    pub(crate) fn hello(&self) -> Option<Boot> {
        let running = self.running.as_ref()?;
        Some(Boot {
            boot_id: running.stats.boot_id,
            hello: running.hello?,
        })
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

    /// Takes `message` into the boot accounting, then into its request's
    /// slot; a message no slot waits for is counted and dropped.
    pub(crate) fn receive(&mut self, message: Received) {
        if message.boot_id == 0 {
            self.fail(LinkError::Protocol(
                "the device sent the reserved boot identity 0".to_owned(),
            ));
            return;
        }
        match self.running.as_mut() {
            Some(running) if running.stats.boot_id == message.boot_id => {
                let missing = message.message_sequence.wrapping_sub(running.sequence);
                if missing > u32::MAX / 2 {
                    let error = LinkError::Protocol(format!(
                        "device message {} repeats or reorders boot {:016x}'s sequence",
                        message.message_sequence, message.boot_id
                    ));
                    self.fail(error);
                    return;
                }
                running.stats.missing = running.stats.missing.saturating_add(missing.into());
            }
            _ => {
                self.boots = self.boots.saturating_add(1);
                if let Some(ended) = self.running.replace(Running::new(&message)) {
                    if self.past.len() == PAST_BOOTS {
                        self.past.pop_front();
                    }
                    self.past.push_back(ended.stats);
                }
            }
        }
        let Some(running) = self.running.as_mut() else {
            return;
        };
        running.sequence = message.message_sequence.wrapping_add(1);
        let hello = message.decode::<Hello>().and_then(Result::ok);
        if hello.is_some() {
            running.hello = hello;
        }
        if let Some(slot) = self.pending.iter_mut().find(|slot| {
            slot.message.is_none()
                && slot.boot_id == message.boot_id
                && slot.request_id == message.request_id
                && message.session_id == 0
                && (message.key == slot.response
                    || message.key == <oer_protocols_hil_protocol::base::Rejected as Message>::KEY)
        }) {
            slot.message = Some(message);
            return;
        }
        // A Hello outside a request is the boot's, which the link holds.
        if hello.is_none() {
            running.stats.unawaited = running.stats.unawaited.saturating_add(1);
        }
    }

    /// Reserve a slot for the response to `request_id` of `boot_id`;
    /// `false` when [`MAX_PENDING`] requests wait already.
    pub(crate) fn expect(&mut self, boot_id: u64, request_id: u32, response: Key) -> bool {
        if self.pending.len() >= MAX_PENDING {
            return false;
        }
        self.pending.push(Slot {
            boot_id,
            request_id,
            response,
            message: None,
        });
        true
    }

    /// The response to `request_id`, once it arrived; the slot stays
    /// reserved until [`Self::forget`].
    pub(crate) fn response(&mut self, request_id: u32) -> Option<Received> {
        self.pending
            .iter_mut()
            .find(|slot| slot.request_id == request_id)?
            .message
            .take()
    }

    /// Release `request_id`'s slot: a later response is unawaited.
    pub(crate) fn forget(&mut self, request_id: u32) {
        self.pending.retain(|slot| slot.request_id != request_id);
    }

    /// Keep diagnostic `lines`, displacing the oldest beyond
    /// [`NOTES_CAPACITY`].
    pub(crate) fn note(&mut self, lines: Vec<String>) {
        for line in lines {
            if self.notes.len() == NOTES_CAPACITY {
                self.notes.pop_front();
                self.notes_lost = self.notes_lost.saturating_add(1);
                self.notes_unreported = self.notes_unreported.saturating_add(1);
            }
            self.notes.push_back(line);
        }
    }

    /// The kept diagnostic lines and how many were lost since the last call.
    pub(crate) fn take_notes(&mut self) -> crate::DeviceNotes {
        crate::DeviceNotes {
            lines: self.notes.drain(..).collect(),
            lost: std::mem::take(&mut self.notes_unreported),
        }
    }
}

#[cfg(test)]
mod tests;
