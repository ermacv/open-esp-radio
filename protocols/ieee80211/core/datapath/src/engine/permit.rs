//! What goes with a controller's command and comes back with its end: a ticket, a block, a place.

/// Something of a controller's that goes with a command, and what the command that has it is for,
/// `W`.
pub enum Permit<T, W> {
    /// The engine has it with the command. The first, so that a table of which nothing was given yet is zeroes.
    Out(W),
    /// It is with the controller.
    Home(T),
}

impl<T, W> Permit<T, W> {
    pub const fn is_home(&self) -> bool {
        matches!(self, Self::Home(_))
    }

    /// It, for a command that is for `what`; `None` while the engine has it.
    pub fn take(&mut self, what: W) -> Option<T> {
        match core::mem::replace(self, Self::Out(what)) {
            Self::Home(permit) => Some(permit),
            out @ Self::Out(_) => {
                *self = out;
                None
            }
        }
    }

    /// It came back: what its command was for.
    pub fn back(&mut self, permit: T) -> Option<W> {
        match core::mem::replace(self, Self::Home(permit)) {
            Self::Out(what) => Some(what),
            Self::Home(_) => None,
        }
    }
}
