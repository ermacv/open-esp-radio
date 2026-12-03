//! A child that owns the terminal: it stays in its parent's process group,
//! the terminal's foreground job, so it reads the terminal and gets the
//! terminal's Ctrl-C itself. While one runs, SIGINT cancels nothing in the
//! parent (the child decides what Ctrl-C means, as a shell or a debugger
//! does); SIGTERM and SIGHUP still cancel. The parent stops only the child:
//! what the child started is its own to end.

use crate::{
    Program, Result,
    ending::{EndFailed, Ending},
    grace::Grace,
};
use std::{
    process::ExitStatus,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

/// Foreground children running in this process.
static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// Whether `signal` cancels this process now.
pub(crate) fn cancels_now(signal: i32) -> bool {
    cancels(signal, RUNNING.load(Ordering::Relaxed))
}

/// Whether `signal` cancels a process running `foreground` foreground
/// children.
fn cancels(signal: i32, foreground: usize) -> bool {
    #[cfg(unix)]
    if signal == signal_hook::consts::SIGINT {
        return foreground == 0;
    }
    let _ = (signal, foreground);
    true
}

/// Whether the child runs, or how it was ended.
#[derive(Clone, Copy)]
enum Life {
    Running,
    Ended(Ending),
}

pub struct Child {
    child: std::process::Child,
    life: Life,
    grace: Grace,
}

impl Child {
    /// Spawn `program` as a child that `terminate` gives `grace` between
    /// SIGTERM and SIGKILL. Its parent is this process, so it cannot be
    /// handed descriptors or a core limit; a piped stream's end is closed
    /// at the spawn, since nothing here reads it.
    pub fn spawn(program: &mut Program, grace: Grace) -> Result<Self> {
        super::check_cancelled()?;
        let mut command = program.std_command()?;
        RUNNING.fetch_add(1, Ordering::Relaxed);
        match command.spawn() {
            Ok(mut child) => {
                // Nothing reads or writes a foreground child's pipes.
                drop((child.stdin.take(), child.stdout.take(), child.stderr.take()));
                Ok(Self {
                    child,
                    life: Life::Running,
                    grace,
                })
            }
            Err(error) => {
                RUNNING.fetch_sub(1, Ordering::Relaxed);
                Err(error.into())
            }
        }
    }

    /// Whether the child has exited; one that has is reaped, and
    /// [`Self::terminate`] then answers [`Ending::ExitedBefore`].
    pub fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        match self.life {
            Life::Ended(ending) => Ok(Some(ending.status())),
            Life::Running => {
                let status = self.child.try_wait()?;
                if let Some(status) = status {
                    self.ended(Ending::ExitedBefore(status));
                }
                Ok(status)
            }
        }
    }

    /// Stop the child: SIGTERM, then SIGKILL once the grace named at its
    /// spawn passed. A second call answers what the first did.
    pub fn terminate(&mut self) -> std::result::Result<Ending, EndFailed> {
        self.end_within(self.grace)
    }

    fn end_within(&mut self, grace: Grace) -> std::result::Result<Ending, EndFailed> {
        if let Some(status) = self.try_wait().map_err(EndFailed::process)? {
            return Ok(match self.life {
                Life::Ended(ending) => ending,
                Life::Running => Ending::ExitedBefore(status),
            });
        }
        // The child is unreaped until this function reaps it: its
        // identifier is still its own.
        let pid = rustix::process::Pid::from_child(&self.child);
        signal(pid, rustix::process::Signal::TERM)?;
        let bound = crate::deadline::Bound::after(Instant::now(), grace.duration());
        while !bound.has_passed(Instant::now()) {
            if let Some(status) = self.child.try_wait().map_err(EndFailed::process)? {
                return Ok(self.ended(Ending::WithinGrace(status)));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        signal(pid, rustix::process::Signal::KILL)?;
        let status = self.child.wait().map_err(EndFailed::process)?;
        Ok(self.ended(Ending::Killed { status, grace }))
    }

    fn ended(&mut self, ending: Ending) -> Ending {
        if let Life::Running = self.life {
            RUNNING.fetch_sub(1, Ordering::Relaxed);
        }
        self.life = Life::Ended(ending);
        ending
    }
}

/// Signal the unreaped child `pid`; one that has already exited is not a
/// failure.
fn signal(
    pid: rustix::process::Pid,
    signal: rustix::process::Signal,
) -> std::result::Result<(), EndFailed> {
    match rustix::process::kill_process(pid, signal) {
        Ok(()) | Err(rustix::io::Errno::SRCH) => Ok(()),
        Err(error) => Err(EndFailed::process(error)),
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        if let Life::Running = self.life {
            let _ = self.end_within(crate::grace::NOTHING_TO_RELEASE);
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn interrupts_cancel_only_while_no_foreground_child_runs() {
        use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
        assert!(cancels(SIGINT, 0));
        assert!(!cancels(SIGINT, 1), "Ctrl-C belongs to the child");
        assert!(cancels(SIGTERM, 1) && cancels(SIGHUP, 1));
    }
}
