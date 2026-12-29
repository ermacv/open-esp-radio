//! Grant order and waiting-time estimates over conflicting claims.
//!
//! Requests that conflict are served by their owners' balances
//! ([`crate::balance`]), the earlier request on a tie: a ticket is granted
//! once no holder and no waiting ticket served before it conflicts with it.
//! Tickets that claim disjoint resources proceed in parallel.

use std::time::Duration;

use oer_lab_records::{
    claims::{Claim, conflict, normalize},
    readiness::Readiness,
    standing::Standing,
};

use crate::{
    balance, maintenance,
    state::{Holder, State, Ticket},
};

/// What `ticket` may be granted: its claims, with one of its choices each where it has any.
pub(crate) fn options(ticket: &Ticket) -> Vec<Vec<Claim>> {
    if ticket.one_of.is_empty() {
        return vec![ticket.claims.clone()];
    }
    let with = |choice: &Claim| {
        let claims = ticket.claims.iter().chain([choice]);
        normalize(&claims.cloned().collect::<Vec<_>>())
    };
    ticket.one_of.iter().map(with).collect()
}

/// All that `ticket` asks for, its choices among it.
fn wanted(ticket: &Ticket) -> Vec<Claim> {
    ticket
        .claims
        .iter()
        .chain(&ticket.one_of)
        .cloned()
        .collect()
}

/// The choices of `ticket` that it could be given now: nobody holds them, they are ready, and no maintenance keeps
/// them from its owner.
fn free<'a>(state: &State, ticket: &'a Ticket) -> Vec<&'a Claim> {
    let ready = |claim: &Claim| {
        matches!(
            state.readiness.get(&claim.resource),
            None | Some(Readiness::Ready { .. })
        )
    };
    let is_free = |claim: &&Claim| {
        let claim = std::slice::from_ref(*claim);
        claim.iter().all(ready)
            && maintenance::refusal(&state.maintenance, &ticket.owner, claim).is_none()
            && !state
                .holders
                .iter()
                .any(|holder| conflict(&holder.ticket.claims, claim))
    };
    ticket.one_of.iter().filter(is_free).collect()
}

/// What `holder` has of what `ticket` waits for; of its choices only where none is free.
pub(crate) fn in_the_way<'a>(state: &State, holder: &Holder, ticket: &'a Ticket) -> Vec<&'a Claim> {
    let choices = match free(state, ticket).is_empty() {
        true => ticket.one_of.as_slice(),
        false => &[],
    };
    ticket
        .claims
        .iter()
        .chain(choices)
        .filter(|claim| conflict(std::slice::from_ref(claim), &holder.ticket.claims))
        .collect()
}

/// Whether the waiting `earlier`, served first, keeps `claims` from a later one: by its own claims, and by the last of
/// its choices that is free, so that it is left with one when the rest of its claims comes.
fn keeps(state: &State, earlier: &Ticket, claims: &[Claim]) -> bool {
    let free = free(state, earlier);
    conflict(&earlier.claims, claims)
        || (!free.is_empty()
            && free
                .iter()
                .all(|choice| conflict(std::slice::from_ref(choice), claims)))
}

/// Whether `earlier`, served first, keeps all that `ticket` may be granted from it.
pub(crate) fn keeps_all(state: &State, earlier: &Ticket, ticket: &Ticket) -> bool {
    options(ticket)
        .iter()
        .all(|claims| keeps(state, earlier, claims))
}

/// The waiting tickets served before `ticket` that ask for something it asks for, in
/// service order.
pub(crate) fn ahead<'a>(state: &'a State, ticket: &Ticket) -> Vec<&'a Ticket> {
    let mut ahead = state
        .queue
        .iter()
        .filter(|other| {
            other.id != ticket.id
                && balance::before(state, other, ticket)
                && conflict(&wanted(other), &wanted(ticket))
        })
        .collect::<Vec<_>>();
    ahead.sort_by(|a, b| {
        if balance::before(state, a, b) {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Greater
        }
    });
    ahead
}

/// Whether the queue lets `ticket` be granted `claims`, one of its [`options`], now.
pub(crate) fn lets(state: &State, ticket: &Ticket, claims: &[Claim]) -> bool {
    !state
        .holders
        .iter()
        .any(|holder| conflict(&holder.ticket.claims, claims))
        && !state.queue.iter().any(|other| {
            other.id != ticket.id
                && balance::before(state, other, ticket)
                && keeps(state, other, claims)
        })
}

/// Whether the ticket `id` can be granted now.
pub(crate) fn grantable(state: &State, id: u64) -> bool {
    let ticket = state.queue.iter().find(|ticket| ticket.id == id);
    ticket.is_some_and(|ticket| {
        options(ticket)
            .iter()
            .any(|claims| lets(state, ticket, claims))
    })
}

/// The owner and balance of the waiting ticket that holder `id` blocks and
/// whose owner's balance exceeds the holder's, when that holder has held for
/// at least `slice`: divisible work then yields at its next boundary.
pub(crate) fn outranked_by(state: &State, id: u64, slice: Duration) -> Option<(String, Standing)> {
    let holder = state.holders.iter().find(|holder| holder.ticket.id == id)?;
    if holder.held < slice {
        return None;
    }
    let own = balance::of(&state.balances, &holder.ticket.owner);
    state
        .queue
        .iter()
        .filter(|ticket| {
            ticket.owner != holder.ticket.owner && !in_the_way(state, holder, ticket).is_empty()
        })
        .map(|ticket| {
            (
                ticket.owner.clone(),
                balance::of(&state.balances, &ticket.owner),
            )
        })
        .filter(|(_, balance)| *balance > own)
        .max_by_key(|(_, balance)| *balance)
}

/// When a waiting ticket is expected to start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Expected {
    pub(crate) ticket: u64,
    /// The conflicting tickets served before it.
    pub(crate) ahead: usize,
    /// The wait until its start.
    pub(crate) wait: Duration,
}

/// The conflicting tickets served earlier and the expected wait of
/// every queued ticket. A ticket starts once its conflicting holders end and
/// every conflicting ticket served before it has started and ended, so the
/// wait of a ticket behind one that itself waits includes that wait. A
/// holder that a waiting maintenance ticket conflicts with is preempted and
/// ends within `grace`.
pub(crate) fn expected_starts(state: &State, grace: Duration) -> Vec<Expected> {
    let until_free = |claims: &[Claim]| {
        state
            .holders
            .iter()
            .filter(|holder| conflict(&holder.ticket.claims, claims))
            .map(|holder| {
                let end = holder.ticket.estimate.saturating_sub(holder.held);
                // A waiting maintenance ticket preempts the holder.
                let preempted = state.queue.iter().any(|waiting| {
                    waiting.priority == crate::state::Priority::Maintenance
                        && conflict(&waiting.claims, &holder.ticket.claims)
                });
                if preempted { end.min(grace) } else { end }
            })
            .max()
            .unwrap_or(Duration::ZERO)
    };
    // Of several choices the one that is free first.
    let remaining = |ticket: &Ticket| {
        let each = options(ticket).into_iter();
        each.map(|claims| until_free(&claims))
            .min()
            .unwrap_or(Duration::ZERO)
    };
    // Service order puts every ticket after those served before it, so each
    // start is known when a later ticket needs it.
    let mut order = state.queue.iter().collect::<Vec<_>>();
    order.sort_by(|a, b| {
        if balance::before(state, a, b) {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Greater
        }
    });
    let mut starts = std::collections::BTreeMap::<u64, Duration>::new();
    for ticket in order {
        let ahead = ahead(state, ticket);
        let start = ahead
            .iter()
            .map(|earlier| {
                starts
                    .get(&earlier.id)
                    .copied()
                    .unwrap_or(Duration::ZERO)
                    .saturating_add(earlier.estimate)
            })
            .chain([remaining(ticket)])
            .max()
            .unwrap_or(Duration::ZERO);
        starts.insert(ticket.id, start);
    }
    state
        .queue
        .iter()
        .map(|ticket| Expected {
            ticket: ticket.id,
            ahead: ahead(state, ticket).len(),
            wait: starts.get(&ticket.id).copied().unwrap_or(Duration::ZERO),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{balance::Balance, process::ProcessIdentity, state::Holder};
    use oer_lab_records::claims::{AIR, Claim};

    pub(crate) fn ticket(id: u64, estimate_secs: u64, claims: Vec<Claim>) -> Ticket {
        Ticket {
            id,
            owner: format!("owner-{id}"),
            work: format!("work-{id}"),
            estimate: Duration::from_secs(estimate_secs),
            process: ProcessIdentity {
                pid: 1,
                start_ticks: 1,
            },
            enqueued: std::time::UNIX_EPOCH,
            claims,
            one_of: Vec::new(),
            priority: Default::default(),
            run: None,
            scenarios: Vec::new(),
            unknown: Default::default(),
        }
    }

    /// Each ticket's expected start: its number, how many go before it and
    /// the seconds until then.
    fn starts(state: &State) -> Vec<(u64, usize, u64)> {
        expected_starts(state, Duration::from_secs(300))
            .into_iter()
            .map(|start| (start.ticket, start.ahead, start.wait.as_secs()))
            .collect()
    }

    fn board(name: &str) -> Vec<Claim> {
        vec![Claim::board(name), Claim::shared(AIR)]
    }

    /// A holder of `held` seconds.
    fn holder(ticket: Ticket, held: u64) -> Holder {
        let held = Duration::from_secs(held);
        Holder {
            ticket,
            token: "t".into(),
            granted: std::time::UNIX_EPOCH,
            held,
            charged: held,
            reason: None,
            preempted: None,
            unknown: Default::default(),
        }
    }

    fn waited(minutes: u64) -> Standing {
        let mut standing = Standing::ZERO;
        standing.credit(Duration::from_secs(60 * minutes));
        standing
    }

    fn balance(state: &mut State, owner: &str, standing: Standing) {
        state.balances.insert(
            owner.into(),
            Balance {
                standing,
                ..Balance::default()
            },
        );
    }

    #[test]
    fn disjoint_requests_proceed_while_conflicting_ones_wait() {
        let state = State {
            holders: vec![holder(ticket(1, 300, board("chip-a")), 100)],
            queue: vec![
                ticket(2, 60, board("chip-a")),
                ticket(3, 60, board("chip-b")),
                ticket(4, 60, vec![Claim::board("chip-b"), Claim::exclusive(AIR)]),
            ],
            ..State::default()
        };
        assert!(!grantable(&state, 2), "chip-a is held");
        assert!(grantable(&state, 3), "chip-b is free");
        assert!(!grantable(&state, 4), "exclusive air waits for the holder");
    }

    #[test]
    fn the_owner_with_the_higher_balance_is_served_first() {
        let mut state = State {
            queue: vec![
                ticket(1, 600, board("chip-a")),
                ticket(2, 60, board("chip-a")),
            ],
            ..State::default()
        };
        // Equal balances keep arrival order.
        assert!(grantable(&state, 1));
        assert!(!grantable(&state, 2));
        balance(&mut state, "owner-2", waited(5));
        assert!(!grantable(&state, 1));
        assert!(grantable(&state, 2));
    }

    #[test]
    fn a_holder_is_outranked_only_after_its_slice_by_a_higher_balance() {
        let mut state = State {
            holders: vec![holder(ticket(1, 300, board("chip-a")), 600)],
            queue: vec![ticket(2, 60, board("chip-a"))],
            ..State::default()
        };
        let mut used = Standing::ZERO;
        used.charge(Duration::from_secs(180));
        balance(&mut state, "owner-1", used);
        balance(&mut state, "owner-2", waited(4));
        let held = Duration::from_secs(600);
        assert_eq!(
            outranked_by(&state, 1, held + Duration::from_millis(1)),
            None
        );
        assert_eq!(
            outranked_by(&state, 1, held),
            Some((String::from("owner-2"), waited(4)))
        );
        used.charge(Duration::from_secs(120));
        balance(&mut state, "owner-2", used);
        assert_eq!(outranked_by(&state, 1, held), None);
    }

    #[test]
    fn expected_starts_count_only_conflicting_work_served_earlier() {
        let state = State {
            holders: vec![holder(ticket(9, 300, board("chip-a")), 100)],
            queue: vec![
                ticket(1, 600, board("chip-a")),
                ticket(2, 60, board("chip-b")),
                ticket(3, 60, board("chip-a")),
            ],
            ..State::default()
        };
        assert_eq!(starts(&state), [(1, 0, 200), (2, 0, 0), (3, 1, 800)]);
    }

    #[test]
    fn a_request_behind_a_waiting_one_starts_after_it() {
        // Ticket 1 waits for the board the holder keeps for 900 s more;
        // ticket 2 needs only the fixture software ticket 1 shares.
        let software = |mode: fn(&str) -> Claim| vec![mode("fixture-software:linux-net")];
        let mut first = board("chip-a");
        first.extend(software(|name| Claim::shared(name)));
        let state = State {
            holders: vec![holder(ticket(9, 1000, board("chip-a")), 100)],
            queue: vec![
                ticket(1, 60, first),
                ticket(2, 60, software(|name| Claim::exclusive(name))),
            ],
            ..State::default()
        };
        assert_eq!(starts(&state), [(1, 0, 900), (2, 1, 960)]);
    }

    #[test]
    fn maintenance_goes_first_and_waits_only_for_the_preemption_grace() {
        let mut maintenance = ticket(2, 60, board("chip-a"));
        maintenance.priority = crate::state::Priority::Maintenance;
        let mut state = State {
            holders: vec![holder(ticket(9, 3000, board("chip-a")), 100)],
            queue: vec![ticket(1, 60, board("chip-a")), maintenance],
            ..State::default()
        };
        balance(&mut state, "owner-1", waited(30));
        assert_eq!(starts(&state), [(1, 1, 360), (2, 0, 300)]);
        state.holders.clear();
        assert!(grantable(&state, 2), "maintenance outranks any balance");
        assert!(!grantable(&state, 1));
    }
}
