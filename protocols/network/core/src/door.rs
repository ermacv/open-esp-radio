//! The one way to a core that its owner may change.

/// How often a core was changed. Two counts are compared, and of a core alone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Changes(u32);

/// A core `C` behind its door.
///
/// What a walk of the ready work saw holds until the core is changed. A publication changes it too, in a way that
/// is known: it ends a datagram's or a text's work, and makes none of control. So there are two ways through the
/// door and no third: [`Self::publishing`] for that alone, and [`Self::change`] for whatever else, which counts.
/// No source of work tells of itself, and none can forget to.
#[derive(Debug)]
pub(crate) struct Door<C> {
    core: C,
    changes: Changes,
}

impl<C> Door<C> {
    #[inline(always)]
    pub(crate) const fn new(core: C) -> Self {
        Self {
            core,
            changes: Changes(0),
        }
    }

    pub(crate) const fn look(&self) -> &C {
        &self.core
    }

    /// The count now: the same as before says that only publications came between.
    pub(crate) const fn changes(&self) -> Changes {
        self.changes
    }

    /// The core, to be changed: what a walk saw before holds no more.
    pub(crate) const fn change(&mut self) -> &mut C {
        self.changes = Changes(self.changes.0.wrapping_add(1));
        &mut self.core
    }

    /// The core, to commit a datagram or a text that a port took: nothing of control comes of it.
    pub(crate) const fn publishing(&mut self) -> &mut C {
        &mut self.core
    }
}
