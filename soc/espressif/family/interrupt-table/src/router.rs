//! The one writer of a hart's routes and CPU lines: [`Router`] over the
//! chip's [`Controller`].
//!
//! [`Router::install`] silences every source and disables every line of the
//! hart; [`Router::bind`] places an entry's interrupt part where only its
//! handler reaches it, configures and enables the entry's line, and only
//! then routes the source to it; [`Router::silent`] proves a source no entry binds is routed nowhere, for
//! a driver that polls its events.
//!
//! Each hart has its own router over its own controller (its matrix bank
//! and its own CLIC), which the hart's handoff makes; `install` takes the
//! controller by value, so there is one router per hart. A source no entry
//! binds is routed on no bank: every bank is silenced before its hart first
//! unmasks (the secondary launch disconnects a released hart's bank, and
//! every router silences its own bank at `install`), and each router routes
//! only its own hart's entries of the one table.

use oer_portable_machine_mmio::{InterruptSource, InterruptSources, SourceNumber};

use crate::{__private::Declared, Entry, Table};

use oer_portable_machine_riscv::clic::{Control, LevelBits};

/// A hart's interrupt matrix bank and CLIC, as the table writes them. The
/// chip implements it on its typed blocks; each method is a few word reads
/// or writes, never a wait.
///
/// A source and a line are the controller's own values ([`Self::Source`],
/// [`Self::Line`]), made once, in a constant, for each source and line it
/// has: the router takes an entry's by its number at compile time, so a
/// write names only what the controller has and cannot be refused.
pub trait Controller {
    /// A source of the chip's interrupt matrix.
    type Source: Copy + 'static;
    /// A CPU line of the hart's CLIC.
    type Line: Copy + 'static;
    /// Every source of the chip's interrupt matrix, source `n` at `n`.
    const SOURCES: &'static [Self::Source];
    /// Every CPU line of the hart's CLIC, line `n` at `n`: at most 64.
    const LINES: &'static [Self::Line];
    /// The level bits of a line's control byte (`CLIC_INT_CONFIG.MNLBITS`).
    const LEVEL_BITS: LevelBits;

    /// The hart whose bank and CLIC this controller writes.
    const HART: u8;
    /// Route `source` to `line` on this hart.
    fn route(&mut self, source: Self::Source, line: Self::Line);
    /// Route `source` nowhere on this hart.
    fn silence(&mut self, source: Self::Source);
    /// Bind `line` at the level of `control`: enabled, hardware-vectored,
    /// with the trigger the chip's lines have, keeping its pending bit. The
    /// line is never enabled with another attribute or control.
    fn bind(&mut self, line: Self::Line, control: Control);
    /// Bind `line` as a level task's at the level of `control`: enabled,
    /// hardware-vectored and positive-edge, since software pends a line only
    /// on an edge trigger; its pending bit cleared before the enable, with
    /// the trigger already an edge. The line is never enabled with another
    /// attribute or control.
    fn bind_task(&mut self, line: Self::Line, control: Control);
    /// Disable `line`, keeping its pending bit.
    fn disable(&mut self, line: Self::Line);
}

/// The proof that an entry's handler holds its interrupt part and its line
/// is enabled and routed: the only way to enable the peripheral's interrupt.
/// Neither `Copy` nor `Clone`; only [`Router::bind`] makes one.
#[must_use = "the bound part's interrupt is enabled only with this proof"]
pub struct Bound<E: Entry> {
    _part: core::marker::PhantomData<fn() -> E>,
}

impl<E: Entry> core::fmt::Debug for Bound<E> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Bound")
    }
}

impl<E: Entry> Bound<E> {
    pub const LEVEL: u8 = E::LEVEL;
    pub const HART: u8 = E::HART;
    pub const CONTEXT: crate::Context = E::CONTEXT;
}

impl<E: Entry> Bound<E>
where
    E::Part: InterruptSource,
{
    /// The bound source.
    pub const SOURCE: SourceNumber = <E::Part as InterruptSource>::SOURCE;
}

/// The proof that no entry of the table binds a source of `P`, so that the router,
/// which silenced every source, never routes it:
/// a driver that polls `P`'s events may enable them without a handler.
/// Neither `Copy` nor `Clone`; only [`Router::silent`] makes one.
///
/// On a chip of several harts each hart's router silences its own bank at
/// its install, before that hart first unmasks, and routes only entries of
/// the table; the proof checks the table's entries of every hart and this
/// router's own bank, so the table binds the source on no hart and no router
/// ever routes it.
#[must_use = "the polled part's events are enabled only with this proof"]
pub struct Silent<P: InterruptSources> {
    _part: core::marker::PhantomData<fn() -> P>,
}

impl<P: InterruptSources> core::fmt::Debug for Silent<P> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Silent")
    }
}

/// What a driver takes before it enables the interrupt events of a part of
/// sources `P::SOURCES`: [`Bound<E>`] (a handler holds the part and its line
/// is routed) or [`Silent<P>`] (no line receives the source). Sealed: only
/// the router makes either.
pub trait EventAuthority<P: InterruptSources>: sealed::Sealed {}

/// A part whose sources are exactly part `P`'s: `P` itself, or `P` with
/// what its handler raises ([`WithPend`]). A bound entry of it is `P`'s
/// authority. Sealed.
pub trait Holds<P: InterruptSources>: InterruptSources + sealed::Holding<P> {}

impl<P: InterruptSources> sealed::Holding<P> for P {}
impl<P: InterruptSources> Holds<P> for P {}

/// A handler's part with the pend it raises: `part`'s sources, `part`'s
/// events; the pend held by the handler, which raises it with its witness
/// ([`Pend::from_handler`](crate::Pend::from_handler)).
pub struct WithPend<P, D> {
    /// The part whose sources the entry routes.
    pub part: P,
    /// What the handler raises.
    pub pend: D,
}

impl<P: InterruptSources, D> InterruptSources for WithPend<P, D> {
    const SOURCES: &'static [SourceNumber] = P::SOURCES;
}

impl<P: InterruptSources, D> sealed::Holding<P> for WithPend<P, D> {}
impl<P: InterruptSources, D> Holds<P> for WithPend<P, D> {}

impl<E: Entry, P: InterruptSources> EventAuthority<P> for Bound<E> where E::Part: Holds<P> {}
impl<P: InterruptSources> EventAuthority<P> for Silent<P> {}

mod sealed {
    pub trait Sealed {}
    impl<E: super::Entry> Sealed for super::Bound<E> {}
    impl<P: super::InterruptSources> Sealed for super::Silent<P> {}
    pub trait Holding<P> {}
}

/// The one writer of hart `H`'s routes and lines, by the image's table `T`.
/// A binding of an entry of another table or another hart fails to compile.
/// It keeps the controller and its table; an entry's storage and handler
/// cell are the entry's own.
pub struct Router<C: Controller, const H: u8, T: Table> {
    pub(crate) controller: C,
    _table: core::marker::PhantomData<fn() -> T>,
}

/// Whether `sources` holds a source, and each lies inside a matrix of
/// `count` sources: a part's sources at compile time.
const fn inside_matrix(sources: &[SourceNumber], count: usize) -> bool {
    if sources.is_empty() {
        return false;
    }
    let mut rest = sources;
    while let [source, tail @ ..] = rest {
        rest = tail;
        if source.get() as usize >= count {
            return false;
        }
    }
    true
}

/// Whether every entry `table` declares that the build holds lies inside a
/// controller of `sources`, `lines` and `levels`: the table at compile time.
const fn table_inside(table: &[Declared], sources: usize, lines: usize, levels: u16) -> bool {
    let mut rest = table;
    while let [entry, tail @ ..] = rest {
        rest = tail;
        let binding = &entry.binding;
        // A level task's part has no source (checked by the table).
        let task = matches!(binding.class, crate::Class::LevelTask);
        if entry.present
            && ((!task && !inside_matrix(entry.sources, sources))
                || binding.line as usize >= lines
                || binding.level == 0
                || binding.level as u16 > levels)
        {
            return false;
        }
    }
    true
}

/// Whether an entry `table` declares that the build holds binds one of
/// `sources`, on any hart: the table at compile time.
const fn table_binds(table: &[Declared], sources: &[SourceNumber]) -> bool {
    let mut rest = table;
    while let [entry, tail @ ..] = rest {
        rest = tail;
        if !entry.present {
            continue;
        }
        let mut wanted = sources;
        while let [source, more @ ..] = wanted {
            wanted = more;
            let mut held = entry.sources;
            while let [bound, others @ ..] = held {
                held = others;
                if bound.is(*source) {
                    return true;
                }
            }
        }
    }
    false
}

/// The `n`th of `all`; `None` past its end: a controller's line or source
/// by its number, at compile time.
const fn nth<V: Copy>(all: &[V], n: usize) -> Option<V> {
    let mut rest = all;
    let mut at = 0;
    while let [first, tail @ ..] = rest {
        if at == n {
            return Some(*first);
        }
        rest = tail;
        at = at.wrapping_add(1);
    }
    None
}

/// Each of the controller's sources whose number `numbers` holds, in the order of
/// the numbers.
fn sources_of<C: Controller>(numbers: &'static [SourceNumber]) -> impl Iterator<Item = C::Source> {
    C::SOURCES
        .iter()
        .copied()
        .zip((0u16..).map(SourceNumber::new))
        .filter(move |(_, number)| numbers.contains(number))
        .map(|(source, _)| source)
}

impl<C: Controller, const H: u8, T: Table> Router<C, H, T> {
    /// Take `controller`'s hart for `table`, the image's `InterruptTable`:
    /// silence every source and disable every line of the hart. Interrupts must
    /// stay disabled on the hart until it returns.
    ///
    /// Nothing is read back: the router is the one writer of these words, and what
    /// it wrote they hold.
    ///
    /// A table whose entry names a source, a line or a level the controller
    /// has not fails to compile, on any hart:
    ///
    /// ```compile_fail,E0080
    /// # oer_soc_espressif_family_interrupt_table::__fake_parts!();
    /// # oer_soc_espressif_family_interrupt_table::__fake_controller!();
    /// # pub fn on_keeper(_: &mut KeeperPart) {}
    /// // The table's lines reach past the controller's 48.
    /// const WIDE: oer_soc_espressif_family_interrupt_table::Lines =
    ///     oer_soc_espressif_family_interrupt_table::Lines { first: 16, count: 64, levels: 8, harts: 1, tie_break: oer_soc_espressif_family_interrupt_table::TieBreak::HighestLine };
    /// oer_soc_espressif_family_interrupt_table::interrupt_table! {
    ///     lines: WIDE,
    ///     handler_attributes: [];
    ///     contexts { keeper: 3; }
    ///     keeper: KeeperToken = KeeperPart => on_keeper, line 60, context keeper, hart 0, LevelTask;
    /// }
    /// let _ = oer_soc_espressif_family_interrupt_table::Router::<_, 0, _>::install(FakeController::<0>::new(), InterruptTable);
    /// ```
    ///
    /// ```compile_fail,E0080
    /// # oer_soc_espressif_family_interrupt_table::__fake_parts!();
    /// # oer_soc_espressif_family_interrupt_table::__fake_controller!();
    /// # pub fn on_timer(_: &mut TimerIrq) {}
    /// // The table's lines reach past the controller's 48.
    /// const WIDE: oer_soc_espressif_family_interrupt_table::Lines =
    ///     oer_soc_espressif_family_interrupt_table::Lines { first: 16, count: 64, levels: 8, harts: 1, tie_break: oer_soc_espressif_family_interrupt_table::TieBreak::HighestLine };
    /// oer_soc_espressif_family_interrupt_table::interrupt_table! {
    ///     lines: WIDE,
    ///     handler_attributes: [];
    ///     contexts { radio: 3; }
    ///     timer: TimerToken = TimerIrq => on_timer, line 60, context radio, hart 0, Hardware;
    /// }
    /// let _ = oer_soc_espressif_family_interrupt_table::Router::<_, 0, _>::install(FakeController::<0>::new(), InterruptTable);
    /// ```
    ///
    /// ```compile_fail,E0080
    /// # oer_soc_espressif_family_interrupt_table::__fake_parts!();
    /// # oer_soc_espressif_family_interrupt_table::__fake_controller!();
    /// /// A source past the fake controller's eight.
    /// pub struct FarIrq;
    /// impl oer_soc_espressif_family_interrupt_table::InterruptSource for FarIrq {
    ///     const SOURCE: oer_soc_espressif_family_interrupt_table::SourceNumber = oer_soc_espressif_family_interrupt_table::SourceNumber::new(84);
    /// }
    /// # pub fn on_far(_: &mut FarIrq) {}
    /// oer_soc_espressif_family_interrupt_table::interrupt_table! {
    ///     lines: FAKE_LINES,
    ///     handler_attributes: [];
    ///     contexts { radio: 3; }
    ///     far: FarToken = FarIrq => on_far, line 20, context radio, hart 1, Hardware;
    /// }
    /// let _ = oer_soc_espressif_family_interrupt_table::Router::<_, 0, _>::install(FakeController::<0>::new(), InterruptTable);
    /// ```
    ///
    /// ```compile_fail,E0080
    /// # oer_soc_espressif_family_interrupt_table::__fake_parts!();
    /// # oer_soc_espressif_family_interrupt_table::__fake_controller!();
    /// # pub fn on_timer(_: &mut TimerIrq) {}
    /// // Levels the controller's three level bits do not hold.
    /// const DEEP: oer_soc_espressif_family_interrupt_table::Lines =
    ///     oer_soc_espressif_family_interrupt_table::Lines { first: 16, count: 32, levels: 15, harts: 1, tie_break: oer_soc_espressif_family_interrupt_table::TieBreak::HighestLine };
    /// oer_soc_espressif_family_interrupt_table::interrupt_table! {
    ///     lines: DEEP,
    ///     handler_attributes: [];
    ///     contexts { deep: 12; }
    ///     timer: TimerToken = TimerIrq => on_timer, line 20, context deep, hart 0, Hardware;
    /// }
    /// let _ = oer_soc_espressif_family_interrupt_table::Router::<_, 0, _>::install(FakeController::<0>::new(), InterruptTable);
    /// ```
    ///
    /// A controller of another hart than the router's fails to compile too:
    ///
    /// ```compile_fail,E0080
    /// # oer_soc_espressif_family_interrupt_table::__fake_controller!();
    /// use oer_soc_espressif_family_interrupt_table::{NoBindings, Router};
    /// let _ = Router::<_, 0, _>::install(FakeController::<1>::new(), NoBindings);
    /// ```
    pub fn install(mut controller: C, _table: T) -> Self {
        const {
            if C::HART != H {
                panic!("a router is of its controller's hart")
            }
            if C::LINES.len() > 64 {
                panic!("a controller has at most 64 lines")
            }
            if !table_inside(
                T::DECLARED,
                C::SOURCES.len(),
                C::LINES.len(),
                C::LEVEL_BITS.levels(),
            ) {
                panic!("an entry of the table lies outside the controller")
            }
        };
        for &source in C::SOURCES {
            controller.silence(source);
        }
        for &line in C::LINES {
            controller.disable(line);
        }
        Self {
            controller,
            _table: core::marker::PhantomData,
        }
    }

    /// Bind `token`'s entry: move `part` where only the entry's handler
    /// reaches it, configure and enable the entry's line, then route each
    /// of the part's sources ([`InterruptSources`]) to it. A
    /// [`Class::LevelTask`](crate::Class::LevelTask) entry's line is bound as
    /// a task's ([`Controller::bind_task`]) and its part, which has no
    /// source, routes nothing.
    ///
    /// The entry is the router's table's by type, at the line, level, class
    /// and handler its one declaration gives both; an entry of another table
    /// fails to compile:
    ///
    /// ```compile_fail,E0271
    /// # oer_soc_espressif_family_interrupt_table::__fake_parts!();
    /// # oer_soc_espressif_family_interrupt_table::__fake_controller!();
    /// # pub fn on_timer(_: &mut TimerIrq) {}
    /// oer_soc_espressif_family_interrupt_table::interrupt_table! {
    ///     lines: FAKE_LINES,
    ///     handler_attributes: [];
    ///     contexts { radio: 3; }
    ///     timer: TimerToken = TimerIrq => on_timer, line 20, context radio, hart 0, Hardware;
    /// }
    /// // A router of the table of no entry.
    /// fn bind(router: &mut oer_soc_espressif_family_interrupt_table::Router<FakeController, 0, oer_soc_espressif_family_interrupt_table::NoBindings>) {
    ///     let tokens = oer_soc_espressif_family_interrupt_table::__tokens!();
    ///     let _ = router.bind(tokens.timer, TimerIrq::default());
    /// }
    /// ```
    ///
    /// An entry of another hart than the router's fails to compile too:
    ///
    /// ```compile_fail,E0080
    /// # oer_soc_espressif_family_interrupt_table::__fake_parts!();
    /// # oer_soc_espressif_family_interrupt_table::__fake_controller!();
    /// # pub fn on_timer(_: &mut TimerIrq) {}
    /// oer_soc_espressif_family_interrupt_table::interrupt_table! {
    ///     lines: FAKE_LINES,
    ///     handler_attributes: [];
    ///     contexts { radio: 3; }
    ///     timer: TimerToken = TimerIrq => on_timer, line 20, context radio, hart 1, Hardware;
    /// }
    /// // Hart zero's router.
    /// fn bind(router: &mut oer_soc_espressif_family_interrupt_table::Router<FakeController, 0, InterruptTable>) {
    ///     let tokens = oer_soc_espressif_family_interrupt_table::__tokens!();
    ///     let _ = router.bind(tokens.timer, TimerIrq::default());
    /// }
    /// # bind(&mut oer_soc_espressif_family_interrupt_table::Router::install(FakeController::<0>::new(), InterruptTable));
    /// ```
    ///
    /// Nothing refuses it: the token is the one right to its entry's cell, and the
    /// controller's writes name only its own line and sources, at compile time.
    pub fn bind<E: Entry<Table = T>>(&mut self, token: E, part: E::Part) -> Bound<E> {
        const {
            // A level task's part lists no source (the table's rule).
            if !matches!(E::CLASS, crate::Class::LevelTask)
                && !inside_matrix(<E::Part as InterruptSources>::SOURCES, C::SOURCES.len())
            {
                panic!("the entry's source is no source of the controller")
            }
            if E::LEVEL < 1 || E::LEVEL as u16 > C::LEVEL_BITS.levels() {
                panic!("the entry's level is no level of the controller's lines")
            }
            if E::HART != H {
                panic!("the entry belongs to the router's hart")
            }
        };
        let sources = <E::Part as InterruptSources>::SOURCES;
        E::PROOF.cell().fill(token, part);
        let line = const {
            match nth(C::LINES, E::LINE as usize) {
                Some(line) => line,
                None => panic!("the entry's line is no line of the controller"),
            }
        };
        let control = const {
            match C::LEVEL_BITS.control(E::LEVEL as u16) {
                Ok(control) => control,
                Err(_) => panic!("the entry's level is no level of the controller"),
            }
        };
        // A level task's line has no source: it is bound as a task's, and
        // nothing is routed to it.
        match E::CLASS {
            crate::Class::LevelTask => self.controller.bind_task(line, control),
            crate::Class::Hardware => self.controller.bind(line, control),
        }
        for source in sources_of::<C>(sources) {
            self.controller.route(source, line);
        }
        Bound {
            _part: core::marker::PhantomData,
        }
    }

    /// Bind level task `E`'s line as a task's and leave it disabled: its
    /// attributes and level written and its pending byte cleared, by the
    /// controller, which never names this line again (a line is written
    /// only by the install, before any router exists, and by a bind, which
    /// consumes its entry's token). The line's enable and pending bytes go
    /// to the one holder of the proof.
    pub fn bind_task_line<E: crate::TaskEntry + Entry<Table = T>>(
        &mut self,
        _token: E,
    ) -> (crate::TaskBound<E>, C::TaskPend, C::TaskControl)
    where
        C: crate::TaskController<H>,
    {
        const {
            if !matches!(E::CLASS, crate::Class::LevelTask) {
                panic!("a task line is a level task's")
            }
            if E::LEVEL < 1 || E::LEVEL as u16 > C::LEVEL_BITS.levels() {
                panic!("the entry's level is no level of the controller's lines")
            }
            if E::HART != H {
                panic!("the entry belongs to the router's hart")
            }
        };
        let line = const {
            match nth(C::LINES, E::LINE as usize) {
                Some(line) => line,
                None => panic!("the entry's line is no line of the controller"),
            }
        };
        let control = const {
            match C::LEVEL_BITS.control(E::LEVEL as u16) {
                Ok(control) => control,
                Err(_) => panic!("the entry's level is no level of the controller"),
            }
        };
        let (pend, line_control) = self.controller.bind_task_line(line, control);
        (crate::TaskBound::new(), pend, line_control)
    }

    /// Prove that `P`'s sources are routed nowhere: the router, their one writer,
    /// silenced them at its install and routes only what an entry binds, and no
    /// entry of the table binds one. A driver that polls `P`'s events takes the
    /// proof before it enables them.
    ///
    /// A part a table's entry binds, on any hart, has no silence: it fails
    /// to compile.
    ///
    /// ```compile_fail,E0080
    /// # oer_soc_espressif_family_interrupt_table::__fake_parts!();
    /// # oer_soc_espressif_family_interrupt_table::__fake_controller!();
    /// # pub fn on_timer(_: &mut TimerIrq) {}
    /// oer_soc_espressif_family_interrupt_table::interrupt_table! {
    ///     lines: FAKE_LINES,
    ///     handler_attributes: [];
    ///     contexts { radio: 3; }
    ///     timer: TimerToken = TimerIrq => on_timer, line 20, context radio, hart 1, Hardware;
    /// }
    /// fn silent(router: &oer_soc_espressif_family_interrupt_table::Router<FakeController, 0, InterruptTable>) {
    ///     let _ = router.silent::<TimerIrq>();
    /// }
    /// # silent(&oer_soc_espressif_family_interrupt_table::Router::install(FakeController::<0>::new(), InterruptTable));
    /// ```
    pub fn silent<P: InterruptSources>(&self) -> Silent<P> {
        const {
            if !inside_matrix(P::SOURCES, C::SOURCES.len()) {
                panic!("the part's source is no source of the controller")
            }
            if table_binds(T::DECLARED, P::SOURCES) {
                panic!("an entry of the table binds the part's source")
            }
        };
        Silent {
            _part: core::marker::PhantomData,
        }
    }

    /// The hart this router writes.
    pub const fn hart(&self) -> u8 {
        H
    }
}
