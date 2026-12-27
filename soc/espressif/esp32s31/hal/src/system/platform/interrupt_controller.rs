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

use oer_portable_machine_riscv::OnHart;
use oer_soc_espressif_esp32s31_pac::{
    clic::{self, Clic, ClicEnables, ClicObserver, ClicPending, ClicPendingOther},
    instances,
    interrupt_core::{self, InterruptCore0, InterruptCore1},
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
use crate::system::root::rights::{PendingSources, UnservedLines};
use oer_portable_machine_riscv::clic::{Control, LevelBits};
use oer_portable_memory_placement::{OnceValue, Right};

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
/// bank, hart 0's CLIC parts and every hart's pending
/// sources. Hart 1's CLIC parts go to the launch permit.
pub(crate) struct MatrixParts {
    pub(crate) clic: Clic,
    pub(crate) clic_observer: ClicObserver,
    /// Hart 0's pending bytes, in their static place.
    pub(crate) clic_pending: &'static Hart0Pending,
    /// Hart 0's enable bytes, in their static place.
    pub(crate) clic_enables: &'static ClicEnables<0>,
    pub(crate) interrupt_core0: InterruptCore0,
    pub(crate) interrupt_core0_status:
        oer_soc_espressif_esp32s31_pac::interrupt_core::InterruptCore0Status,
    pub(crate) interrupt_core1_status:
        oer_soc_espressif_esp32s31_pac::interrupt_core::InterruptCore1Status,
    pub(crate) pending_right: Right<PendingSources>,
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

/// The lines of one hart that raised an interrupt though nobody serves them, one bit a line:
/// the image's table has no row for them, or nobody bound the row.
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

    fn lines(&self) -> impl Iterator<Item = Index<{ clic::ip::COUNT }>> + '_ {
        Index::every().filter(|line| {
            self.0.get(line.get() / 32).is_some_and(|word| {
                // ORDERING: Relaxed: as in `mark`.
                word.load(Ordering::Relaxed) & 1 << (line.get() % 32) != 0
            })
        })
    }
}

static UNSERVED: [Unserved; crate::system::platform::HARTS] =
    [const { Unserved::new() }; crate::system::platform::HARTS];

/// Close the line whose interrupt was `entered`, and mark it for [`unserved`]: what the one
/// entry of the lines without a row does. The line stays closed, since no code has a right to
/// it. The port alone hands it on.
#[cfg(target_arch = "riscv32")]
#[inline(always)]
pub(crate) fn close_unserved(entered: &oer_soc_espressif_family_interrupt_table::Unserved<'_>) {
    if let Some(Ok(line)) = entered.line().map(|line| Index::new(line.get())) {
        close_and_mark(line);
    }
}

/// Close `line` of the hart the code runs on, by that hart's own enable bytes, and mark it.
#[cfg(target_arch = "riscv32")]
#[inline(never)]
fn close_and_mark(line: Index<{ clic::ip::COUNT }>) {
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

/// The lines of `hart` that raised an interrupt since the chip's reset though nobody serves
/// them, without a row in the image's table or with one that nobody bound: what no hardware of ours must do. Each was closed at its first
/// entry. For the diagnostics of whoever asks.
pub fn unserved(
    hart: crate::system::platform::Hart,
) -> impl Iterator<Item = Index<{ clic::ip::COUNT }>> {
    hart.at(&UNSERVED).lines()
}

/// The words of a bank's pending sources, one bit each.
const STATUS_WORDS: usize = 6;

trait PendingStatus {
    fn word(&self, word: Index<STATUS_WORDS>) -> u32;
}

macro_rules! pending_status {
    ($status:ident) => {
        impl<P: Placement> PendingStatus
            for oer_soc_espressif_esp32s31_pac::interrupt_core::$status<P>
        {
            fn word(&self, word: Index<STATUS_WORDS>) -> u32 {
                match word.get() {
                    0 => self.read_int_status_reg_0().int_status_0(),
                    1 => self.read_int_status_reg_1().int_status_1(),
                    2 => self.read_int_status_reg_2().int_status_2(),
                    3 => self.read_int_status_reg_3().int_status_3(),
                    4 => self.read_int_status_reg_4().int_status_4(),
                    // The index lies below six: the last word.
                    _ => self.read_int_status_reg_5().int_status_5().get(),
                }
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
    let source = usize::from(source.get());
    Index::new(source / 32).is_ok_and(|word| status.word(word) & (1 << (source % 32)) != 0)
}

impl InterruptBlocks {
    /// Split the root's partition on the boot hart, the only hart stage two
    /// runs on before a launch: give hart 0's CLIC [`facts::LEVEL_BITS`]
    /// level bits, keeping its other configuration fields, and publish every
    /// hart's pending sources. Every route and line stays as it is until the
    /// router installs the controller.
    pub(crate) fn new(peripherals: MatrixParts) -> Self {
        let pending = take_pending!(peripherals);
        let MatrixParts {
            clic,
            mut clic_observer,
            clic_pending,
            clic_enables,
            interrupt_core0,
            pending_right,
            unserved_right,
            clic_enables1,
            ..
        } = peripherals;
        PENDING.fill(pending_right, pending);
        ENABLES.fill(unserved_right, Enables(clic_enables, clic_enables1));
        set_level_bits(&mut clic_observer);
        Self {
            grant: InterruptGrant::new(
                Hart0Routes::new(interrupt_core0),
                clic,
                None,
                Hart0Lines {
                    pending: clic_pending,
                    enables: clic_enables,
                },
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
#[cfg(test)]
fn level_bits<C: Placement>(config: &ClicObserver<C>) -> u8 {
    // MNLBITS is four bits wide.
    config.read_int_config().mnlbits().get() as u8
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
#[derive(Clone, Copy)]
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

/// Hart 0's pending bytes as each hart reaches them, in one static place: the line of a level's
/// task is pended from either hart, by a handle of one word.
pub struct Hart0Pending<P: Placement = At<instances::Clic>, W: Placement = At<instances::ClicOther>>
{
    own: ClicPending<0, P>,
    from_hart_1: ClicPendingOther<1, W>,
}

impl<P: Placement, W: Placement> Hart0Pending<P, W> {
    /// The root's pairing.
    pub(crate) const fn new(own: ClicPending<0, P>, from_hart_1: ClicPendingOther<1, W>) -> Self {
        Self { own, from_hart_1 }
    }

    /// Pend line `index` from hart 1: what hart 1 wrote before is in memory first, and the
    /// line's entry reads it behind its own `fence o, rw`. The store faults while the other hart is
    /// held in its reset; hart 0 is not, while hart 1 has code to run.
    ///
    /// SOURCE: `HW_S31_DOORS_BETWEEN_HARTS_20261227` (the line enters as by a pend of its own
    /// hart, by this order); `HW_S31_DOORS_OF_A_HELD_HART_20261227` (the fault).
    #[inline(always)]
    fn pend_from_hart_1(&self, index: Index<{ clic::ip::COUNT }>, hart: &OnHart<1>) {
        self.from_hart_1
            .order(oer_portable_machine_mmio::Fence::MemoryThenDevice);
        self.from_hart_1.pend_other_line(index, hart);
    }
}

/// Hart 0's CLIC pending and enable bytes in their static places.
#[derive(Clone, Copy)]
pub struct Hart0Lines {
    pending: &'static Hart0Pending,
    enables: &'static ClicEnables<0>,
}

/// A hart's pending and enable bytes, as its controller stores them:
/// [`Hart0Lines`] and hart 1's [`HartLines`] on the chip, or a host test's two owners over their memory.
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
    impl Sealed for super::Hart0Lines {}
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

impl LineBytes<Line> for Hart0Lines {
    type Byte = LineEnable<0>;
    fn byte(&self, line: Line) -> LineEnable<0> {
        EnableByte::new(self.enables, line.ctrl)
    }
}

impl LineStores<0> for Hart0Lines {
    #[inline(always)]
    fn clear(&self, index: Index<{ clic::ip::COUNT }>, hart: &OnHart<0>) {
        self.pending.own.clear_line(index, hart);
    }
    #[inline(always)]
    fn disable(&self, index: Index<{ clic::ip::COUNT }>, hart: &OnHart<0>) {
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
/// SOURCE: `HW_S31_CLIC_LINE_BYTES_20261119` (a store of the byte changes no other). An
/// entry comes at the first instruction behind a closing store at the latest
/// (`HW_S31_CLIC_ENTRY_BEHIND_A_CLOSING_STORE_20261225`).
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
    #[inline(always)]
    fn close_unbound<E: oer_soc_espressif_family_interrupt_table::Entry>(
        _: &oer_soc_espressif_family_interrupt_table::Here<'_, E>,
    ) {
        #[cfg(target_arch = "riscv32")]
        if let Ok(line) = Index::new(usize::from(E::LINE)) {
            close_and_mark(line);
        }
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

impl<B: RouteBank, const H: u8, C: Placement, P: LineStores<H> + Clone> InterruptGrant<B, H, C, P> {
    /// The hart's rows of table `T`, for who binds them before the hart has its
    /// controller, or from another hart: a bind writes no register.
    pub(crate) fn rows<T: oer_soc_espressif_family_interrupt_table::Table>(
        &self,
    ) -> oer_soc_espressif_family_interrupt_table::Rows<InterruptController<B, H, C, P>, H, T> {
        oer_soc_espressif_family_interrupt_table::Rows::new(self.bytes.clone())
    }
}

/// Hart 0's pend lines: the one thing it does is give the pend handle of
/// a line fixed at build ([`LinePend`]). It holds the hart's pending bytes, as each hart reaches
/// them,
/// and gives no clear, no index made at run time and no access to them: a
/// clear is the controller's, when it writes a task's line, and its control's.
///
/// ```
/// use oer_soc_espressif_esp32s31_hal::system::platform::{LinePend, PendLines};
/// fn keeper(lines: &PendLines<'static>) -> LinePend<'static, 34> {
///     lines.line()
/// }
/// # let _: fn(_) -> _ = keeper;
/// ```
///
/// A line the CLIC has not does not build:
///
/// ```compile_fail,E0080
/// use oer_soc_espressif_esp32s31_hal::system::platform::{LinePend, PendLines};
/// fn past(lines: &PendLines<'static>) -> LinePend<'static, 48> {
///     lines.line()
/// }
/// # let past: fn(_) -> _ = past;
/// # core::hint::black_box(past);
/// ```
pub struct PendLines<
    'b,
    P: Placement = At<instances::Clic>,
    W: Placement = At<instances::ClicOther>,
> {
    bytes: &'b Hart0Pending<P, W>,
}

impl<'b, P: Placement, W: Placement> PendLines<'b, P, W> {
    /// The pend lines over hart 0's pending bytes (on the chip, in their
    /// static place).
    pub(crate) const fn new(bytes: &'b Hart0Pending<P, W>) -> Self {
        Self { bytes }
    }

    /// The pend handle of line `LINE`.
    pub const fn line<const LINE: u8>(&self) -> LinePend<'b, LINE, P, W> {
        let _index = LinePend::<LINE, P, W>::INDEX;
        LinePend { bytes: self.bytes }
    }
}

/// The handle of the pending byte of one line of hart 0, the line fixed at
/// build: a level task's raisers pend its line through it, from either hart, and it reaches
/// no other line
/// ([`PendLine`](oer_soc_espressif_family_interrupt_table::PendLine)).
/// The hart's [`PendLines`] give it; outside the HAL a line is pended
/// through the task's `Pend`.
pub struct LinePend<
    'b,
    const LINE: u8,
    P: Placement = At<instances::Clic>,
    W: Placement = At<instances::ClicOther>,
> {
    bytes: &'b Hart0Pending<P, W>,
}

impl<const LINE: u8, P: Placement, W: Placement> LinePend<'_, LINE, P, W> {
    /// Line `LINE`'s element of the pending bytes, made at build.
    const INDEX: Index<{ clic::ip::COUNT }> = match Index::new(LINE as usize) {
        Ok(index) => index,
        Err(_) => panic!("a line's pending byte lies in the CLIC"),
    };

    /// Store line `LINE`'s pending byte as pended, from hart 0.
    #[inline(always)]
    pub(crate) fn pend(&self, hart: &OnHart<0>) {
        self.bytes.own.pend_line(Self::INDEX, hart);
    }

    /// The same from hart 1.
    #[inline(always)]
    pub(crate) fn pend_from_hart_1(&self, hart: &OnHart<1>) {
        self.bytes.pend_from_hart_1(Self::INDEX, hart);
    }
}

impl<const LINE: u8, P: Placement, W: Placement>
    oer_soc_espressif_family_interrupt_table::PendLine<0> for LinePend<'_, LINE, P, W>
where
    Hart0Pending<P, W>: Sync,
{
    const LINE: u8 = LINE;

    #[inline(always)]
    fn pend(&self, hart: &OnHart<0>) {
        Self::pend(self, hart);
    }
}

impl<const LINE: u8, P: Placement, W: Placement>
    oer_soc_espressif_family_interrupt_table::PendFromHart1 for LinePend<'_, LINE, P, W>
{
    #[inline(always)]
    fn pend_from_hart_1(&self, hart: &OnHart<1>) {
        Self::pend_from_hart_1(self, hart);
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
    P = Hart0Lines,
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
pub type Hart1Controller = InterruptController<Hart1Routes, 1, At<instances::Clic>, HartLines<1>>;
/// Hart 0's grant.
pub type Hart0Grant = InterruptGrant<Hart0Routes, 0, At<instances::Clic>, Hart0Lines>;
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

    fn vacate(&mut self, line: Line) {
        self.write_line(line, LineWrite::Vacate);
    }
}

/// One task line's pend on hart 0, its line fixed at the bind: the store
/// of its pending byte pended, from either hart, shared by the line's raisers and a level
/// waker's slot ([`oer_soc_espressif_family_interrupt_table::TaskLinePend`]).
#[derive(Clone)]
pub struct TaskPend {
    pending: &'static Hart0Pending,
    index: Index<{ clic::ip::COUNT }>,
}

impl oer_soc_espressif_family_interrupt_table::TaskLinePend<0> for TaskPend {
    #[inline(always)]
    fn pend(&self, hart: &OnHart<0>) {
        self.pending.own.pend_line(self.index, hart);
    }
}

impl oer_soc_espressif_family_interrupt_table::PendFromHart1 for TaskPend {
    #[inline(always)]
    fn pend_from_hart_1(&self, hart: &OnHart<1>) {
        self.pending.pend_from_hart_1(self.index, hart);
    }
}

/// One task line's control on hart 0, its line fixed at the bind: the
/// stores of its enable and pending bytes its one holder makes, given once
/// by the bind ([`oer_soc_espressif_family_interrupt_table::TaskLineControl`]).
pub struct TaskControl {
    pending: &'static ClicPending<0>,
    enables: &'static ClicEnables<0>,
    index: Index<{ clic::ip::COUNT }>,
}

#[expect(unsafe_code, reason = "a task line's stores are its trait's contract")]
// SAFETY: `disable` stores zero in the line's own enable byte, and the CLIC
// enters no line whose byte is zero; the byte's other writer is the install, which
// ran before this control was given. The store is a device access of the hart
// that takes the line's entries, in order with the pending byte's `clear` after
// it. An entry comes at the first instruction behind the store at the latest.
// SOURCE: `HW_S31_CLIC_LINE_BYTES_20261119` (a store of the byte changes no
// other); `HW_S31_CLIC_ENTRY_BEHIND_A_CLOSING_STORE_20261225` (the delay).
unsafe impl oer_soc_espressif_family_interrupt_table::TaskLineControl<0> for TaskControl {
    #[inline(always)]
    fn enable(&mut self, hart: &OnHart<0>) {
        self.enables.enable_line(self.index, hart);
    }
    #[inline(always)]
    fn disable(&mut self, hart: &OnHart<0>) {
        self.enables.disable_line(self.index, hart);
    }
    #[inline(always)]
    fn clear(&mut self, hart: &OnHart<0>) {
        self.pending.clear_line(self.index, hart);
    }
}

#[expect(unsafe_code, reason = "a task line's stores are its trait's contract")]
// SAFETY: the install stored the line's enable byte zero before `write_line` wrote it as a
// task's, which stores no enable byte, and the control is that line's index's.
// The router gives each line to one entry, so no other right to it is made.
unsafe impl<B: RouteBank, C: Placement> oer_soc_espressif_family_interrupt_table::TaskController<0>
    for InterruptController<B, 0, C, Hart0Lines>
{
    type TaskPend = TaskPend;
    type TaskControl = TaskControl;

    fn task_line(&self, line: Line) -> (TaskPend, TaskControl) {
        let Hart0Lines { pending, enables } = self.bytes;
        let index = line.ctrl;
        (
            TaskPend { pending, index },
            TaskControl {
                pending: &pending.own,
                enables,
                index,
            },
        )
    }
}

/// What a line write leaves: the line as one without a row, or closed as it was, wired for its
/// routed source at a control byte or as a level task's at one.
#[derive(Clone, Copy, Debug)]
enum LineWrite {
    Vacate,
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
/// off first, whatever it was, then the attributes and the level of a line without a row, as
/// [`Controller::vacate`] asks. The wiring, of a line that is off: the attributes (vectored,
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
        LineWrite::Vacate => [
            Some(LineStep::EnableOff),
            Some(LineStep::AttributesAndLevel {
                vectoring: clic::attr::Shv::Vectored,
                trigger: ROUTED_TRIGGER,
                control: Control::level::<{ facts::UNSERVED_LEVEL }, { facts::LEVEL_BITS }>(),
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
