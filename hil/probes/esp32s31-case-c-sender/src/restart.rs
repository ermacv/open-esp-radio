//! A restart of the radio level's task, as the pair's two probes make it for the host.

use oer_hil_services_radio_pair as service;
use oer_portable_time_contracts_clock::Timer;
use oer_soc_espressif_family_platform_executor::{LevelLine, Running};

/// Where the radio level's task is, in its owner's place.
pub(crate) enum Level<H> {
    /// It runs, by this proof.
    Runs(Running<H>),
    /// A restart of it has the proof. One that was let go in the middle leaves it so, and there is no
    /// other.
    Restarts,
}

/// The owner's part of a restart, after the radio level's task answered
/// the end: the end taken, a late pend of the still enabled line, the
/// retirement, the control's pend while the line is disabled when asked,
/// the second start with what the end gave back, and the task's polls
/// counted after a settle of a millisecond each. `None`: another restart was let go in its middle.
pub(crate) async fn restart<H, S: 'static, K>(
    (line, level): (&mut LevelLine<H, K>, &mut Level<H>),
    timer: &impl Timer,
    hart: &oer_portable_machine_riscv::OnHart<0>,
    pend: impl Fn(&oer_portable_machine_riscv::OnHart<0>),
    polls: &core::sync::atomic::AtomicU32,
    disabled: service::DisabledPend,
) -> Option<service::LevelRestarted>
where
    H: oer_soc_espressif_family_platform_executor::level::LevelHost<Start = S, Output = S>,
    K: oer_soc_espressif_family_interrupt_table::TaskLineControl<0>,
{
    use core::sync::atomic::Ordering::Relaxed;
    let Level::Runs(running) = &*level else {
        return None;
    };
    line.arrived(running).await;
    let Level::Runs(running) = core::mem::replace(level, Level::Restarts) else {
        return None;
    };
    let (ended, start) = match line.try_ended(running) {
        Ok(ended) => ended,
        Err(running) => {
            *level = Level::Runs(running);
            return None;
        }
    };
    // ORDERING: Relaxed, here and below: the count is written by the level that this task pends, on
    // the same hart, and publishes nothing with it.
    let before = polls.load(Relaxed);
    // The line is still enabled: the entry finds the place ended.
    pend(hart);
    settle(timer).await;
    let late_polls = polls.load(Relaxed).wrapping_sub(before);
    let resting = line.retire(ended, hart);
    if let service::DisabledPend::With = disabled {
        pend(hart);
        settle(timer).await;
    }
    let before = polls.load(Relaxed);
    *level = Level::Runs(line.start(resting, start, hart));
    settle(timer).await;
    Some(service::LevelRestarted::Restarted {
        late_polls,
        start_polls: polls.load(Relaxed).wrapping_sub(before),
    })
}

/// A millisecond on the application's timer.
async fn settle(timer: &impl Timer) {
    if let Some(at) = timer
        .now()
        .checked_add(oer_portable_time_values::Duration::from_millis(1))
    {
        timer.wait_until(at).await;
    }
}
