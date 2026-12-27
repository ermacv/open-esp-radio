//! The SA Query procedure (IEEE Std 802.11-2020, 11.13), of a station and of
//! an access point.
//!
//! Under management frame protection an unprotected frame that would end an
//! association may be forged. Who holds the association then asks the other
//! side with protected SA Query Requests whether it still does: a station its
//! access point after an unprotected disconnect, an access point its client
//! after an unprotected association request. A matching protected Response
//! ends the procedure and keeps the association. What a procedure without an
//! answer means is each side's.
//!
//! [`RunningSaQuery`] exists while a procedure runs. It asks once at its
//! begin and again every [`SaQueryNumbers::retry`], under the next
//! transaction identifier, and a Response matches any Request of it. It ends
//! without an answer at [`SaQueryNumbers::timeout`], or at the retry after
//! the last of [`SaQueryNumbers::requests`] Requests.
//!
//! SOURCE(esp32s31): complete pinned `libnet80211.a[ieee80211_sta.o]::
//! sta_try_sa_query_process`, `sta_sa_query_process_timeout`,
//! `sta_try_sa_query`, `sta_sa_query_timeout`,
//! `libnet80211.a[ieee80211.o]::ieee80211_recv_sa_query_resp` and
//! `libnet80211.a[ieee80211_hostap.o]::ap_try_sa_query_process`: one shape
//! and the same numbers on both sides.

use core::num::NonZeroU8;

use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_wire::management_protection::SaQueryTransaction;

/// Modulus the vendor reduces its random first transaction identifier by.
const TRANSACTION_MODULUS: u32 = 65_525;

/// The numbers of a procedure, the owner's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SaQueryNumbers {
    /// The time from one Request to the next.
    pub retry: Duration,
    /// The longest a procedure runs.
    pub timeout: Duration,
    /// The Requests after which the next retry ends it.
    pub requests: NonZeroU8,
}

/// What a running procedure asks of its owner at one instant.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaQueryStep {
    /// Nothing yet.
    Wait,
    /// Send one SA Query Request with this transaction identifier.
    Request(SaQueryTransaction),
    /// The other side did not answer: the procedure is over.
    Unanswered,
}

/// Whether a Response answers a procedure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaQueryMatch {
    /// It answers one of the procedure's Requests: the procedure is over.
    Answered,
    /// It answers another Request, or none.
    Another,
}

/// The procedure cannot schedule its complete response window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SaQueryDeadlineOverflow;

/// One procedure of one association, while it runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RunningSaQuery {
    /// Transaction identifier of the latest Request.
    transaction: SaQueryTransaction,
    /// Requests sent in this procedure.
    requests: NonZeroU8,
    /// When [`Self::step`] is next due: at the next retry, or at the timeout
    /// when that comes first.
    next: Instant,
    timeout: Instant,
}

impl RunningSaQuery {
    /// Begin a procedure: its first Request goes now
    /// ([`Self::transaction`]). `random` draws its transaction identifier.
    ///
    /// # Errors
    ///
    /// The timeout is past the end of time: PMF cannot leave this check
    /// outstanding, so nothing began.
    pub fn begin(
        now: Instant,
        random: [u8; 4],
        numbers: &SaQueryNumbers,
    ) -> Result<Self, SaQueryDeadlineOverflow> {
        let timeout = now
            .checked_add(numbers.timeout)
            .ok_or(SaQueryDeadlineOverflow)?;
        let first = u32::from_le_bytes(random) % TRANSACTION_MODULUS;
        Ok(Self {
            transaction: SaQueryTransaction::from_bytes([0; 2]).with_identifier(first as u16),
            requests: NonZeroU8::MIN,
            next: now.saturating_add(numbers.retry).min(timeout),
            timeout,
        })
    }

    /// The transaction identifier of the latest Request.
    pub const fn transaction(&self) -> SaQueryTransaction {
        self.transaction
    }

    /// When the procedure ends unless the other side answers. It does so even
    /// while frames may not leave.
    pub const fn timeout(&self) -> Instant {
        self.timeout
    }

    /// When the procedure next needs its owner.
    pub const fn next_deadline(&self) -> Instant {
        self.next
    }

    /// The same, its times put off `by` as long as nothing could go: the time in which the other side
    /// cannot be asked is none in which it does not answer.
    #[must_use]
    pub const fn delayed(self, by: Duration) -> Self {
        Self {
            next: self.next.saturating_add(by),
            timeout: self.timeout.saturating_add(by),
            ..self
        }
    }

    /// Match one protected SA Query Response.
    pub fn matches(&self, response: SaQueryTransaction) -> SaQueryMatch {
        let behind = self
            .transaction
            .identifier()
            .wrapping_sub(response.identifier());
        if behind < u16::from(self.requests.get()) {
            SaQueryMatch::Answered
        } else {
            SaQueryMatch::Another
        }
    }

    /// Advance the procedure to `now`.
    pub fn step(&mut self, now: Instant, numbers: &SaQueryNumbers) -> SaQueryStep {
        if now >= self.timeout {
            return SaQueryStep::Unanswered;
        }
        if now < self.next {
            return SaQueryStep::Wait;
        }
        if self.requests >= numbers.requests {
            return SaQueryStep::Unanswered;
        }
        self.next = self.next.saturating_add(numbers.retry).min(self.timeout);
        self.transaction = self
            .transaction
            .with_identifier(self.transaction.identifier().wrapping_add(1));
        self.requests = self.requests.saturating_add(1);
        SaQueryStep::Request(self.transaction)
    }
}

#[cfg(test)]
mod tests;
