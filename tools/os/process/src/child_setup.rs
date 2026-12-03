//! What a freshly forked helper does first: only async-signal-safe system
//! calls.

/// Ignore terminal and broken-pipe signals in a freshly forked helper.
///
/// # Safety
/// Call only in the helper child: it must keep running after the owner dies.
/// No handler is installed; `signal` is async-signal-safe, and allocates and
/// locks nothing.
pub(crate) unsafe fn ignore_terminal_signals() {
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGPIPE] {
        // SAFETY: this is the freshly forked helper, the one thread of its
        // process. `signal` is a call a forked child may make; `SIG_IGN` is
        // a disposition, not a handler, so no code of this process runs by
        // it. Each of the four is a signal that can be ignored, which is all
        // `signal` refuses, so its answer says nothing here.
        unsafe { libc::signal(signal, libc::SIG_IGN) };
    }
}
