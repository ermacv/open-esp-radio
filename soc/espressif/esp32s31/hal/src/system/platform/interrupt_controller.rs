//! Each hart's interrupt controller: its interrupt-matrix bank and its own
//! CLIC, which the interrupt table's router
//! (`oer_soc_espressif_family_interrupt_table::Router`) writes through the typed blocks.
//!
//! The CLIC is context-relative: every hart reaches its own controller at
//! the same address (SOURCE: `HW1_S31_CLIC_20261026` and
//! `ESP_IDF_4D59230D_S31_CLIC`), and the PAC claims its parts once per hart.
//! The root pairs each hart's CLIC parts with that hart's route bank in one
//! [`InterruptGrant`], once per hart: hart 0's in [`InterruptBlocks`], hart
//! 1's in the secondary launch permit, which the launch hands to hart 1.
//! A grant is inert: only [`InterruptGrant::into_controller`], for the proof
//! of the grant's own hart, makes its [`InterruptController`], which cannot leave
//! that hart (`!Send`). The staged runtime calls it in each hart's handoff,
//! so each hart has one controller and one router.
//!
//! Each method of [`Controller`] reads or read-modify-writes one register: a
//! route keeps its source's `PASS_LEVEL` field and the reserved bits of its
//! word; a line is four byte registers (pending, enable, attribute and
//! control: SOURCE `ESP_IDF_4D59230D_S31_CLIC` lines 113-160 and
//! `HW_S31_CLIC_LINE_BYTES_20261119`), each changed by its own byte access,
//! so a change of one never writes another, and the attribute byte keeps
//! its privilege mode. The pending and the enable bytes are each hart's
//! shared blocks of stored images (`ClicPending`, `ClicEnables`, in their
//! static places): the controller clears a pending byte and
//! disables a line by storing the line's whole byte, and reads none back: what
//! it stored it holds. It enables none: a line's enable byte ([`EnableByte`]) is the
//! right to its handler, which the router gives. A source
//! and a line are the controller's own values ([`Source`], [`Line`]), made
//! for each of the bank's sources and the CLIC's lines in a constant, so no
//! write converts a number or refuses one.
//!
//! A fatal path of hart 0 observes hart 0's routes and lines as they are
//! ([`fatal_view`]): the root publishes the observers of the route and line
//! words once, and only a fatal path that stopped the other hart
//! ([`StopTheWorld`]) reads them, without writing. Hart 1's routes have no
//! claimed observer and its CLIC is reachable only from hart 1, so a fatal
//! path of hart 1 gets no view.

use oer_portable_machine_riscv::OnHart;
use oer_soc_espressif_esp32s31_pac::{
    clic::{self, Clic, ClicEnables, ClicObserver, ClicPending},
    instances,
    interrupt_core::{self, InterruptCore0, InterruptCore0Observer, InterruptCore1},
};
use oer_soc_espressif_family_interrupt_table::{Controller, LineBytes};

/// A source of the interrupt matrix: its route word's index.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Source(Index<{ interrupt_core::route::COUNT }>);

/// A line of the hart's CLIC: the index of its four byte registers, and its
/// number as a route's `MAP` value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Line {
    ctrl: Index<{ clic::ip::COUNT }>,
    map: U32<6>,
}

/// Every source, source `n` at `n`.
const SOURCES: [Source; interrupt_core::route::COUNT] = {
    let mut sources = [Source(Index::constant::<0>()); interrupt_core::route::COUNT];
    let mut rest: &mut [Source] = &mut sources;
    let mut number = 0;
    while let [source, tail @ ..] = rest {
        *source = match Index::new(number) {
            Ok(index) => Source(index),
            Err(_) => panic!("the source lies inside the matrix"),
        };
        rest = tail;
        number += 1;
    }
    sources
};

/// Every line, line `n` at `n`; a route's `MAP` holds each line's number.
const LINES: [Line; clic::ip::COUNT] = {
    if clic::ip::COUNT != facts::LINES.count as usize {
        panic!("the register model and the chip facts name one number of lines");
    }
    let mut lines = [Line {
        ctrl: Index::constant::<0>(),
        map: U32::constant::<0>(),
    }; clic::ip::COUNT];
    let mut rest: &mut [Line] = &mut lines;
    let (mut number, mut map) = (0, 0);
    while let [line, tail @ ..] = rest {
        *line = match (Index::new(number), U32::new(map)) {
            (Ok(ctrl), Ok(map)) => Line { ctrl, map },
            _ => panic!("the line lies inside the CLIC and its number in MAP"),
        };
        rest = tail;
        number += 1;
        map += 1;
    }
    lines
};
use crate::system::root::rights::{PendingSources, RouteObserver, UnservedLines};
use oer_portable_machine_riscv::clic::{Control, LevelBits};
use oer_portable_memory_placement::{ClaimCell, OnceValue, Right};

use crate::system::cores::{StopTheWorld, key};
use core::sync::atomic::{AtomicU32, Ordering};
use oer_portable_machine_mmio::{At, Placement, SourceNumber};
use oer_portable_values_bounded::Index;
use oer_portable_values_bounded::bits::U32;

/// The 32-bit words that hold a bit per interrupt matrix source, from the
/// register model's `interrupt-sources`.
pub use oer_soc_espressif_esp32s31_pac::INTERRUPT_SOURCE_WORDS as SOURCE_WORDS;

/// Controller geometry generated from the chip facts, shared with runtime
/// vector generation. Lines below `LINES.first` are reserved core-local inputs.
pub mod facts {
    include!(concat!(env!("OUT_DIR"), "/interrupts.rs"));
}

/// The interrupt matrix's blocks, split from the root: hart 0's grant.
/// Hart 1's route bank and CLIC parts belong to the root's secondary launch
/// permit ([`LaunchPermit`](crate::system::cores::LaunchPermit)). Every hart's
/// pending sources are published for every context ([`is_pending`]).
#[must_use = "dropping the interrupt grant permanently loses the routes and lines"]
pub struct InterruptBlocks {
    /// The grant of hart 0, the hart stage two runs on.
    pub grant: Hart0Grant,
}

/// The interrupt matrix's parts as the root splits them: hart 0's route
/// bank and route observer, hart 0's CLIC parts and every hart's pending
/// sources. Hart 1's CLIC parts go to the launch permit.
pub(crate) struct MatrixParts {
    pub(crate) clic: Clic,
    pub(crate) clic_observer: ClicObserver,
    /// Hart 0's pending bytes, in their static place.
    pub(crate) clic_pending: &'static ClicPending<0>,
    /// Hart 0's enable bytes, in their static place.
    pub(crate) clic_enables: &'static ClicEnables<0>,
    pub(crate) interrupt_core0: InterruptCore0,
    pub(crate) interrupt_core0_observer: InterruptCore0Observer,
    pub(crate) interrupt_core0_status:
        oer_soc_espressif_esp32s31_pac::interrupt_core::InterruptCore0Status,
    pub(crate) interrupt_core1_status:
        oer_soc_espressif_esp32s31_pac::interrupt_core::InterruptCore1Status,
    pub(crate) pending_right: Right<PendingSources>,
    pub(crate) observer_right: Right<RouteObserver>,
    pub(crate) unserved_right: Right<UnservedLines>,
    /// Hart 1's enable bytes, for the entry of its lines without a row alone.
    pub(crate) clic_enables1: &'static ClicEnables<1>,
}

/// Every hart's read-only pending sources, published once at partition split.
static PENDING: OnceValue<PendingBanks, Right<PendingSources>> = OnceValue::new();

/// Whether `source` is pending at the checked hart's bank;
/// `false` before the blocks are split or for a
/// source the bank does not have. Never waits.
pub fn is_pending(hart: crate::system::platform::Hart, source: SourceNumber) -> bool {
    PENDING
        .get()
        .is_some_and(|pending| pending.is_pending(hart, source))
}

/// Each hart's enable bytes, for the entry of its lines without a row.
#[cfg_attr(
    not(target_arch = "riscv32"),
    expect(dead_code, reason = "an interrupt's entry alone stores them")
)]
struct Enables(&'static ClicEnables<0>, &'static ClicEnables<1>);

static ENABLES: OnceValue<Enables, Right<UnservedLines>> = OnceValue::new();

/// The lines of one hart that raised an interrupt though the image's table has no row for
/// them, one bit a line.
struct Unserved([AtomicU32; LINE_WORDS]);
/// The words of a bit a line.
const LINE_WORDS: usize = clic::ip::COUNT.wrapping_add(31) / 32;

impl Unserved {
    const fn new() -> Self {
        Self([const { AtomicU32::new(0) }; LINE_WORDS])
    }

    /// Mark `line`.
    #[cfg(any(test, target_arch = "riscv32"))]
    #[inline(always)]
    fn mark(&self, line: Index<{ clic::ip::COUNT }>) {
        if let Some(word) = self.0.get(line.get() / 32) {
            // ORDERING: Relaxed: a bit says itself alone.
            word.fetch_or(1 << (line.get() % 32), Ordering::Relaxed);
        }
    }

    fn lines(&self) -> impl Iterator<Item = u8> + '_ {
        (0_u8..clic::ip::COUNT as u8).filter(|line| {
            self.0.get(usize::from(*line / 32)).is_some_and(|word| {
                // ORDERING: Relaxed: as in `mark`.
                word.load(Ordering::Relaxed) & 1 << (line % 32) != 0
            })
        })
    }
}

static UNSERVED: [Unserved; crate::system::platform::HARTS] =
    [const { Unserved::new() }; crate::system::platform::HARTS];

/// Close the line of this hart whose interrupt the code runs in, and mark it for
/// [`unserved`]: what the one entry of the lines without a row does. The line stays closed,
/// since no code has a right to it. Outside an interrupt it does nothing.
#[cfg(target_arch = "riscv32")]
#[inline(always)]
pub fn close_unserved() {
    use oer_portable_machine_riscv::{clic::line_of_cause, read_mcause};
    let Some(Ok(line)) = line_of_cause(read_mcause()).map(Index::new) else {
        return;
    };
    // The root published them before a hart unmasked its first interrupt.
    let Some(Enables(hart0, hart1)) = ENABLES.get() else {
        return;
    };
    let hart = if let Ok(hart) = OnHart::<0>::check() {
        hart0.disable_line(line, &hart);
        crate::system::platform::Hart::H0
    } else if let Ok(hart) = OnHart::<1>::check() {
        hart1.disable_line(line, &hart);
        crate::system::platform::Hart::H1
    } else {
        return;
    };
    hart.at(&UNSERVED).mark(line);
}

/// The lines of `hart` that raised an interrupt since the chip's reset though the image's
/// table has no row for them: what no hardware of ours must do. Each was closed at its first
/// entry. For the diagnostics of whoever asks.
pub fn unserved(hart: crate::system::platform::Hart) -> impl Iterator<Item = u8> {
    hart.at(&UNSERVED).lines()
}

trait PendingStatus {
    fn word(&self, word: u16) -> Option<u32>;
}

macro_rules! pending_status {
    ($status:ident) => {
        impl<P: Placement> PendingStatus
            for oer_soc_espressif_esp32s31_pac::interrupt_core::$status<P>
        {
            fn word(&self, word: u16) -> Option<u32> {
                Some(match word {
                    0 => self.read_int_status_reg_0().int_status_0(),
                    1 => self.read_int_status_reg_1().int_status_1(),
                    2 => self.read_int_status_reg_2().int_status_2(),
                    3 => self.read_int_status_reg_3().int_status_3(),
                    4 => self.read_int_status_reg_4().int_status_4(),
                    5 => self.read_int_status_reg_5().int_status_5().get(),
                    _ => return None,
                })
            }
        }
    };
}

include!(concat!(env!("OUT_DIR"), "/pending.rs"));

#[cfg(test)]
mod tests;

/// Whether `source` is pending in `status`: source `32 * n + k` is bit `k`
/// of the bank's status word `n`.
///
/// SOURCE: ESP-IDF 4d80c1b2 `interrupt_core0_reg.h`
/// (`INTERRUPT_CORE0_INT_STATUS_REG_0..5`: sources 0 to 168, one bit each).
fn pending_in(status: &impl PendingStatus, source: SourceNumber) -> bool {
    let source = source.get();
    status
        .word(source / 32)
        .is_some_and(|word| word & (1 << (source % 32)) != 0)
}

impl InterruptBlocks {
    /// Split the root's partition on the boot hart, the only hart stage two
    /// runs on before a launch: give hart 0's CLIC [`facts::LEVEL_BITS`]
    /// level bits, keeping its other configuration fields, and publish every
    /// hart's pending sources and the observers of hart 0's routes and lines
    /// for a fatal path. Every route and line stays as it is until the
    /// router installs the controller.
    pub(crate) fn new(peripherals: MatrixParts) -> Self {
        let pending = take_pending!(peripherals);
        let MatrixParts {
            clic,
            mut clic_observer,
            clic_pending,
            clic_enables,
            interrupt_core0,
            interrupt_core0_observer,
            pending_right,
            observer_right,
            unserved_right,
            clic_enables1,
            ..
        } = peripherals;
        PENDING.fill(pending_right, pending);
        ENABLES.fill(unserved_right, Enables(clic_enables, clic_enables1));
        set_level_bits(&mut clic_observer);
        OBSERVER.fill(
            observer_right,
            Observer {
                routes: interrupt_core0_observer,
                lines: clic_observer,
            },
        );
        Self {
            grant: InterruptGrant::new(
                Hart0Routes::new(interrupt_core0),
                clic,
                None,
                HartLines::new(clic_pending, clic_enables),
            ),
        }
    }
}

/// Give the CLIC [`facts::LEVEL_BITS`] level bits, keeping its other configuration
/// fields.
fn set_level_bits<C: Placement>(config: &mut ClicObserver<C>) {
    config.modify_int_config(|config| {
        config.set_mnlbits(U32::constant::<{ facts::LEVEL_BITS as u32 }>());
    });
}

/// The level bits the CLIC holds.
fn level_bits<C: Placement>(config: &ClicObserver<C>) -> u8 {
    // MNLBITS is four bits wide.
    config.read_int_config().mnlbits().get() as u8
}

/// Hart 0's route and line observers, published once by
/// [`InterruptBlocks::new`] and held for good by the first fatal path that
/// reads them.
static OBSERVER: ClaimCell<Observer, Right<RouteObserver>> = ClaimCell::new();

/// The observers of hart 0's route words and of the CLIC's line words.
struct Observer<M: Placement = At<instances::InterruptCore0>, C: Placement = At<instances::Clic>> {
    routes: InterruptCore0Observer<M>,
    lines: ClicObserver<C>,
}

/// Hart 0's routes and lines as a fatal path reads them: what the hardware
/// holds, not what the image's table declares.
pub struct InterruptView<
    'a,
    M: Placement = At<instances::InterruptCore0>,
    C: Placement = At<instances::Clic>,
> {
    observer: &'a Observer<M, C>,
}

impl<M: Placement, C: Placement> InterruptView<'_, M, C> {
    /// The line `source` is routed to; `None` when it is routed nowhere or
    /// is no source of the bank.
    pub fn routed(&self, source: SourceNumber) -> Option<u8> {
        let index = Index::new(usize::from(source.get())).ok()?;
        // MAP is six bits wide.
        let line = self.observer.routes.read_route(index).map().get() as u8;
        (line != 0).then_some(line)
    }

    /// The word of `line`, for the fatal path's record: its pending,
    /// enable, attribute and control bytes as the hardware has them; `None`
    /// for a line past the CLIC's.
    pub fn line(&self, line: u8) -> Option<u32> {
        let index = Index::new(usize::from(line)).ok()?;
        Some(line_record(&self.observer.lines, index))
    }

    /// The level bits the CLIC holds.
    pub fn level_bits(&self) -> u8 {
        level_bits(&self.observer.lines)
    }
}

/// Read hart 0's routes and lines in hart 0's fatal path (`stop`): the
/// other hart stopped and the image's router writes no more, so the words
/// hold what the hardware dispatches. The view only reads. `None` before
/// the root published the observers, when another hart's fatal path holds
/// them, or in a fatal path of another hart: hart 0's line words are
/// reachable only from hart 0, and no other hart's route observer is
/// claimed.
pub fn fatal_view<R>(
    stop: &StopTheWorld<'_>,
    observe: impl FnOnce(&InterruptView<'_>) -> R,
) -> Option<R> {
    if stop.hart() != crate::system::platform::BOOT_HART {
        return None;
    }
    OBSERVER
        .hold(key(stop.hart()), |observer| {
            observe(&InterruptView { observer })
        })
        .ok()
        .map(|held| held.value)
}

/// Hart 0's route bank in the interrupt matrix, `INTERRUPT_CORE0`: the
/// HAL's holder of the PAC's owner.
pub struct Hart0Routes<M: Placement = At<instances::InterruptCore0>>(InterruptCore0<M>);

/// Hart 1's route bank in the interrupt matrix, `INTERRUPT_CORE1`: the
/// HAL's holder of the PAC's owner.
pub struct Hart1Routes<M: Placement = At<instances::InterruptCore1>>(InterruptCore1<M>);

impl<M: Placement> Hart0Routes<M> {
    /// Hold the root's hart 0 bank.
    pub(crate) const fn new(bank: InterruptCore0<M>) -> Self {
        Self(bank)
    }
}

impl<M: Placement> Hart1Routes<M> {
    /// Hold the root's hart 1 bank.
    pub(crate) const fn new(bank: InterruptCore1<M>) -> Self {
        Self(bank)
    }

    /// Order the accesses before this call against those after it.
    pub(crate) fn order(&self, fence: oer_portable_machine_mmio::Fence) {
        self.0.order(fence);
    }
}

/// A hart's route bank in the interrupt matrix: [`Hart0Routes`] for hart
/// 0, [`Hart1Routes`] for hart 1. Sealed: only those banks are.
pub trait RouteBank: sealed::Sealed {
    /// The hart whose routes the bank holds.
    const HART: u8;
    #[doc(hidden)]
    fn read_route(
        &self,
        index: Index<{ interrupt_core::route::COUNT }>,
    ) -> interrupt_core::route::R;
    #[doc(hidden)]
    fn modify_route(
        &mut self,
        index: Index<{ interrupt_core::route::COUNT }>,
        change: impl FnOnce(&mut interrupt_core::route::W),
    );
}

mod sealed {
    pub trait Sealed {}
    impl<M: oer_portable_machine_mmio::Placement> Sealed for super::Hart0Routes<M> {}
    impl<M: oer_portable_machine_mmio::Placement> Sealed for super::Hart1Routes<M> {}
}

macro_rules! route_bank {
    ($routes:ident, $bank:ident, $hart:literal) => {
        impl<M: Placement> RouteBank for $routes<M> {
            const HART: u8 = $hart;
            fn read_route(
                &self,
                index: Index<{ interrupt_core::route::COUNT }>,
            ) -> interrupt_core::route::R {
                $bank::read_route(&self.0, index)
            }
            fn modify_route(
                &mut self,
                index: Index<{ interrupt_core::route::COUNT }>,
                change: impl FnOnce(&mut interrupt_core::route::W),
            ) {
                $bank::modify_route(&mut self.0, index, change);
            }
        }
    };
}

route_bank!(Hart0Routes, InterruptCore0, 0);
route_bank!(Hart1Routes, InterruptCore1, 1);

/// Hart `H`'s CLIC pending and enable bytes in their static places: the
/// HAL's holder of the PAC's two owners.
pub struct HartLines<const H: u8> {
    pending: &'static ClicPending<H>,
    enables: &'static ClicEnables<H>,
}

impl<const H: u8> HartLines<H> {
    /// Hold the hart's pending and enable bytes in their static places.
    pub(crate) const fn new(
        pending: &'static ClicPending<H>,
        enables: &'static ClicEnables<H>,
    ) -> Self {
        Self { pending, enables }
    }
}

/// A hart's pending and enable bytes, as its controller stores them:
/// [`HartLines`] on the chip, or a host test's two owners over their memory.
/// Sealed: only a hart's line bytes are.
pub trait LineStores<const H: u8>:
    line_stores::Sealed + LineBytes<Line, Byte: Clone + Send + Sync + 'static>
{
    #[doc(hidden)]
    fn clear(&self, index: Index<{ clic::ip::COUNT }>, hart: &OnHart<H>);
    #[doc(hidden)]
    fn disable(&self, index: Index<{ clic::ip::COUNT }>, hart: &OnHart<H>);
}

mod line_stores {
    pub trait Sealed {}
    impl<const H: u8> Sealed for super::HartLines<H> {}
}

impl<const H: u8> LineBytes<Line> for HartLines<H> {
    type Byte = LineEnable<H>;
    fn byte(&self, line: Line) -> LineEnable<H> {
        EnableByte::new(self.enables, line.ctrl)
    }
}

impl<const H: u8> LineStores<H> for HartLines<H> {
    #[inline(always)]
    fn clear(&self, index: Index<{ clic::ip::COUNT }>, hart: &OnHart<H>) {
        self.pending.clear_line(index, hart);
    }
    #[inline(always)]
    fn disable(&self, index: Index<{ clic::ip::COUNT }>, hart: &OnHart<H>) {
        self.enables.disable_line(index, hart);
    }
}

/// A host test's line bytes: the PAC's two owners over their own memory.
#[cfg(test)]
pub(crate) struct HostLines<'a, const H: u8> {
    pub(crate) pending: ClicPending<H, oer_portable_machine_mmio::Host<'a>>,
    pub(crate) enables: ClicEnables<H, oer_portable_machine_mmio::Host<'a>>,
}

#[cfg(test)]
impl<'a, const H: u8> HostLines<'a, H> {
    /// The holder over `pending` and `enables`.
    pub(crate) fn host(
        pending: &'a mut [u32],
        enables: &'a mut [u32],
    ) -> Result<Self, oer_portable_machine_mmio::HostTooSmall> {
        Ok(Self {
            pending: ClicPending::host(pending)?,
            enables: ClicEnables::host(enables)?,
        })
    }
}

#[cfg(test)]
impl<const H: u8> line_stores::Sealed for HostLines<'_, H> {}

#[cfg(test)]
impl<const H: u8> LineBytes<Line> for HostLines<'_, H> {
    type Byte = tests::HostByte<H>;
    fn byte(&self, _: Line) -> tests::HostByte<H> {
        tests::HostByte
    }
}

#[cfg(test)]
impl<const H: u8> LineStores<H> for HostLines<'_, H> {
    fn clear(&self, index: Index<{ clic::ip::COUNT }>, hart: &OnHart<H>) {
        self.pending.clear_line(index, hart);
    }
    fn disable(&self, index: Index<{ clic::ip::COUNT }>, hart: &OnHart<H>) {
        self.enables.disable_line(index, hart);
    }
}

/// The enable byte of one line on hart `H`, its line fixed at the bind: two stores of
/// the whole byte, which read nothing
/// ([`LineByte`](oer_soc_espressif_family_interrupt_table::LineByte)). The CLIC enters no
/// line whose byte is zero.
///
/// SOURCE: `HW_S31_CLIC_LINE_BYTES_20261119` (a store of the byte changes no other). How
/// soon the CLIC follows the store is not measured, and nothing rests on it.
pub struct EnableByte<'b, const H: u8, P: Placement = At<instances::Clic>> {
    enables: &'b ClicEnables<H, P>,
    index: Index<{ clic::ip::COUNT }>,
}

/// The enable byte an image's interrupt table names.
pub type LineEnable<const H: u8> = EnableByte<'static, H>;

impl<const H: u8, P: Placement> Clone for EnableByte<'_, H, P> {
    fn clone(&self) -> Self {
        Self::new(self.enables, self.index)
    }
}

impl<'b, const H: u8, P: Placement> EnableByte<'b, H, P> {
    const fn new(enables: &'b ClicEnables<H, P>, index: Index<{ clic::ip::COUNT }>) -> Self {
        Self { enables, index }
    }
    #[inline(always)]
    fn store_open(&self, hart: &OnHart<H>) {
        self.enables.enable_line(self.index, hart);
    }
    #[inline(always)]
    fn store_closed(&self, hart: &OnHart<H>) {
        self.enables.disable_line(self.index, hart);
    }
}

impl<const H: u8> oer_soc_espressif_family_interrupt_table::LineByte<H> for LineEnable<H> {
    #[inline(always)]
    fn open(&self, hart: &OnHart<H>) {
        self.store_open(hart);
    }
    #[inline(always)]
    fn close(&self, hart: &OnHart<H>) {
        self.store_closed(hart);
    }
}

/// One hart's interrupt grant: its route bank, its own CLIC's parts and
/// its pending bytes, which the root pairs once per hart. Inert: it reads
/// and writes nothing until [`into_controller`](Self::into_controller), which
/// asks for the proof that the code runs on its hart.
#[must_use = "dropping the grant permanently loses the hart's routes and lines"]
pub struct InterruptGrant<
    B: RouteBank,
    const H: u8,
    C: Placement = At<instances::Clic>,
    P: LineStores<H> = HartLines<H>,
> {
    bank: B,
    lines: Clic<C>,
    /// The hart's level-bits writer, when its controller sets them: hart
    /// 1's. Hart 0's are set when the root splits the partition, where its
    /// observer is published for hart 0's fatal path.
    config: Option<ClicObserver<C>>,
    bytes: P,
}

impl<B: RouteBank, const H: u8, C: Placement, P: LineStores<H>> InterruptGrant<B, H, C, P> {
    /// The root's pairing of a hart's bank with that hart's CLIC parts and
    /// pending bytes.
    pub(crate) const fn new(
        bank: B,
        lines: Clic<C>,
        config: Option<ClicObserver<C>>,
        bytes: P,
    ) -> Self {
        const {
            if B::HART != H {
                panic!("a grant pairs a hart's bank with that hart's lines")
            }
        };
        Self {
            bank,
            lines,
            config,
            bytes,
        }
    }

    /// The grant's bank, before its hart's controller exists: the launch
    /// disconnects the bank's routes before it releases the hart.
    pub(crate) fn bank(&mut self) -> &mut B {
        &mut self.bank
    }

    /// Make the hart's controller with the proof that this code runs on
    /// it: give its CLIC [`facts::LEVEL_BITS`] level bits when the grant
    /// holds its writer, and own the bank and the CLIC's lines. Every route
    /// and line stays as it is until the router installs the controller.
    pub fn into_controller(self, hart: OnHart<H>) -> InterruptController<B, H, C, P> {
        let Self {
            bank,
            lines,
            mut config,
            bytes,
        } = self;
        if let Some(config) = config.as_mut() {
            set_level_bits(config);
        }
        InterruptController {
            matrix: bank,
            clic: lines,
            _config: config,
            bytes,
            hart,
        }
    }
}

impl<B: RouteBank, const H: u8, C: Placement> InterruptGrant<B, H, C> {
    /// The hart's rows of table `T`, for who binds them before the hart has its
    /// controller, or from another hart: a bind writes no register.
    pub(crate) fn rows<T: oer_soc_espressif_family_interrupt_table::Table>(
        &self,
    ) -> oer_soc_espressif_family_interrupt_table::Rows<InterruptController<B, H, C>, H, T> {
        oer_soc_espressif_family_interrupt_table::Rows::new(HartLines::new(
            self.bytes.pending,
            self.bytes.enables,
        ))
    }

    /// The hart's pend lines, over the pending bytes the grant holds for
    /// its controller.
    pub(crate) const fn pend_lines(&self) -> PendLines<'static, H> {
        PendLines::new(self.bytes.pending)
    }
}

/// Hart `H`'s pend lines: the one thing it does is give the pend handle of
/// a line fixed at build ([`LinePend`]). It holds the hart's pending bytes
/// and gives no clear, no index made at run time and no access to them: a
/// clear is the controller's, when it writes a task's line, and its control's.
///
/// ```
/// use oer_soc_espressif_esp32s31_hal::system::platform::{LinePend, PendLines};
/// fn keeper(lines: &PendLines<'static, 0>) -> LinePend<'static, 0, 34> {
///     lines.line()
/// }
/// # let _: fn(_) -> _ = keeper;
/// ```
///
/// A line the CLIC has not does not build:
///
/// ```compile_fail,E0080
/// use oer_soc_espressif_esp32s31_hal::system::platform::{LinePend, PendLines};
/// fn past(lines: &PendLines<'static, 0>) -> LinePend<'static, 0, 48> {
///     lines.line()
/// }
/// # let past: fn(_) -> _ = past;
/// # core::hint::black_box(past);
/// ```
pub struct PendLines<'b, const H: u8, P: Placement = At<instances::Clic>> {
    bytes: &'b ClicPending<H, P>,
}

impl<'b, const H: u8, P: Placement> PendLines<'b, H, P> {
    /// The pend lines over hart `H`'s pending bytes (on the chip, in their
    /// static place).
    pub(crate) const fn new(bytes: &'b ClicPending<H, P>) -> Self {
        Self { bytes }
    }

    /// The pend handle of line `LINE` on hart `H`.
    pub const fn line<const LINE: u8>(&self) -> LinePend<'b, H, LINE, P> {
        LinePend::new(self.bytes)
    }
}

/// The handle of one line's pending byte on hart `H`, the line fixed at
/// build: a level task's raisers pend its line through it, and it reaches
/// no other line
/// ([`PendLine`](oer_soc_espressif_family_interrupt_table::PendLine)).
/// The hart's [`PendLines`] give it; outside the HAL a line is pended
/// through the task's `Pend`.
pub struct LinePend<'b, const H: u8, const LINE: u8, P: Placement = At<instances::Clic>> {
    bytes: &'b ClicPending<H, P>,
}

impl<'b, const H: u8, const LINE: u8, P: Placement> LinePend<'b, H, LINE, P> {
    /// Line `LINE`'s element of the pending bytes, made at build.
    const INDEX: Index<{ clic::ip::COUNT }> = match Index::new(LINE as usize) {
        Ok(index) => index,
        Err(_) => panic!("a line's pending byte lies in the CLIC"),
    };

    /// The handle of line `LINE` in hart `H`'s pending bytes.
    pub(crate) const fn new(bytes: &'b ClicPending<H, P>) -> Self {
        let _index = Self::INDEX;
        Self { bytes }
    }

    /// Store line `LINE`'s pending byte as pended, on hart `H`'s copy.
    #[inline(always)]
    pub(crate) fn pend(&self, hart: &OnHart<H>) {
        self.bytes.pend_line(Self::INDEX, hart);
    }
}

impl<const H: u8, const LINE: u8, P: Placement>
    oer_soc_espressif_family_interrupt_table::PendLine<H> for LinePend<'_, H, LINE, P>
where
    ClicPending<H, P>: Sync,
{
    const LINE: u8 = LINE;

    #[inline(always)]
    fn pend(&self, hart: &OnHart<H>) {
        Self::pend(self, hart);
    }
}

/// One hart's interrupt-matrix bank and that hart's own CLIC, the router's
/// [`Controller`]: hart 0's by default ([`Hart0Routes`]), hart 1's over
/// [`Hart1Routes`] ([`Hart1Controller`]). It holds the proof of its hart
/// and stays on it (`!Send`).
///
/// ```compile_fail
/// fn send<T: Send>() {}
/// send::<oer_soc_espressif_esp32s31_hal::system::platform::InterruptController>();
/// ```
#[must_use = "dropping the interrupt controller permanently loses the routes and lines"]
pub struct InterruptController<
    B: RouteBank = Hart0Routes,
    const H: u8 = 0,
    C: Placement = At<instances::Clic>,
    P: LineStores<H> = HartLines<H>,
> {
    matrix: B,
    clic: Clic<C>,
    /// Hart 1's level-bits writer, retained once it set them.
    _config: Option<ClicObserver<C>>,
    /// The hart's pending and enable bytes, which the controller stores.
    bytes: P,
    /// The proof that the controller runs on hart `H`: the CLIC words
    /// reach the running hart's own controller.
    hart: OnHart<H>,
}

/// Hart 1's controller.
pub type Hart1Controller = InterruptController<Hart1Routes, 1>;
/// Hart 0's grant.
pub type Hart0Grant = InterruptGrant<Hart0Routes, 0>;
/// Hart 1's grant, over its bank's, its CLIC's and its pending bytes'
/// placements.
pub type Hart1Grant<M = At<instances::InterruptCore1>, K = At<instances::Clic>, G = HartLines<1>> =
    InterruptGrant<Hart1Routes<M>, 1, K, G>;

impl<B: RouteBank, const H: u8, C: Placement, P: LineStores<H>> Controller
    for InterruptController<B, H, C, P>
{
    type Source = Source;
    type Line = Line;
    const SOURCES: &'static [Source] = &SOURCES;
    const LINES: &'static [Line] = &LINES;
    const LEVEL_BITS: LevelBits = LevelBits::constant::<{ facts::LEVEL_BITS }>();

    const HART: u8 = H;

    fn route(&mut self, source: Source, line: Line) {
        RouteBank::modify_route(&mut self.matrix, source.0, |route| {
            route.set_map(line.map);
        });
    }

    fn silence(&mut self, source: Source) {
        RouteBank::modify_route(&mut self.matrix, source.0, |route| {
            route.set_map(interrupt_core::route::Map::Disconnected.into());
        });
    }

    type Byte = P::Byte;
    type Bytes = P;

    fn bytes(&self) -> &P {
        &self.bytes
    }

    fn wire(&mut self, line: Line, control: Control) {
        self.write_line(line, LineWrite::Routed(control));
    }

    fn wire_task(&mut self, line: Line, control: Control) {
        self.write_line(line, LineWrite::Task(control));
    }

    fn disable(&mut self, line: Line) {
        self.write_line(line, LineWrite::Disable);
    }
}

/// One task line's pend on hart `H`, its line fixed at the bind: the store
/// of its pending byte pended, shared by the line's raisers and a level
/// waker's slot ([`oer_soc_espressif_family_interrupt_table::TaskLinePend`]).
#[derive(Clone)]
pub struct TaskPend<const H: u8> {
    pending: &'static ClicPending<H>,
    index: Index<{ clic::ip::COUNT }>,
}

impl<const H: u8> oer_soc_espressif_family_interrupt_table::TaskLinePend<H> for TaskPend<H>
where
    ClicPending<H>: Sync,
{
    #[inline(always)]
    fn pend(&self, hart: &OnHart<H>) {
        self.pending.pend_line(self.index, hart);
    }
}

/// One task line's control on hart `H`, its line fixed at the bind: the
/// stores of its enable and pending bytes its one holder makes, given once
/// by the bind ([`oer_soc_espressif_family_interrupt_table::TaskLineControl`]).
pub struct TaskControl<const H: u8> {
    pending: &'static ClicPending<H>,
    enables: &'static ClicEnables<H>,
    index: Index<{ clic::ip::COUNT }>,
}

#[expect(unsafe_code, reason = "a task line's stores are its trait's contract")]
// SAFETY: `disable` stores zero in the line's own enable byte, and the CLIC
// enters no line whose byte is zero; the byte's other writer is the install, which
// ran before this control was given. The store is a device access of the hart
// that takes the line's entries, in order with the pending byte's `clear` after
// it. How soon the CLIC follows the store is not measured: a pending byte's
// store entered its line later than the next instruction.
// SOURCE: `HW_S31_CLIC_LINE_BYTES_20261119` (a store of the byte changes no
// other; the delay).
unsafe impl<const H: u8> oer_soc_espressif_family_interrupt_table::TaskLineControl<H>
    for TaskControl<H>
{
    #[inline(always)]
    fn enable(&mut self, hart: &OnHart<H>) {
        self.enables.enable_line(self.index, hart);
    }
    #[inline(always)]
    fn disable(&mut self, hart: &OnHart<H>) {
        self.enables.disable_line(self.index, hart);
    }
    #[inline(always)]
    fn clear(&mut self, hart: &OnHart<H>) {
        self.pending.clear_line(self.index, hart);
    }
}

#[expect(unsafe_code, reason = "a task line's stores are its trait's contract")]
// SAFETY: the install stored the line's enable byte zero before `write_line` wrote it as a
// task's, which stores no enable byte, and the control is that line's index's.
// The router gives each line to one entry, so no other right to it is made.
unsafe impl<B: RouteBank, const H: u8, C: Placement>
    oer_soc_espressif_family_interrupt_table::TaskController<H>
    for InterruptController<B, H, C, HartLines<H>>
where
    ClicPending<H>: Sync,
{
    type TaskPend = TaskPend<H>;
    type TaskControl = TaskControl<H>;

    fn task_line(&self, line: Line) -> (TaskPend<H>, TaskControl<H>) {
        (
            TaskPend {
                pending: self.bytes.pending,
                index: line.ctrl,
            },
            TaskControl {
                pending: self.bytes.pending,
                enables: self.bytes.enables,
                index: line.ctrl,
            },
        )
    }
}

/// What a line write leaves: the line disabled, or closed as it was, wired for its
/// routed source at a control byte or as a level task's at one.
#[derive(Clone, Copy, Debug)]
enum LineWrite {
    Disable,
    Routed(Control),
    Task(Control),
}

/// The trigger of a line whose source is routed to it: level, its
/// pending bit following the source.
///
/// SOURCE: `ESP_HAL_1F646C5_CLIC_LEVEL_LINES` in the register model.
const ROUTED_TRIGGER: clic::attr::Trig = clic::attr::Trig::PositiveLevel;

/// The trigger of a level task's line: positive edge, the one trigger whose
/// pending bit is software's, so that its raisers pend it and the vectored
/// entry clears it.
///
/// SOURCE: `HW1_S31_CLIC_20261026` (a software-set positive-edge pending bit
/// vectored once and read clear after the entry);
/// `HW_S31_CLIC_LEVELS_SOFTWARE_PEND_20261118` and
/// `HW_S31_CLIC_LINE_BYTES_20261119` (line 34 bound positive-edge, its
/// pending bit cleared before its enable, entered once a pend).
const TASK_TRIGGER: clic::attr::Trig = clic::attr::Trig::PositiveEdge;

/// A line's four byte registers as they read, for a fatal path's record: byte `n`
/// of the word is the line's byte register `n`.
fn line_record<P: Placement>(clic: &ClicObserver<P>, index: Index<{ clic::ip::COUNT }>) -> u32 {
    let byte =
        |record: u32| oer_portable_values_bounded::bits::U8::<8>::field_u32::<0>(record).get();
    u32::from_le_bytes([
        byte(clic.read_ip(index).record_word()),
        byte(clic.read_ie(index).record_word()),
        byte(clic.read_attr(index).record_word()),
        byte(clic.read_ctl(index).record_word()),
    ])
}

/// One write of a line's wiring or take-down, each to one byte register.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LineStep {
    /// The enable byte off.
    EnableOff,
    /// The attribute byte (vectored or not, the trigger) and the level
    /// byte.
    AttributesAndLevel {
        vectoring: clic::attr::Shv,
        trigger: clic::attr::Trig,
        control: Control,
    },
    /// The pending byte cleared: only of a level task's line, whose trigger
    /// is already an edge.
    PendingClear,
}

/// A line's wiring and take-down, one byte a step, in order. The take-down: the enable
/// off first, whatever it was, then the attributes and the level of a line without a row:
/// vectored as every line, so that the hart's table alone says who is entered, and of the
/// lowest level, so that it holds off no handler. The wiring, of a line that is off: the attributes (vectored,
/// the trigger) and the level. It leaves the line off, whose enable byte is its right's
/// holder's, so a line is never enabled with another level or trigger than its row's.
///
/// A routed line is level-triggered
/// ([`ROUTED_TRIGGER`]): its pending byte follows its source and is not the
/// router's, so neither its wiring nor the take-down reads or writes it. A
/// level task's line is edge-triggered ([`TASK_TRIGGER`]): its pending byte
/// is software's, and its wiring clears it after the trigger is an edge, so the line
/// enters for its raisers' pends alone.
///
/// SOURCE: ESP-IDF 4d80c1b2 `components/soc/esp32s31/include/soc/clic_reg.h`
/// `:113-160` (the four byte registers); `HW_S31_CLIC_LINE_BYTES_20261119`
/// (a store of one byte changes it and no other).
fn line_steps(write: LineWrite) -> [Option<LineStep>; 2] {
    match write {
        LineWrite::Routed(control) => [
            Some(LineStep::AttributesAndLevel {
                vectoring: clic::attr::Shv::Vectored,
                trigger: ROUTED_TRIGGER,
                control,
            }),
            None,
        ],
        LineWrite::Task(control) => [
            Some(LineStep::AttributesAndLevel {
                vectoring: clic::attr::Shv::Vectored,
                trigger: TASK_TRIGGER,
                control,
            }),
            Some(LineStep::PendingClear),
        ],
        LineWrite::Disable => [
            Some(LineStep::EnableOff),
            Some(LineStep::AttributesAndLevel {
                vectoring: clic::attr::Shv::Vectored,
                trigger: ROUTED_TRIGGER,
                control: Control::level::<1, { facts::LEVEL_BITS }>(),
            }),
        ],
    }
}

impl<B: RouteBank, const H: u8, C: Placement, P: LineStores<H>> InterruptController<B, H, C, P> {
    /// The line's wiring or take-down ([`line_steps`]), each step one byte.
    fn write_line(&mut self, line: Line, write: LineWrite) {
        let index = line.ctrl;
        for step in line_steps(write).into_iter().flatten() {
            match step {
                LineStep::EnableOff => self.bytes.disable(index, &self.hart),
                LineStep::AttributesAndLevel {
                    vectoring,
                    trigger,
                    control,
                } => {
                    self.clic.modify_attr(index, |byte| {
                        byte.set_shv(vectoring).set_trig(trigger);
                    });
                    self.clic.modify_ctl(index, |byte| {
                        byte.set_ctl(control.byte());
                    });
                }
                LineStep::PendingClear => self.bytes.clear(index, &self.hart),
            }
        }
    }
}
