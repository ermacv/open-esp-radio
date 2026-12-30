//! The one writer of a hart's routes and CPU lines: [`Router`] over the
//! chip's [`Controller`].
//!
//! [`Router::install`] silences every source, closes every line of the hart and
//! writes what the image's table says of it, once: each line's trigger and level and
//! each source's route. [`Router::bind`] places an entry's interrupt part where only
//! its handler reaches it and gives the right to the entry's line ([`Line`]), closed.
//!
//! Each hart has its own router over its own controller (its matrix bank
//! and its own CLIC), which the hart's handoff makes; `install` takes the
//! controller by value, so there is one router per hart. A source no entry
//! binds is routed on no bank: every bank is silenced before its hart first
//! unmasks (the secondary launch disconnects a released hart's bank, and
//! every router silences its own bank at `install`), and each router routes
//! only its own hart's entries of the one table.

use oer_portable_machine_mmio::{InterruptSources, SourceNumber};

use crate::{__private::Declared, Entry, Line, Placed, Table};

use oer_portable_machine_riscv::{
    HartId, OnHart,
    clic::{Control, Level, LevelBits},
};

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
    const HART: HartId;
    /// Route `source` to `line` on this hart.
    fn route(&mut self, source: Self::Source, line: Self::Line);
    /// Route `source` nowhere on this hart.
    fn silence(&mut self, source: Self::Source);
    /// The enable byte of a line of this hart ([`LineByte`](crate::LineByte)).
    type Byte: Clone + Send + Sync + 'static;
    /// The enable bytes of this hart's lines.
    type Bytes: LineBytes<Self::Line, Byte = Self::Byte>;
    /// They.
    fn bytes(&self) -> &Self::Bytes;
    /// Write a closed `line` at the level of `control`: hardware-vectored, with the
    /// trigger the chip's lines have. It stays closed.
    fn wire(&mut self, line: Self::Line, control: Control);
    /// Write a closed `line` as a level task's at the level of `control`:
    /// hardware-vectored and positive-edge, since software pends a line only on an
    /// edge trigger; its pending bit cleared, with the trigger already an edge. It
    /// stays closed.
    fn wire_task(&mut self, line: Self::Line, control: Control);
    /// Leave `line` as one without a row in the image's table: closed, its pending bit kept;
    /// hardware-vectored, so that the hart's vector table alone says who is entered, which is
    /// the runtime's one entry of such lines; triggered by level, so that a source that stands
    /// is not lost; and at the lowest level, as the stack analysis counts that entry.
    fn vacate(&mut self, line: Self::Line);
}

/// The enable bytes of a hart's lines, of which a bind takes one. To name a byte needs
/// no hart: to store it does ([`LineByte`](crate::LineByte)).
pub trait LineBytes<L> {
    /// One line's.
    type Byte;
    /// The enable byte of `line`.
    fn byte(&self, line: L) -> Self::Byte;
}

/// Hart `H`'s rows of table `T`, bound by who starts that hart: a bind writes no register,
/// so it asks for no controller. The rights it gives are opened on the hart alone.
pub struct Rows<C: Controller, const H: u8, T: Table> {
    bytes: C::Bytes,
    _table: core::marker::PhantomData<fn() -> T>,
}

impl<C: Controller, const H: u8, T: Table> Rows<C, H, T> {
    /// The rows of the hart whose lines have `bytes`.
    pub const fn new(bytes: C::Bytes) -> Self {
        Self {
            bytes,
            _table: core::marker::PhantomData,
        }
    }

    /// Bind `token`'s entry, as [`Router::bind`] does.
    pub fn bind<E: Entry<Table = T, Byte = C::Byte>>(&self, token: E, part: E::Part) -> Line<E> {
        bind::<E, C, H>(&self.bytes, token, part)
    }
}

/// Fill `E`'s cell with `part` and its line's byte, and give the right to the line.
fn bind<E: Entry<Byte = C::Byte>, C: Controller, const H: u8>(
    bytes: &C::Bytes,
    token: E,
    part: E::Part,
) -> Line<E> {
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
        if !E::HART.is(OnHart::<H>::HART) || !C::HART.is(OnHart::<H>::HART) {
            panic!("the entry belongs to the router's hart")
        }
    };
    let byte = bytes.byte(line_of::<E, C>());
    E::PROOF.cell().fill(
        token,
        Placed {
            part,
            byte: byte.clone(),
        },
    );
    Line::new(byte)
}

/// A part whose sources are exactly part `P`'s: `P` itself, or `P` with
/// what its handler raises ([`WithPend`]). The right to such an entry is the right
/// to `P`'s handler. Sealed.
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

mod sealed {
    pub trait Holding<P> {}
}

/// The one writer of hart `H`'s routes, triggers and levels, by the image's table `T`.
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

/// Write entry `E`'s row to the controller of its hart, the line still closed. Another
/// hart's row is that hart's to write.
pub(crate) fn wire<E: Entry, C: Controller, const H: u8>(controller: &mut C) {
    if !E::HART.is(OnHart::<H>::HART) {
        return;
    }
    let line = line_of::<E, C>();
    let control = const {
        let Some(level) = Level::new(E::LEVEL as u16) else {
            panic!("an entry's level is counted from one");
        };
        match C::LEVEL_BITS.control(level) {
            Ok(control) => control,
            Err(_) => panic!("the entry's level is no level of the controller"),
        }
    };
    match E::CLASS {
        crate::Class::LevelTask => controller.wire_task(line, control),
        crate::Class::Hardware => controller.wire(line, control),
    }
    for source in sources_of::<C>(<E::Part as InterruptSources>::SOURCES) {
        controller.route(source, line);
    }
}

/// Entry `E`'s line, as the controller names it.
const fn line_of<E: Entry, C: Controller>() -> C::Line {
    const {
        match nth(C::LINES, E::LINE as usize) {
            Some(line) => line,
            None => panic!("the entry's line is no line of the controller"),
        }
    }
}

impl<C: Controller, const H: u8, T: Table> Router<C, H, T> {
    /// Take `controller`'s hart for `table`, the image's `InterruptTable`:
    /// silence every source and close every line of the hart, then write each of its
    /// rows: the line's trigger and level, and the route of each of the part's
    /// sources. No code writes them after it. Interrupts must stay disabled on the
    /// hart until it returns.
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
    /// # pub fn on_keeper(_: &mut KeeperPart) -> oer_soc_espressif_family_interrupt_table::Leaves { oer_soc_espressif_family_interrupt_table::Leaves::Over }
    /// // The table's lines reach past the controller's 48.
    /// const WIDE: oer_soc_espressif_family_interrupt_table::Lines =
    ///     oer_soc_espressif_family_interrupt_table::Lines { first: 16, count: 64, levels: 8, harts: 1, tie_break: oer_soc_espressif_family_interrupt_table::TieBreak::HighestLine };
    /// oer_soc_espressif_family_interrupt_table::interrupt_table! {
    ///     lines: WIDE,
    ///     handler_attributes: [];
    ///     byte: [FakeByte];
    ///     contexts { keeper: 3; }
    ///     keeper: KeeperToken = KeeperPart => on_keeper, line 60, context keeper, hart 0, LevelTask;
    /// }
    /// let _ = oer_soc_espressif_family_interrupt_table::Router::<_, 0, _>::install(FakeController::<0>::new(), InterruptTable);
    /// ```
    ///
    /// ```compile_fail,E0080
    /// # oer_soc_espressif_family_interrupt_table::__fake_parts!();
    /// # oer_soc_espressif_family_interrupt_table::__fake_controller!();
    /// # pub fn on_timer(_: &mut TimerIrq) -> oer_soc_espressif_family_interrupt_table::Leaves { oer_soc_espressif_family_interrupt_table::Leaves::Over }
    /// // The table's lines reach past the controller's 48.
    /// const WIDE: oer_soc_espressif_family_interrupt_table::Lines =
    ///     oer_soc_espressif_family_interrupt_table::Lines { first: 16, count: 64, levels: 8, harts: 1, tie_break: oer_soc_espressif_family_interrupt_table::TieBreak::HighestLine };
    /// oer_soc_espressif_family_interrupt_table::interrupt_table! {
    ///     lines: WIDE,
    ///     handler_attributes: [];
    ///     byte: [FakeByte];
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
    /// # pub fn on_far(_: &mut FarIrq) -> oer_soc_espressif_family_interrupt_table::Leaves { oer_soc_espressif_family_interrupt_table::Leaves::Over }
    /// oer_soc_espressif_family_interrupt_table::interrupt_table! {
    ///     lines: FAKE_LINES,
    ///     handler_attributes: [];
    ///     byte: [FakeByte];
    ///     contexts { radio: 3; }
    ///     far: FarToken = FarIrq => on_far, line 20, context radio, hart 1, Hardware;
    /// }
    /// let _ = oer_soc_espressif_family_interrupt_table::Router::<_, 0, _>::install(FakeController::<0>::new(), InterruptTable);
    /// ```
    ///
    /// ```compile_fail,E0080
    /// # oer_soc_espressif_family_interrupt_table::__fake_parts!();
    /// # oer_soc_espressif_family_interrupt_table::__fake_controller!();
    /// # pub fn on_timer(_: &mut TimerIrq) -> oer_soc_espressif_family_interrupt_table::Leaves { oer_soc_espressif_family_interrupt_table::Leaves::Over }
    /// // Levels the controller's three level bits do not hold.
    /// const DEEP: oer_soc_espressif_family_interrupt_table::Lines =
    ///     oer_soc_espressif_family_interrupt_table::Lines { first: 16, count: 32, levels: 15, harts: 1, tie_break: oer_soc_espressif_family_interrupt_table::TieBreak::HighestLine };
    /// oer_soc_espressif_family_interrupt_table::interrupt_table! {
    ///     lines: DEEP,
    ///     handler_attributes: [];
    ///     byte: [FakeByte];
    ///     contexts { deep: 12; }
    ///     timer: TimerToken = TimerIrq => on_timer, line 20, context deep, hart 0, Hardware;
    /// }
    /// let _ = oer_soc_espressif_family_interrupt_table::Router::<_, 0, _>::install(FakeController::<0>::new(), InterruptTable);
    /// ```
    ///
    /// A controller of another hart than the router's fails to compile too:
    ///
    /// ```compile_fail,E0080
    /// # oer_soc_espressif_family_interrupt_table::__fake_parts!();
    /// # oer_soc_espressif_family_interrupt_table::__fake_controller!();
    /// use oer_soc_espressif_family_interrupt_table::{NoBindings, Router};
    /// let _ = Router::<_, 0, _>::install(FakeController::<1>::new(), NoBindings);
    /// ```
    pub fn install(mut controller: C, _table: T) -> Self {
        const {
            if !C::HART.is(OnHart::<H>::HART) {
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
            controller.vacate(line);
        }
        T::wire::<C, H>(&mut controller);
        Self {
            controller,
            _table: core::marker::PhantomData,
        }
    }

    /// Bind `token`'s entry: move `part` where only the entry's handler reaches it,
    /// for the program's life, and give the right to the entry's line, closed.
    ///
    /// The entry is the router's table's by type, at the line, level, class
    /// and handler its one declaration gives both; an entry of another table
    /// fails to compile:
    ///
    /// ```compile_fail,E0271
    /// # oer_soc_espressif_family_interrupt_table::__fake_parts!();
    /// # oer_soc_espressif_family_interrupt_table::__fake_controller!();
    /// # pub fn on_timer(_: &mut TimerIrq) -> oer_soc_espressif_family_interrupt_table::Leaves { oer_soc_espressif_family_interrupt_table::Leaves::Over }
    /// oer_soc_espressif_family_interrupt_table::interrupt_table! {
    ///     lines: FAKE_LINES,
    ///     handler_attributes: [];
    ///     byte: [FakeByte];
    ///     contexts { radio: 3; }
    ///     timer: TimerToken = TimerIrq => on_timer, line 20, context radio, hart 0, Hardware;
    /// }
    /// // A router of the table of no entry.
    /// fn bind(router: &oer_soc_espressif_family_interrupt_table::Router<FakeController, 0, oer_soc_espressif_family_interrupt_table::NoBindings>) {
    ///     let (tokens, _) = oer_soc_espressif_family_interrupt_table::__tokens!();
    ///     let _ = router.bind(tokens.timer, TimerIrq::default());
    /// }
    /// ```
    ///
    /// An entry of another hart than the router's fails to compile too:
    ///
    /// ```compile_fail,E0271
    /// # oer_soc_espressif_family_interrupt_table::__fake_parts!();
    /// # oer_soc_espressif_family_interrupt_table::__fake_controller!();
    /// # pub fn on_timer(_: &mut TimerIrq) -> oer_soc_espressif_family_interrupt_table::Leaves { oer_soc_espressif_family_interrupt_table::Leaves::Over }
    /// oer_soc_espressif_family_interrupt_table::interrupt_table! {
    ///     lines: FAKE_LINES,
    ///     handler_attributes: [];
    ///     byte: [FakeByte];
    ///     contexts { radio: 3; }
    ///     timer: TimerToken = TimerIrq => on_timer, line 20, context radio, hart 1, Hardware;
    /// }
    /// // Hart zero's router.
    /// fn bind(router: &oer_soc_espressif_family_interrupt_table::Router<FakeController, 0, InterruptTable>) {
    ///     let (tokens, _) = oer_soc_espressif_family_interrupt_table::__tokens!();
    ///     let _ = router.bind(tokens.timer, TimerIrq::default());
    /// }
    /// # bind(&oer_soc_espressif_family_interrupt_table::Router::install(FakeController::<0>::new(), InterruptTable));
    /// ```
    ///
    /// Nothing refuses it: the token is the one right to its entry's cell. Nothing is
    /// written to the controller, so an entry is bound at any time.
    pub fn bind<E: Entry<Table = T, Byte = C::Byte>>(&self, token: E, part: E::Part) -> Line<E> {
        bind::<E, C, H>(self.controller.bytes(), token, part)
    }

    /// The pend and the control of level task `E`'s line, which the install wrote as a
    /// task's and left closed. The line's enable and pending bytes go to the one
    /// holder of the control: the token is used up.
    pub fn bind_task_line<E: crate::TaskEntry + Entry<Table = T>>(
        &self,
        _token: E,
    ) -> (crate::TaskBound<E>, C::TaskPend, C::TaskControl)
    where
        C: crate::TaskController<H>,
    {
        const {
            if !matches!(E::CLASS, crate::Class::LevelTask) {
                panic!("a task line is a level task's")
            }
            if !E::HART.is(OnHart::<H>::HART) {
                panic!("the entry belongs to the router's hart")
            }
        };
        let (pend, control) = self.controller.task_line(line_of::<E, C>());
        (crate::TaskBound::new(), pend, control)
    }

    /// The hart this router writes.
    pub const fn hart(&self) -> HartId {
        OnHart::<H>::HART
    }
}
