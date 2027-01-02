//! The application's permissions: one a kind of command, held until that command's end gives it back.

use core::fmt;
use core::marker::PhantomData;

/// The application's one permission for commands of the kind `Kind`. Only the making of a controller
/// issues it; a refusal and an end give it back. Its brand is the installation's, so none goes to
/// another controller.
#[must_use = "the permission is all that lets the application ask again"]
pub struct Permission<'id, Kind> {
    installation: PhantomData<fn(&'id ()) -> &'id ()>,
    kind: PhantomData<fn() -> Kind>,
}

impl<Kind> Permission<'_, Kind> {
    pub(crate) const fn new() -> Self {
        Self {
            installation: PhantomData,
            kind: PhantomData,
        }
    }
}

impl<Kind> fmt::Debug for Permission<'_, Kind> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Permission")
    }
}

/// The kinds of command.
pub mod kind {
    /// A station's connect.
    pub enum Connect {}
    /// Its disconnect.
    pub enum Disconnect {}
    /// Its background scan.
    pub enum Scan {}
    /// An access point's start.
    pub enum Start {}
    /// Its stop.
    pub enum Stop {}
    /// Its removal of a client.
    pub enum Remove {}
    /// The controller's shutdown.
    pub enum Shutdown {}
}

/// The place of a command of one kind: what the application asked lies here until its end is told.
pub(crate) enum Asked<'id, Kind, End> {
    Nothing,
    Awaits(Permission<'id, Kind>),
    Ended(Permission<'id, Kind>, End),
}

impl<'id, Kind, End> Asked<'id, Kind, End> {
    /// The application asks: it holds the one permission, so the place is free.
    pub(crate) fn asks(&mut self, permission: Permission<'id, Kind>) {
        *self = Self::Awaits(permission);
    }

    pub(crate) const fn awaits(&self) -> bool {
        matches!(self, Self::Awaits(_))
    }

    /// What was asked came to `end`, if it awaits one.
    pub(crate) fn ends(&mut self, end: End) {
        *self = match core::mem::replace(self, Self::Nothing) {
            Self::Awaits(permission) => Self::Ended(permission, end),
            other @ (Self::Nothing | Self::Ended(..)) => other,
        };
    }

    /// The end that is to be told, once.
    pub(crate) fn told(&mut self) -> Option<(Permission<'id, Kind>, End)> {
        match core::mem::replace(self, Self::Nothing) {
            Self::Ended(permission, end) => Some((permission, end)),
            other @ (Self::Nothing | Self::Awaits(_)) => {
                *self = other;
                None
            }
        }
    }
}
