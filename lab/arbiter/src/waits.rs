//! What a waiting request waits for, in the words of whoever waits: who holds what it asks for, and for which command.

use std::time::Duration;

use oer_lab_records::{
    claims::{AIR, Claim, STAND, conflict},
    readiness::Readiness,
    status::format_duration,
};

use crate::{maintenance, queue, readiness, scheduler::Scheduler};

/// One thing that a request waits for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Wait {
    /// What it is. Two with the same words are one, however long it has lasted.
    pub what: String,
    /// How long it has lasted, and how long such work has taken before.
    lasts: Option<(Duration, Duration)>,
}

impl std::fmt::Display for Wait {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.what)?;
        match self.lasts {
            Some((so_far, usual)) => write!(
                formatter,
                ", {} of about {}",
                format_duration(so_far),
                format_duration(usual)
            ),
            None => Ok(()),
        }
    }
}

impl Scheduler {
    /// What the waiting ticket `id` waits for; a board is said as `name` has its resource. Nothing where `id` does not
    /// wait, or only until the queue is looked at next.
    pub fn waits_for(&self, id: u64, name: &dyn Fn(&str) -> String) -> Vec<Wait> {
        let state = self.state();
        let Some(ticket) = state.queue.iter().find(|ticket| ticket.id == id) else {
            return Vec::new();
        };
        let named = |resource: &str| match resource {
            AIR => "the air".to_owned(),
            STAND => "the whole stand".to_owned(),
            other => name(other),
        };
        // What of `ticket` another one's claims take.
        let taken = |by: &[Claim]| {
            let of = ticket
                .claims
                .iter()
                .filter(|claim| conflict(std::slice::from_ref(claim), by));
            of.map(|claim| named(&claim.resource))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let plain = |what| Wait { what, lasts: None };
        let mut waits = Vec::new();
        for holder in &state.holders {
            let by = &holder.ticket;
            if conflict(&by.claims, &ticket.claims) {
                waits.push(Wait {
                    what: format!("{} uses {} for `{}`", by.owner, taken(&by.claims), by.work),
                    lasts: Some((holder.held, by.estimate)),
                });
            }
        }
        for before in queue::ahead(state, ticket) {
            waits.push(plain(format!(
                "{} is served first, for `{}`",
                before.owner, before.work
            )));
        }
        waits.extend(
            maintenance::refusal(&state.maintenance, &ticket.owner, &ticket.claims).map(plain),
        );
        for resource in readiness::held(&ticket.claims, self.stand()) {
            if let Some(Readiness::Recovering { .. }) = state.readiness.get(resource) {
                waits.push(plain(format!(
                    "the laboratory brings {} back after its last use",
                    named(resource)
                )));
            }
        }
        waits.extend(self.blocked_by(id).into_iter().map(|blocked| {
            plain(format!(
                "{blocked} is out of service until `cargo stand devices release`"
            ))
        }));
        waits
    }
}
