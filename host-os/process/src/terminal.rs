//! The terminal that a program's standard error goes to.

/// How many columns it has; none where the standard error is no terminal.
pub fn columns() -> Option<usize> {
    #[cfg(unix)]
    {
        let size = rustix::termios::tcgetwinsize(std::io::stderr()).ok()?;
        Some(usize::from(size.ws_col))
    }
    #[cfg(not(unix))]
    None
}
