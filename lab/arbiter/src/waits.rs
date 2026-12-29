//! What a waiting request waits for, in the words of whoever waits: who holds what it asks for, and for which command.

use oer_lab_records::{
    claims::{AIR, STAND},
    readiness::Readiness,
    waiting::{Lasts, Wait, Waiting},
};

use crate::{maintenance, queue, readiness, scheduler::Scheduler};

impl Scheduler {
    /// What the waiting ticket `id` waits for; a board is said as `name` has its resource. `None` where `id` does not
    /// wait; nothing in it where it waits only until the queue is looked at next.
    pub fn waits_for(&self, id: u64, name: &dyn Fn(&str) -> String) -> Option<Waiting> {
        let state = self.state();
        let ticket = state.queue.iter().find(|ticket| ticket.id == id)?;
        let named = |resource: &str| match resource {
            AIR => "the air".to_owned(),
            STAND => "the whole stand".to_owned(),
            other => name(other),
        };
        let plain = |what| Wait { what, lasts: None };
        let mut waits = Vec::new();
        for holder in &state.holders {
            let taken = queue::in_the_way(state, holder, ticket);
            if taken.is_empty() {
                continue;
            }
            let taken = taken.iter().map(|claim| named(&claim.resource));
            let by = &holder.ticket;
            waits.push(Wait {
                what: format!(
                    "{} uses {} for `{}`",
                    by.owner,
                    taken.collect::<Vec<_>>().join(", "),
                    by.work
                ),
                lasts: Some(Lasts {
                    so_far: holder.held,
                    usual: by.estimate,
                }),
            });
        }
        let ahead = queue::ahead(state, ticket);
        for before in &ahead {
            waits.push(plain(format!(
                "{} is served first, for `{}`",
                before.owner, before.work
            )));
        }
        let asked = (ticket.claims.as_slice(), ticket.one_of.as_slice());
        let refused = maintenance::refuses_every(&state.maintenance, &ticket.owner, asked);
        waits.extend(refused.map(plain));
        for resource in
            readiness::held(&[&ticket.claims[..], &ticket.one_of].concat(), self.stand())
        {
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
        Some(Waiting {
            waits,
            ahead: ahead.len(),
        })
    }
}
