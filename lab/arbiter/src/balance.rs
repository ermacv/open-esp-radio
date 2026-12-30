//! Owner balances: who has waited more than they used.
//!
//! Every owner has a balance. Each lease it holds charges it the time held;
//! while a request of it waits because of another owner, behind that
//! owner's lease or a request of that owner served before it, it is credited
//! the time waited, once however many requests it has queued. Waiting behind
//! its own lease earns nothing, so an owner that queues more work behind its
//! running lease is still charged for it. Balances decay with a two-hour
//! half-life and are clamped to an hour either way, so old debt fades. Every
//! settlement subtracts the mean over the owners active in the last day, so
//! the sum stays near zero without a jump at each grant.
//! The grantable request whose owner has the highest balance is served
//! first, the earlier one on a tie; divisible work of an owner with a lower
//! balance than a waiter it blocks yields after a minimum slice.

use std::{
    collections::BTreeMap,
    time::{Duration, SystemTime},
};

use serde::{Deserialize, Serialize};

use crate::state::State;
use oer_lab_records::{moments, standing::Standing};

/// Balances halve over this time.
pub const HALF_LIFE: Duration = Duration::from_secs(2 * 3600);
/// Balances stay within this much either way.
pub const CAP: Duration = Duration::from_secs(3600);
/// Owners active within this window share the normalization.
pub const ACTIVE_WINDOW: Duration = Duration::from_secs(24 * 3600);
/// Divisible work runs at least this long before it yields to a waiter.
pub const MIN_SLICE: Duration = Duration::from_secs(10 * 60);
/// No lease runs longer than this; its holder is then terminated. The longest scenario, `station-by-night`, holds its
/// board for an hour and a half: a clock of 32 bits of microseconds comes round in 72 minutes.
pub const HARD_LIMIT: Duration = Duration::from_secs(2 * 3600);

/// One owner's standing.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Balance {
    #[serde(rename = "balance_ms")]
    pub standing: Standing,
    #[serde(rename = "last_active_unix_ms", with = "moments::millis")]
    pub last_active: SystemTime,
    #[serde(flatten)]
    pub unknown: oer_lab_records::unknown::Unknown,
}

impl Default for Balance {
    /// An owner that never waited nor held.
    fn default() -> Self {
        Self {
            standing: Standing::ZERO,
            last_active: SystemTime::UNIX_EPOCH,
            unknown: oer_lab_records::unknown::Unknown::default(),
        }
    }
}

/// The owners with a request that waits because of another owner: a
/// conflicting lease of another owner, or a conflicting request of another
/// owner served before it that itself waits. A request ahead that could be
/// granted now is served within a poll and credits nobody behind it, so the
/// credit cannot reorder the queue.
fn waiting_on_others(state: &State) -> std::collections::BTreeSet<String> {
    state
        .queue
        .iter()
        .filter(|ticket| {
            state.holders.iter().any(|holder| {
                holder.ticket.owner != ticket.owner
                    && !crate::queue::in_the_way(state, holder, ticket).is_empty()
            }) || state.queue.iter().any(|other| {
                other.owner != ticket.owner
                    && before(state, other, ticket)
                    && crate::queue::keeps_all(state, other, ticket)
                    && !crate::queue::grantable(state, other.id)
            })
        })
        .map(|ticket| ticket.owner.clone())
        .collect()
}

/// Advance every balance and every held lease by `elapsed`, up to `now`:
/// decay, then credit owners waiting on others and charge holders, then
/// subtract the mean and clamp.
pub(crate) fn settle(state: &mut State, elapsed: Duration, now: SystemTime) {
    state.settled = Some(now);
    if elapsed.is_zero() {
        return;
    }
    // Who waited is decided by the order the interval began with.
    let waiting = waiting_on_others(state);
    for balance in state.balances.values_mut() {
        balance.standing.decay(elapsed, HALF_LIFE);
    }
    for owner in waiting {
        let balance = state.balances.entry(owner).or_default();
        balance.standing.credit(elapsed);
        balance.last_active = now;
    }
    for holder in &mut state.holders {
        holder.held = holder.held.saturating_add(elapsed);
        // A preempted lease is charged only up to its preemption.
        if holder.preempted.is_some() {
            continue;
        }
        holder.charged = holder.charged.saturating_add(elapsed);
        let balance = state
            .balances
            .entry(holder.ticket.owner.clone())
            .or_default();
        balance.standing.charge(elapsed);
        balance.last_active = now;
    }
    normalize(state, now);
    for balance in state.balances.values_mut() {
        balance.standing.hold_to(CAP);
    }
}

/// Subtract the mean balance of the owners active within the window, and
/// forget the others. The window reaches over runs of the service, so the
/// wall clock measures it.
fn normalize(state: &mut State, now: SystemTime) {
    state.balances.retain(|_, balance| {
        now.duration_since(balance.last_active)
            .is_ok_and(|idle| idle <= ACTIVE_WINDOW)
            || now < balance.last_active
    });
    Standing::centre(
        state
            .balances
            .values_mut()
            .map(|balance| &mut balance.standing),
    );
}

/// The balance of `owner`; zero for an owner without one.
pub(crate) fn of(balances: &BTreeMap<String, Balance>, owner: &str) -> Standing {
    balances
        .get(owner)
        .map_or(Standing::ZERO, |balance| balance.standing)
}

/// Whether ticket `a` is served before ticket `b`: maintenance before
/// ordinary requests, then the higher balance, then the earlier arrival.
pub(crate) fn before(state: &State, a: &crate::state::Ticket, b: &crate::state::Ticket) -> bool {
    use crate::state::Priority;
    match (a.priority, b.priority) {
        (Priority::Maintenance, Priority::Ordinary) => return true,
        (Priority::Ordinary, Priority::Maintenance) => return false,
        (Priority::Maintenance, Priority::Maintenance) => return a.id < b.id,
        (Priority::Ordinary, Priority::Ordinary) => {}
    }
    let (balance_a, balance_b) = (of(&state.balances, &a.owner), of(&state.balances, &b.owner));
    balance_a > balance_b || (balance_a == balance_b && a.id < b.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owners_idle_for_a_day_leave_the_normalization() {
        let mut state = State::default();
        let start = SystemTime::UNIX_EPOCH + ACTIVE_WINDOW;
        let mut standing = Standing::ZERO;
        standing.credit(Duration::from_secs(300));
        for (owner, idle) in [("old", 1), ("new", 0)] {
            state.balances.insert(
                owner.into(),
                Balance {
                    standing,
                    last_active: start - Duration::from_millis(idle),
                    ..Balance::default()
                },
            );
        }
        normalize(&mut state, start + ACTIVE_WINDOW);
        assert!(!state.balances.contains_key("old"));
        assert!(state.balances.contains_key("new"));
        assert_eq!(of(&state.balances, "new"), Standing::ZERO);
    }
}
