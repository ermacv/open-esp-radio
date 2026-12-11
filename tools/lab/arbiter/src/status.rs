//! The stand's report (`oer_tools_lab_records::status::Status`) as the
//! scheduler and this directory's records hold it.

use std::time::Duration;

use oer_tools_lab_records::status::{
    BalanceStatus, DeviceStatus, HolderStatus, QueuedStatus, Status, describe_claims,
};

use crate::journal::{device_label, latest};
use crate::scheduler::Scheduler;
use crate::{Arbiter, balance, queue};

/// The time a preempted holder needs to stop, for expected starts.
const STOP_GRACE: Duration = Duration::from_secs(60);

const RECENT_LEASES: usize = 5;

impl Arbiter {
    /// The stand as `scheduler` holds it, with this directory's records and
    /// the boards `attached` now, each by its port and MAC.
    pub fn status(
        &self,
        scheduler: &Scheduler,
        attached: &[(String, String)],
    ) -> crate::Result<Status> {
        let now = oer_tools_os_durable::unix_seconds()?;
        let state = scheduler.state().clone();
        let mut starts = queue::expected_starts(&state, now, STOP_GRACE);
        let order = |id: u64| state.queue.iter().find(|ticket| ticket.id == id);
        starts.sort_by(|(a, ..), (b, ..)| match (order(*a), order(*b)) {
            (Some(a), Some(b)) if balance::before(&state, a, b) => std::cmp::Ordering::Less,
            _ => std::cmp::Ordering::Greater,
        });
        let queue = starts
            .iter()
            .filter_map(|(id, ahead, start)| {
                let ticket = state.queue.iter().find(|ticket| ticket.id == *id)?;
                Some(QueuedStatus {
                    id: ticket.id,
                    owner: ticket.owner.clone(),
                    work: ticket.work.clone(),
                    pid: ticket.process.pid,
                    waiting_secs: now.saturating_sub(ticket.enqueued_unix),
                    estimate_secs: ticket.estimate_secs,
                    balance_ms: balance::of(&state.balances, &ticket.owner),
                    ahead: *ahead,
                    expected_start_secs: *start,
                    claims: describe_claims(&ticket.claims),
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
                balance_ms: balance.balance_ms,
                holding: state.holders.iter().any(|h| &h.ticket.owner == owner),
                waiting: state.queue.iter().any(|t| &t.owner == owner),
                last_active_unix_ms: balance.last_active_unix_ms,
            })
            .collect::<Vec<_>>();
        balances.sort_by_key(|balance| std::cmp::Reverse(balance.balance_ms));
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
                    elapsed_secs: now.saturating_sub(holder.granted_unix),
                    estimate_secs: holder.ticket.estimate_secs,
                    balance_ms: balance::of(&state.balances, &holder.ticket.owner),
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
