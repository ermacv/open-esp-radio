//! The stand's report (`oer_lab_records::status::Status`) as the
//! scheduler and this directory's records hold it.

use std::time::{Duration, SystemTime};

use oer_lab_records::status::{
    BalanceStatus, DeviceStatus, HolderStatus, QueuedStatus, Status, describe_claims,
};

use crate::journal::{device_label, latest};
use crate::scheduler::Scheduler;
use crate::{Arbiter, balance, queue};

/// The time a preempted holder needs to stop, for expected starts.
const STOP_GRACE: Duration = Duration::from_secs(60);

const RECENT_LEASES: usize = 5;

impl Arbiter {
    /// The stand as `scheduler` last settled it, at `now`, with this directory's records and
    /// the boards `attached` now, each by its port and MAC.
    pub fn status(
        &self,
        scheduler: &Scheduler,
        attached: &[(String, String)],
        now: SystemTime,
    ) -> crate::Result<Status> {
        let state = scheduler.state().clone();
        let mut starts = queue::expected_starts(&state, STOP_GRACE);
        let order = |id: u64| state.queue.iter().find(|ticket| ticket.id == id);
        starts.sort_by(|a, b| match (order(a.ticket), order(b.ticket)) {
            (Some(a), Some(b)) if balance::before(&state, a, b) => std::cmp::Ordering::Less,
            _ => std::cmp::Ordering::Greater,
        });
        let queue = starts
            .iter()
            .filter_map(|start| {
                let ticket = order(start.ticket)?;
                Some(QueuedStatus {
                    id: ticket.id,
                    owner: ticket.owner.clone(),
                    work: ticket.work.clone(),
                    pid: ticket.process.pid,
                    waiting: now
                        .duration_since(ticket.enqueued)
                        .unwrap_or(Duration::ZERO),
                    estimate: ticket.estimate,
                    balance: balance::of(&state.balances, &ticket.owner),
                    ahead: start.ahead,
                    expected_start: start.wait,
                    claims: match ticket.one_of.as_slice() {
                        [] => describe_claims(&ticket.claims),
                        one_of => format!(
                            "{} and one of {}",
                            describe_claims(&ticket.claims),
                            describe_claims(one_of)
                        )
                        .trim_start_matches(" and ")
                        .to_owned(),
                    },
                    blocked_by: scheduler.blocked_by(ticket.id),
                })
            })
            .collect();
        let events = self.journal().events()?;
        let (flashes, startup_artifacts) = latest(&events);
        let stand = self.stand()?;
        let mut macs: Vec<Option<String>> = stand
            .boards
            .iter()
            .filter_map(|board| board.device_id().ok().map(|mac| Some(mac.to_string())))
            .chain(attached.iter().map(|(_, mac)| Some(mac.clone())))
            .chain(flashes.iter().map(|flash| flash.device.clone()))
            .collect();
        let mut seen = Vec::new();
        macs.retain(|mac| {
            let new = !seen.contains(mac);
            seen.push(mac.clone());
            new
        });
        let maintenance = state.maintenance.clone();
        let devices = macs
            .into_iter()
            .map(|mac| {
                let port = attached
                    .iter()
                    .find(|(_, attached)| mac.as_deref() == Some(attached.as_str()))
                    .map(|(port, _)| port.clone());
                DeviceStatus {
                    label: device_label(mac.as_deref(), Some(&stand)),
                    health: mac.as_deref().map(|mac| {
                        crate::health::of(
                            mac,
                            port.is_some(),
                            state.readiness.get(&format!("board:{mac}")),
                            &maintenance,
                            &events,
                            now,
                        )
                    }),
                    port,
                    firmware: flashes
                        .iter()
                        .find(|flash| flash.device == mac)
                        .map(|flash| (*flash).clone()),
                    mac,
                }
            })
            .collect();
        let history = self.history()?;
        let mut balances = state
            .balances
            .iter()
            .map(|(owner, balance)| BalanceStatus {
                owner: owner.clone(),
                balance: balance.standing,
                holding: state.holders.iter().any(|h| &h.ticket.owner == owner),
                waiting: state.queue.iter().any(|t| &t.owner == owner),
                last_active: balance.last_active,
            })
            .collect::<Vec<_>>();
        balances.sort_by_key(|balance| std::cmp::Reverse(balance.balance));
        Ok(Status {
            resources: scheduler.resources(),
            maintenance,
            balances,
            holders: state
                .holders
                .into_iter()
                .map(|holder| HolderStatus {
                    id: holder.ticket.id,
                    work: holder.ticket.work,
                    pid: holder.ticket.process.pid,
                    elapsed: holder.held,
                    estimate: holder.ticket.estimate,
                    balance: balance::of(&state.balances, &holder.ticket.owner),
                    owner: holder.ticket.owner,
                    claims: describe_claims(&holder.ticket.claims),
                    run: holder.ticket.run,
                })
                .collect(),
            queue,
            devices,
            startup_artifacts: startup_artifacts.into_iter().cloned().collect(),
            recent: history.iter().rev().take(RECENT_LEASES).cloned().collect(),
        })
    }
}
