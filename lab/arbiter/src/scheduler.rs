//! The service's decisions over the queue: which waiting request is granted,
//! what the end of a lease leaves to recover, and what a restart finds.
//!
//! A request is granted when the queue serves it (no conflicting holder, no
//! conflicting request served before it) and every stateful resource it
//! holds is ready. A request that uses the air also needs what every other
//! stateful resource may put on the air known: a board or router the
//! service has not confirmed in an end state may still radiate. The scheduler runs no hardware and reads no clock: the
//! service passes the time ([`Now`]), runs the recoveries it returns and reports each
//! driver's confirmation.

use std::{
    path::Path,
    time::{Duration, SystemTime},
};

use oer_host_os_files::FileSystem;
use oer_portable_time_values::Instant;

use oer_lab_records::{
    claims::{Claim, conflict, normalize},
    history::{GrantReason, LeaseOutcome, LeaseRecord, OwnerBalance},
    readiness::{OBSERVER, PHONE, Readiness},
    standing::Standing,
};

use crate::{
    Now, balance,
    process::ProcessIdentity,
    readiness::{self, Confirmation, Recovery},
    state::{Holder, Priority, STATE_SCHEMA, State, Ticket},
};

/// A request as the service queues it.
#[derive(Clone, Debug)]
pub struct Queued {
    pub owner: String,
    pub work: String,
    pub scenarios: Vec<String>,
    pub run: Option<String>,
    pub claims: Vec<Claim>,
    /// Boards of which one is taken beside the claims, whichever is free first; empty where nothing is left to choose.
    pub one_of: Vec<Claim>,
    pub priority: Priority,
    /// The expected duration, for waiting-time estimates only.
    pub estimate: Duration,
    /// The client that asked, for the status report.
    pub client: ProcessIdentity,
}

/// Why a held lease must end or yield.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Due {
    /// It reached the hard limit every lease has.
    HardLimit,
    /// Divisible work yields at its next boundary to `waiter`.
    Yield { waiter: String, balance: Standing },
}

/// A lease the scheduler just granted.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Granted {
    pub lease: u64,
    pub token: String,
    /// The owner's balance at the grant.
    pub balance: Standing,
    /// Each stateful resource the lease holds, with its generation.
    pub resources: Vec<(String, u64)>,
}

/// A lease that ended: its history record and the recoveries it leaves.
#[derive(Clone, Debug)]
pub struct Ended {
    pub record: LeaseRecord,
    pub recoveries: Vec<Recovery>,
}

/// What a restart found: the leases it ended and the recoveries to run.
#[derive(Clone, Debug, Default)]
pub struct Resumed {
    pub abandoned: Vec<LeaseRecord>,
    pub recoveries: Vec<Recovery>,
}

/// The queue state and the stand's stateful resources.
#[derive(Debug)]
pub struct Scheduler {
    state: State,
    /// The stand's stateful resources: its boards and the router.
    stand: Vec<String>,
    /// When the state was last settled, on the clock that measures; the
    /// state's own `settled` is the same moment's name.
    settled: Instant,
}

impl Scheduler {
    /// Resume from the persisted `state` of a service that stopped, at
    /// `now`. The waiting requests left with their clients; every lease
    /// still held ends as abandoned. Its resources, those whose recovery did
    /// not finish, those never confirmed, and the ready ones too are
    /// recovered before they are granted again: a ready board's end state
    /// held only while the stopped service kept its port open.
    ///
    /// What the state has of a resource that `stand` does not name goes: a service of another
    /// tree, which knows it, meets it as one never seen, and never in a state that this one gave
    /// it without a driver. An unavailable resource waits for a person, but the phone, which
    /// goes away and comes back with its owner, and the observer, a router that is switched off and on: their
    /// recovery is asked again.
    ///
    /// The time since
    /// the stopped service last settled is the wall clock's, the one clock
    /// both services read.
    pub(crate) fn resume(mut state: State, stand: Vec<String>, now: Now) -> (Self, Resumed) {
        state.queue.clear();
        state
            .readiness
            .retain(|resource, _| stand.contains(resource));
        let mut recoveries = Vec::new();
        for (resource, readiness) in &mut state.readiness {
            let lease = match readiness {
                Readiness::Recovering { lease, .. } => *lease,
                Readiness::Ready { .. } => None,
                Readiness::Unavailable { .. } if resource == PHONE || resource == OBSERVER => None,
                Readiness::InUse { .. } | Readiness::Unavailable { .. } => continue,
            };
            let generation = readiness.generation() + 1;
            *readiness = Readiness::Recovering { lease, generation };
            recoveries.push(Recovery {
                resource: resource.clone(),
                generation,
            });
        }
        let between = state
            .settled
            .and_then(|settled| now.wall.duration_since(settled).ok())
            .unwrap_or(Duration::ZERO);
        balance::settle(&mut state, between, now.wall);
        let mut scheduler = Self {
            state,
            stand: Vec::new(),
            settled: now.run,
        };
        let leases = scheduler
            .state
            .holders
            .iter()
            .map(|holder| holder.ticket.id)
            .collect::<Vec<_>>();
        let mut abandoned = Vec::new();
        for lease in leases {
            if let Some(ended) = scheduler.end(lease, LeaseOutcome::Abandoned, now) {
                abandoned.push(ended.record);
                recoveries.extend(ended.recoveries);
            }
        }
        recoveries.extend(scheduler.set_stand(stand));
        (
            scheduler,
            Resumed {
                abandoned,
                recoveries,
            },
        )
    }

    /// Resume from the state persisted at `path` of `fs`, a new one when
    /// there is none (see [`Scheduler::resume`]).
    pub fn open(
        fs: &dyn FileSystem,
        path: &Path,
        stand: Vec<String>,
        now: Now,
    ) -> crate::Result<(Self, Resumed)> {
        let state = match fs.read(path) {
            Ok(bytes) => {
                // A save cut short (a kill, a full disk) leaves a part: the
                // state's only copy, so its start is refused and a person
                // decides.
                let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|error| {
                    format!(
                        "{} does not parse ({error}); it is the service's only state. While \
                         the earlier arbiter's directory is not yet imported, `cargo stand \
                         install` imports it again over this file; otherwise repair it, or \
                         remove it and the service starts with no holders, balances, \
                         maintenance or readiness",
                        path.display()
                    )
                })?;
                let schema = value.get("schema").cloned().unwrap_or_default();
                if schema.as_u64() != Some(u64::from(STATE_SCHEMA)) {
                    return Err(crate::state::unreadable(path, &schema).into());
                }
                serde_json::from_value(value)?
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => State::default(),
            Err(error) => return Err(error.into()),
        };
        Ok(Self::resume(state, stand, now))
    }

    /// Persist the state at `path` of `fs`, in a directory that exists,
    /// written plainly: a save cut short, by a kill or by a write refused
    /// midway (a full disk), leaves a part, which [`Scheduler::open`]
    /// refuses at the next start.
    pub fn save(&self, fs: &dyn FileSystem, path: &Path) -> crate::Result<()> {
        oer_host_os_files::write(
            fs,
            path,
            &serde_json::to_vec_pretty(&self.state)?,
            oer_host_os_files::NEW_FILE_MODE,
        )
        .map_err(|error| format!("write {}: {error}", path.display()))?;
        Ok(())
    }

    /// Take the stand's stateful resources as they are now: one never seen
    /// is recovered before its first grant.
    pub fn set_stand(&mut self, stand: Vec<String>) -> Vec<Recovery> {
        let mut recoveries = Vec::new();
        for resource in &stand {
            if !self.state.readiness.contains_key(resource) {
                self.state.readiness.insert(
                    resource.clone(),
                    Readiness::Recovering {
                        lease: None,
                        generation: 1,
                    },
                );
                recoveries.push(Recovery {
                    resource: resource.clone(),
                    generation: 1,
                });
            }
        }
        self.stand = stand;
        recoveries
    }

    /// Advance every balance and every held lease to `now`: what the queue's
    /// report tells is of its last settlement. A part of a millisecond is
    /// left for the next one.
    pub fn settle(&mut self, now: Now) {
        let run = now.run.saturating_duration_since(self.settled);
        let elapsed = Duration::from_millis(run.as_micros() / 1_000);
        self.settled = self.settled.saturating_add(run_time(elapsed));
        balance::settle(&mut self.state, elapsed, now.wall);
    }

    pub fn readiness(&self, resource: &str) -> Option<&Readiness> {
        self.state.readiness.get(resource)
    }

    pub(crate) fn state(&self) -> &State {
        &self.state
    }

    /// The boards, or the stand, owners took out of service.
    pub fn maintenance(&self) -> &[oer_lab_records::maintenance::Maintenance] {
        &self.state.maintenance
    }

    /// Take `entry.mac` (a board's MAC, or the stand) out of service for
    /// every owner but `entry.owner`, replacing an earlier entry for it.
    pub fn set_maintenance(&mut self, entry: oer_lab_records::maintenance::Maintenance) {
        self.state
            .maintenance
            .retain(|known| known.mac != entry.mac);
        self.state.maintenance.push(entry);
    }

    /// Return `mac` (or the stand) to service; false when it was in service.
    pub fn clear_maintenance(&mut self, mac: &str) -> bool {
        let before = self.state.maintenance.len();
        self.state.maintenance.retain(|entry| entry.mac != mac);
        self.state.maintenance.len() != before
    }

    /// Charge `old`'s balance to `new`, for an owner known under another
    /// name; the service renames the history.
    pub fn merge_owner(&mut self, old: &str, new: &str) {
        if let Some(balance) = self.state.balances.remove(old) {
            let merged = self.state.balances.entry(new.to_owned()).or_default();
            merged.standing = merged.standing.joined(balance.standing);
            merged.last_active = merged.last_active.max(balance.last_active);
        }
    }

    /// Drop `name`'s balance; false when it had none.
    pub fn forget_owner(&mut self, name: &str) -> bool {
        self.state.balances.remove(name).is_some()
    }

    /// Every stateful resource's readiness.
    pub fn resources(&self) -> Vec<(String, Readiness)> {
        self.state
            .readiness
            .iter()
            .map(|(resource, readiness)| (resource.clone(), readiness.clone()))
            .collect()
    }

    /// The owner, work and claims of held lease `lease`.
    pub fn holder(&self, lease: u64) -> Option<(&str, &str, &[Claim])> {
        self.state
            .holders
            .iter()
            .find(|holder| holder.ticket.id == lease)
            .map(|holder| {
                (
                    holder.ticket.owner.as_str(),
                    holder.ticket.work.as_str(),
                    holder.ticket.claims.as_slice(),
                )
            })
    }

    /// Queue `request` at `now` of the wall clock and return its ticket.
    pub fn enqueue(&mut self, request: Queued, now: SystemTime) -> u64 {
        let id = self.state.next_id;
        self.state.next_id += 1;
        self.state.queue.push(Ticket {
            id,
            owner: request.owner,
            work: request.work,
            estimate: request.estimate,
            process: request.client,
            enqueued: now,
            // Nothing at all is the whole stand; a choice alone is that choice.
            claims: match request.one_of.is_empty() {
                true => normalize(&request.claims),
                false if request.claims.is_empty() => Vec::new(),
                false => normalize(&request.claims),
            },
            one_of: request.one_of,
            priority: request.priority,
            run: request.run,
            scenarios: request.scenarios,
            unknown: Default::default(),
        });
        id
    }

    /// Take ticket `id` out of the queue; false when it is not waiting.
    pub fn leave(&mut self, id: u64) -> bool {
        let before = self.state.queue.len();
        self.state.queue.retain(|ticket| ticket.id != id);
        self.state.queue.len() != before
    }

    /// Grant, in service order, every waiting request that can be granted
    /// at `now`; `token` names each new lease for the commands that join
    /// it.
    pub fn grant(&mut self, now: Now, token: &mut dyn FnMut() -> String) -> Vec<Granted> {
        self.settle(now);
        let mut order = self.state.queue.iter().collect::<Vec<_>>();
        order.sort_by(|a, b| {
            if balance::before(&self.state, a, b) {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Greater
            }
        });
        let order = order
            .into_iter()
            .map(|ticket| ticket.id)
            .collect::<Vec<_>>();
        let mut granted = Vec::new();
        for id in order {
            // A request maintenance keeps waiting holds back no other one.
            let mut view = self.state.clone();
            view.queue.retain(|ticket| {
                let asked = (ticket.claims.as_slice(), ticket.one_of.as_slice());
                ticket.id == id
                    || crate::maintenance::refuses_every(&view.maintenance, &ticket.owner, asked)
                        .is_none()
            });
            let mut asked = self.state.queue.iter().enumerate();
            let Some((index, asks)) = asked.find(|(_, ticket)| ticket.id == id) else {
                continue;
            };
            let given = crate::queue::options(asks).into_iter().find(|claims| {
                crate::queue::lets(&view, asks, claims) && self.ready(&asks.owner, claims)
            });
            let Some(given) = given else {
                continue;
            };
            let mut ticket = self.state.queue.remove(index);
            // From here on nothing knows that there was a choice.
            ticket.claims = given;
            ticket.one_of.clear();
            let balance = balance::of(&self.state.balances, &ticket.owner);
            let over = self
                .state
                .queue
                .iter()
                .filter(|other| {
                    other.owner != ticket.owner && conflict(&other.claims, &ticket.claims)
                })
                .map(|other| OwnerBalance {
                    owner: other.owner.clone(),
                    balance: balance::of(&self.state.balances, &other.owner),
                })
                .collect();
            let mut resources = Vec::new();
            for resource in readiness::held(&ticket.claims, &self.stand) {
                let generation = self
                    .state
                    .readiness
                    .get(resource)
                    .map_or(0, Readiness::generation)
                    + 1;
                self.state.readiness.insert(
                    resource.to_owned(),
                    Readiness::InUse {
                        lease: id,
                        generation,
                    },
                );
                resources.push((resource.to_owned(), generation));
            }
            let token = token();
            self.state.holders.push(Holder {
                ticket,
                token: token.clone(),
                granted: now.wall,
                held: Duration::ZERO,
                charged: Duration::ZERO,
                reason: Some(GrantReason { balance, over }),
                preempted: None,
                unknown: Default::default(),
            });
            granted.push(Granted {
                lease: id,
                token,
                balance,
                resources,
            });
        }
        granted
    }

    /// The stand's stateful resources.
    pub(crate) fn stand(&self) -> &[String] {
        &self.stand
    }

    /// What keeps the waiting ticket `id` from any grant until someone
    /// returns it: each unavailable resource it claims, and with the air
    /// each one that may radiate unknown to the stand, with its reason.
    pub fn blocked_by(&self, id: u64) -> Vec<String> {
        let Some(ticket) = self.state.queue.iter().find(|ticket| ticket.id == id) else {
            return Vec::new();
        };
        let held = readiness::held(&ticket.claims, &self.stand);
        let air = readiness::uses_air(&ticket.claims);
        self.stand
            .iter()
            .filter_map(|resource| {
                let readiness = self.state.readiness.get(resource)?;
                let Readiness::Unavailable { reason, .. } = readiness else {
                    return None;
                };
                (held.contains(&resource.as_str()) || (air && !readiness.emission_known()))
                    .then(|| format!("{resource} ({reason})"))
            })
            .collect()
    }

    /// Whether every stateful resource that `claims` of `owner` hold is ready and, when
    /// they use the air, what every other stateful resource of the stand may
    /// put on the air is known.
    fn ready(&self, owner: &str, claims: &[Claim]) -> bool {
        if crate::maintenance::refusal(&self.state.maintenance, owner, claims).is_some() {
            return false;
        }
        let held = readiness::held(claims, &self.stand);
        let ready = held.iter().all(|resource| {
            matches!(
                self.state.readiness.get(*resource),
                Some(Readiness::Ready { .. })
            )
        });
        let air_known = !readiness::uses_air(claims)
            || self
                .stand
                .iter()
                .filter(|resource| !held.contains(&resource.as_str()))
                .all(|resource| {
                    self.state
                        .readiness
                        .get(resource)
                        .is_some_and(Readiness::emission_known)
                });
        ready && air_known
    }

    /// End lease `lease` at `now` with `outcome`: its resources start
    /// their recovery, and none is granted again before its driver confirms
    /// an end state. `None` when no such lease is held.
    pub fn end(&mut self, lease: u64, outcome: LeaseOutcome, now: Now) -> Option<Ended> {
        self.settle(now);
        let index = self
            .state
            .holders
            .iter()
            .position(|holder| holder.ticket.id == lease)?;
        let holder = self.state.holders.remove(index);
        let mut recoveries = Vec::new();
        for (resource, readiness) in &mut self.state.readiness {
            if let Readiness::InUse {
                lease: holding,
                generation,
            } = readiness
                && *holding == lease
            {
                let generation = *generation + 1;
                *readiness = Readiness::Recovering {
                    lease: Some(lease),
                    generation,
                };
                recoveries.push(Recovery {
                    resource: resource.clone(),
                    generation,
                });
            }
        }
        let record = LeaseRecord {
            id: lease,
            balance_after: balance::of(&self.state.balances, &holder.ticket.owner),
            charged: holder.charged,
            owner: holder.ticket.owner,
            work: holder.ticket.work,
            granted: holder.granted,
            released: now.wall,
            outcome: if holder.preempted.is_some() {
                LeaseOutcome::PreemptedOnRequest
            } else {
                outcome
            },
            reason: holder.reason,
            preempted: holder.preempted,
            scenarios: holder.ticket.scenarios,
            run: holder.ticket.run,
            unknown: Default::default(),
        };
        Some(Ended { record, recoveries })
    }

    /// What held leases are due at `now`: a lease held for `limit` ends,
    /// and divisible work held for `slice` yields to a conflicting waiter
    /// whose owner's balance is higher.
    pub fn due(&mut self, now: Now, slice: Duration, limit: Duration) -> Vec<(u64, Due)> {
        self.settle(now);
        self.state
            .holders
            .iter()
            .filter_map(|holder| {
                let id = holder.ticket.id;
                if holder.held >= limit {
                    return Some((id, Due::HardLimit));
                }
                crate::queue::outranked_by(&self.state, id, slice)
                    .map(|(waiter, balance)| (id, Due::Yield { waiter, balance }))
            })
            .collect()
    }

    /// Mark held lease `lease` preempted by `by` for `reason` at `now`:
    /// it is charged no longer. A repeated preemption keeps the first.
    pub fn preempt(&mut self, lease: u64, by: &str, reason: &str, now: Now) -> crate::Result<()> {
        if reason.trim().is_empty() {
            return Err("a preemption needs a reason".into());
        }
        self.settle(now);
        let Some(holder) = self
            .state
            .holders
            .iter_mut()
            .find(|holder| holder.ticket.id == lease)
        else {
            return Err(
                if self.state.queue.iter().any(|ticket| ticket.id == lease) {
                    format!("lease #{lease} is waiting, not held; nothing to preempt")
                } else {
                    format!("no lease #{lease} is held")
                }
                .into(),
            );
        };
        holder
            .preempted
            .get_or_insert_with(|| oer_lab_records::preempt::Preemption {
                by: by.to_owned(),
                reason: reason.to_owned(),
                at: now.wall,
                unknown: oer_lab_records::unknown::Unknown::default(),
            });
        Ok(())
    }

    /// The held leases a waiting maintenance request conflicts with and
    /// that are not preempted yet, each with that request's ticket.
    pub fn maintenance_conflicts(&self) -> Vec<(u64, u64)> {
        self.state
            .holders
            .iter()
            .filter(|holder| holder.preempted.is_none())
            .filter_map(|holder| {
                self.state
                    .queue
                    .iter()
                    .find(|ticket| {
                        ticket.priority == Priority::Maintenance
                            && conflict(&ticket.claims, &holder.ticket.claims)
                    })
                    .map(|ticket| (holder.ticket.id, ticket.id))
            })
            .collect()
    }

    /// Apply a driver's confirmation of `recovery`. A confirmation of an
    /// older generation changes nothing and returns false.
    pub fn confirm(&mut self, recovery: &Recovery, confirmation: Confirmation) -> bool {
        let Some(readiness) = self.state.readiness.get_mut(&recovery.resource) else {
            return false;
        };
        if !matches!(readiness, Readiness::Recovering { generation, .. } if *generation == recovery.generation)
        {
            return false;
        }
        *readiness = match confirmation {
            Confirmation::Ready => Readiness::Ready {
                generation: recovery.generation,
            },
            Confirmation::Unavailable { reason, emission } => Readiness::Unavailable {
                reason,
                emission,
                generation: recovery.generation,
            },
        };
        true
    }

    /// A person returns `resource`: recover it again. `None` when it is not
    /// unavailable.
    pub fn release(&mut self, resource: &str) -> Option<Recovery> {
        let readiness = self.state.readiness.get_mut(resource)?;
        let Readiness::Unavailable { generation, .. } = readiness else {
            return None;
        };
        let generation = *generation + 1;
        *readiness = Readiness::Recovering {
            lease: None,
            generation,
        };
        Some(Recovery {
            resource: resource.to_owned(),
            generation,
        })
    }
}

/// `span` on the clock that measures.
fn run_time(span: Duration) -> oer_portable_time_values::Duration {
    oer_portable_time_values::Duration::from_micros(
        u64::try_from(span.as_micros()).unwrap_or(u64::MAX),
    )
}

#[cfg(test)]
mod tests;
