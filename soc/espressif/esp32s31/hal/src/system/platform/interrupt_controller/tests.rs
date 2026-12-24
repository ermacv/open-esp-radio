use oer_portable_machine_riscv::clic::Control;
use std::vec;
use std::vec::Vec;

use oer_portable_machine_mmio::{Host, InterruptSource, SourceNumber};
use oer_portable_values_bounded::Index;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::{
    clic::{self, Clic, ClicEnables, ClicObserver, ClicPending},
    instances,
    interrupt_core::{self, InterruptCore0, InterruptCore0Observer},
};
use oer_soc_espressif_family_interrupt_table::{Controller, Leaves, LineByte, Router};

use oer_portable_machine_riscv::OnHart;

use super::{
    Hart0Routes, InterruptController, InterruptGrant, InterruptView, Observer,
    facts::{LEVEL_BITS, LINES},
};

/// Hart 0's controller over host memory.
type Ours<'a> = InterruptController<Hart0Routes<Host<'a>>, 0, Host<'a>, super::HostLines<'a, 0>>;

/// Host memory of hart 0's bank, of the CLIC and of the controller's
/// pending and enable bytes: a host block borrows its memory alone, so the
/// pending and enable bytes the controller stores lie apart from the CLIC
/// the router reads. [`Memory::settle`] carries the stored enable bytes into
/// the CLIC, as the hardware's one byte has them.
struct Memory {
    matrix: Vec<u32>,
    clic: Vec<u32>,
    pending: Vec<u32>,
    enables: Vec<u32>,
}

impl Memory {
    /// Every word holding `word`.
    fn filled(word: u32) -> Self {
        Self {
            matrix: vec![word; instances::interrupt_core0::SIZE / 4],
            clic: vec![word; instances::clic::SIZE / 4],
            pending: vec![word; instances::clic::SIZE / 4],
            enables: vec![word; instances::clic::SIZE / 4],
        }
    }

    fn controller(&mut self) -> Ours<'_> {
        InterruptGrant::new(
            Hart0Routes::new(
                interrupt_core::interrupt_core0_host(&mut self.matrix)
                    .expect("the memory holds the bank")
                    .0,
            ),
            clic::clic_host(&mut self.clic)
                .expect("the memory holds the CLIC")
                .0,
            None,
            super::HostLines::host(&mut self.pending, &mut self.enables)
                .expect("the memory holds the pending and enable bytes"),
        )
        .into_controller(OnHart::host())
    }

    /// The enable bytes the controller stored, carried into the CLIC the
    /// router reads: on the chip the two are one byte.
    fn settle(&mut self) {
        let first = clic::ie::OFFSET / 4;
        for word in first..first + usize::from(LINES.count) {
            self.clic[word] = (self.clic[word] & !0x0000_ff00) | (self.enables[word] & 0x0000_ff00);
        }
    }

    /// The line source `number` is routed to, as the bank's word has it.
    fn routed(&mut self, number: u16) -> Option<u8> {
        let map = self.matrix().read_route(source(number)).map().get();
        (map != 0).then_some(map as u8)
    }

    /// Line `number`'s enable and its level byte, as the CLIC has them.
    fn line_state(&mut self, number: u8) -> (bool, u8) {
        let clic = self.clic();
        (
            clic.read_ie(line(number)).ie(),
            clic.read_ctl(line(number)).ctl(),
        )
    }

    /// Whether line `number`'s enable byte the controller stores reads
    /// set.
    fn stored_enabled(&mut self, number: u8) -> bool {
        clic::clic_host(&mut self.enables)
            .expect("the memory holds the enable bytes")
            .0
            .read_ie(line(number))
            .ie()
    }

    /// Enable or disable line `number` as another writer leaves it, in the
    /// CLIC the router reads and in the enable bytes the controller stores.
    fn set_enabled(&mut self, number: u8, enabled: bool) {
        for words in [&mut self.clic, &mut self.enables] {
            let bytes =
                ClicEnables::<0, _>::host(words).expect("the memory holds the enable bytes");
            if enabled {
                bytes.enable_line(line(number), &OnHart::host());
            } else {
                bytes.disable_line(line(number), &OnHart::host());
            }
        }
    }

    /// Whether line `number`'s pending byte the controller stores reads
    /// set.
    fn stored_pending(&mut self, number: u8) -> bool {
        clic::clic_host(&mut self.pending)
            .expect("the memory holds the pending bytes")
            .0
            .read_ip(line(number))
            .ip()
    }

    /// Set or clear line `number`'s pending byte as the hardware or another
    /// context leaves it, in the CLIC the router reads and in the pending
    /// bytes the controller stores.
    fn set_pending(&mut self, number: u8, pending: bool) {
        for words in [&mut self.clic, &mut self.pending] {
            let bytes =
                ClicPending::<0, _>::host(words).expect("the memory holds the pending bytes");
            if pending {
                bytes.pend_line(line(number), &OnHart::host());
            } else {
                bytes.clear_line(line(number), &OnHart::host());
            }
        }
    }

    fn matrix(&mut self) -> InterruptCore0<Host<'_>> {
        interrupt_core::interrupt_core0_host(&mut self.matrix)
            .expect("the memory holds the bank")
            .0
    }

    fn clic(&mut self) -> Clic<Host<'_>> {
        clic::clic_host(&mut self.clic)
            .expect("the memory holds the CLIC")
            .0
    }

    fn clic_observer(&mut self) -> ClicObserver<Host<'_>> {
        clic::clic_host(&mut self.clic)
            .expect("the memory holds the CLIC")
            .1
    }

    fn observer(&mut self) -> Observer<Host<'_>, Host<'_>> {
        let routes: InterruptCore0Observer<Host<'_>> =
            interrupt_core::interrupt_core0_host(&mut self.matrix)
                .expect("the memory holds the bank")
                .1;
        let lines = clic::clic_host(&mut self.clic)
            .expect("the memory holds the CLIC")
            .1;
        Observer { routes, lines }
    }
}

fn source(number: u16) -> Index<{ interrupt_core::route::COUNT }> {
    Index::new(usize::from(number)).expect("a source of the bank")
}

fn line(number: u8) -> Index<{ clic::ip::COUNT }> {
    Index::new(usize::from(number)).expect("a line of the CLIC")
}

/// Write each of a line's four byte registers through the PAC's own
/// accessors, as another writer would leave them.
fn set_line(
    memory: &mut Memory,
    number: u8,
    (pending, enabled, vectoring, trigger, control): (
        bool,
        bool,
        clic::attr::Shv,
        clic::attr::Trig,
        u8,
    ),
) {
    memory.set_pending(number, pending);
    memory.set_enabled(number, enabled);
    let mut clic = memory.clic();
    clic.modify_attr(line(number), |byte| {
        byte.set_shv(vectoring).set_trig(trigger);
    });
    clic.modify_ctl(line(number), |byte| {
        byte.set_ctl(control);
    });
}

/// The controller's own source `number`.
fn bank_source(number: u16) -> super::Source {
    Ours::SOURCES[usize::from(number)]
}

/// The controller's own line `number`.
fn clic_line(number: u8) -> super::Line {
    Ours::LINES[usize::from(number)]
}

#[test]
fn splitting_the_partition_sets_three_level_bits_and_keeps_the_other_configuration() {
    let mut memory = Memory::filled(u32::MAX);
    super::set_level_bits(&mut memory.clic_observer());
    assert_eq!(super::level_bits(&memory.clic_observer()), LEVEL_BITS);
    let config = memory.clic_observer().read_int_config();
    assert_eq!(config.mnlbits().get(), 3);
    assert!(config.nvbits(), "the vectoring flag stays");
    assert_eq!(config.nmbits().get(), 3, "the mode bits stay");
}

#[test]
fn the_fatal_view_reads_exactly_the_routes_and_lines_the_words_hold() {
    let mut memory = Memory::filled(0);
    let mut controller = memory.controller();
    controller.route(bank_source(12), clic_line(20));
    drop(controller);
    // An edge-triggered line no binding writes, pending.
    set_line(
        &mut memory,
        20,
        (
            true,
            true,
            clic::attr::Shv::Vectored,
            clic::attr::Trig::PositiveEdge,
            Control::level::<3, LEVEL_BITS>().byte(),
        ),
    );
    let matrix_before = memory.matrix.clone();
    let clic_before = memory.clic.clone();
    {
        let observer = memory.observer();
        let view = InterruptView {
            observer: &observer,
        };
        assert_eq!(view.routed(SourceNumber::new(12)), Some(20));
        assert_eq!(view.routed(SourceNumber::new(11)), None, "a silent source");
        assert_eq!(
            view.routed(SourceNumber::new(u16::MAX)),
            None,
            "no source of the bank"
        );
        // The line's four bytes in their order: pending 1, enabled 1,
        // attributes 0x03 (vectored, positive edge; the mode as the zeroed
        // memory holds it), level byte 0x5f.
        assert_eq!(view.line(20), Some(0x5f03_0101));
        assert_eq!(view.line(21), Some(0));
        assert_eq!(view.line(u8::MAX), None, "no line of the CLIC");
    }
    assert!(
        memory.matrix == matrix_before && memory.clic == clic_before,
        "the view writes nothing"
    );
}

#[test]
fn a_route_writes_its_source_s_line_alone_and_keeps_the_rest_of_its_word() {
    let mut memory = Memory::filled(u32::MAX);
    // Every other bit set, source 12 on the CLIC's last line.
    memory.matrix().modify_route(source(12), |route| {
        route.set_map(U32::constant::<47>());
    });
    let before = memory.matrix.clone();
    let neighbour = memory.routed(11);
    memory.controller().route(bank_source(12), clic_line(20));
    assert_eq!(memory.routed(12), Some(20));
    assert_eq!(memory.routed(11), neighbour, "the next source is untouched");
    assert_eq!(
        memory.matrix().read_route(source(12)).pass_level().get(),
        3,
        "the route keeps its source's PASS_LEVEL"
    );
    memory.controller().route(bank_source(12), clic_line(47));
    assert!(
        memory.matrix == before,
        "routing back restores every word, reserved bits included"
    );
}

#[test]
fn a_silenced_source_is_routed_nowhere_and_writes_its_word_alone() {
    let mut memory = Memory::filled(u32::MAX);
    memory.controller().silence(bank_source(5));
    assert_eq!(memory.routed(5), None);
    let changed = memory
        .matrix
        .iter()
        .filter(|&&word| word != u32::MAX)
        .count();
    assert_eq!(changed, 1, "only source 5's word changed");
    assert!(
        memory.clic.iter().skip(1).all(|&word| word == u32::MAX),
        "no line word changed"
    );
}

#[test]
fn a_wired_and_a_disabled_line_are_as_written_and_keep_their_pending_byte_and_mode() {
    let mut memory = Memory::filled(u32::MAX);
    let mut controller = memory.controller();
    controller.wire(clic_line(30), Control::level::<3, LEVEL_BITS>());
    let level = Control::level::<3, LEVEL_BITS>();
    drop(controller);
    let clic = memory.clic();
    let attributes = clic.read_attr(line(30));
    assert_eq!(attributes.shv(), clic::attr::Shv::Vectored);
    assert_eq!(attributes.trig(), clic::attr::Trig::PositiveLevel);
    assert_eq!(clic.read_ctl(line(30)).ctl(), level.byte());
    assert!(
        clic.read_ip(line(30)).ip(),
        "the pending byte set before the wiring stays"
    );
    assert_eq!(attributes.mode().get(), 3, "the privilege mode stays");
    drop(clic);
    memory.controller().disable(clic_line(30));
    memory.settle();
    let clic = memory.clic();
    assert!(
        !clic.read_ie(line(30)).ie()
            && clic.read_attr(line(30)).shv() == clic::attr::Shv::Vectored
            && clic.read_ctl(line(30)).ctl() == Control::level::<1, LEVEL_BITS>().byte()
    );
    assert!(clic.read_ip(line(30)).ip(), "the pending byte stays");
    assert_eq!(
        clic.read_attr(line(30)).mode().get(),
        3,
        "the privilege mode stays"
    );
    drop(clic);
    assert!(
        memory
            .clic
            .iter()
            .enumerate()
            .skip(1)
            .all(|(index, &word)| index == clic::ip::OFFSET / 4 + 30 || word == u32::MAX),
        "no other line's word changed"
    );
    // Neither the wiring nor the take-down stored a pending byte.
    assert!(
        memory.pending.iter().all(|&word| word == u32::MAX),
        "no pending byte stored"
    );
}

/// The stand-in part of software interrupt line 0: the interrupt table
/// needs a part that is `'static`, which a host block is not.
#[derive(Default)]
pub struct WakeIrq;

impl InterruptSource for WakeIrq {
    const SOURCE: SourceNumber =
        <oer_soc_espressif_esp32s31_pac::hp_system::FromCpu0 as InterruptSource>::SOURCE;
}

pub fn on_wake(_: &mut WakeIrq) -> Leaves {
    Leaves::Over
}

/// The byte of a line of a host test's controller, which borrows its memory: a right
/// outlives the borrow, so it stores nothing. The store itself is
/// [`EnableByte`](super::EnableByte)'s.
#[derive(Clone)]
pub struct HostByte<const H: u8>;

impl<const H: u8> LineByte<H> for HostByte<H> {
    fn open(&self, _: &OnHart<H>) {}
    fn close(&self, _: &OnHart<H>) {}
}

oer_soc_espressif_family_interrupt_table::interrupt_table! {
    lines: LINES,
    handler_attributes: [];
    byte: [HostByte];
    contexts { radio: 3; }
    wake: WakeToken = WakeIrq => on_wake, line 20, context radio, hart 0, Hardware;
}

#[test]
fn the_router_silences_boot_leftovers_then_writes_its_rows_with_every_line_closed() {
    // Every source routed to line 20 and every line enabled, as a boot
    // before the table might leave them.
    let mut memory = Memory::filled(0);
    {
        let mut controller = memory.controller();
        for &source in Ours::SOURCES {
            controller.route(source, clic_line(20));
        }
        for &line in Ours::LINES {
            controller.wire(line, Control::level::<1, LEVEL_BITS>());
        }
    }
    for number in 0..LINES.count {
        memory.set_enabled(number, true);
    }
    {
        let router = Router::<_, 0, _>::install(memory.controller(), InterruptTable);
        let (tokens, _) = oer_soc_espressif_family_interrupt_table::__tokens!();
        let _bound = router.bind(tokens.wake, WakeIrq);
    }
    // The CLIC holds the stored enable bytes once settled.
    memory.settle();
    for number in 0..u16::try_from(interrupt_core::route::COUNT).expect("a bank's sources") {
        let expected = (number == WakeIrq::SOURCE.get()).then_some(20);
        assert_eq!(memory.routed(number), expected, "source {number}");
    }
    for number in 0..LINES.count {
        let (enabled, level) = memory.line_state(number);
        let expected = if number == 20 {
            Control::level::<3, LEVEL_BITS>()
        } else {
            Control::level::<1, LEVEL_BITS>()
        };
        assert!(!enabled && level == expected.byte(), "line {number}");
    }
    let clic = memory.clic();
    let attributes = clic.read_attr(line(20));
    assert_eq!(attributes.shv(), clic::attr::Shv::Vectored);
    assert_eq!(attributes.trig(), clic::attr::Trig::PositiveLevel);
    assert_eq!(
        clic.read_ctl(line(20)).ctl(),
        Control::level::<3, 3>().byte()
    );
}

#[test]
fn a_source_is_pending_at_its_bit_of_its_status_word() {
    // SOURCE: ESP-IDF 4d80c1b2 `interrupt_core0_reg.h`: the status words
    // at 0x2a8 + 4n hold sources 32n to 32n + 31.
    let mut words = vec![0; instances::interrupt_core0::SIZE / 4];
    words[0x2a8 / 4 + 2] = 1 << 4; // source 68, FROM_CPU_INTR3
    words[0x2a8 / 4 + 5] = 1 << 8; // source 168, the last
    let status =
        oer_soc_espressif_esp32s31_pac::interrupt_core::InterruptCore0Status::host(&mut words)
            .expect("the memory holds the bank");
    assert!(super::pending_in(&status, SourceNumber::new(68)));
    assert!(super::pending_in(&status, SourceNumber::new(168)));
    assert!(!super::pending_in(&status, SourceNumber::new(67)));
    assert!(
        !super::pending_in(&status, SourceNumber::new(169)),
        "no such source"
    );
    assert!(!super::pending_in(&status, SourceNumber::new(u16::MAX)));
}

#[test]
fn pending_reads_select_only_the_named_harts_bank() {
    use crate::system::platform::{HARTS, Hart};
    for active in Hart::ALL {
        let mut words: [Vec<u32>; HARTS] =
            core::array::from_fn(|_| vec![0; instances::interrupt_core0::SIZE / 4]);
        active.at_mut(&mut words)[interrupt_core::int_status_reg_2::OFFSET / 4] = 1 << 4;
        let banks = host_pending!(&mut words);
        for observed in Hart::ALL {
            assert_eq!(
                banks.is_pending(observed, SourceNumber::new(68)),
                observed == active
            );
            assert!(!banks.is_pending(observed, SourceNumber::new(67)));
            assert!(!banks.is_pending(observed, SourceNumber::new(u16::MAX)));
        }
    }
}

#[test]
fn each_banks_controller_names_its_own_hart() {
    use super::Hart1Controller;
    assert_eq!(<Ours<'_> as Controller>::HART, 0);
    // Only hart 1's proof builds hart 1's controller: another hart's does
    // not type-check (`tests/ui/interrupt_grant_is_one_per_hart.rs`).
    assert_eq!(<Hart1Controller as Controller>::HART, 1);
}

/// The wiring leaves the enable alone, and the take-down stores it off first: the line is
/// never enabled with another level or trigger than its row's. No step is of the pending
/// byte.
#[test]
fn a_wiring_enables_nothing_and_a_take_down_disables_first() {
    use super::{LineStep, LineWrite, line_steps};
    let level = Control::level::<3, LEVEL_BITS>();
    let wired = LineStep::AttributesAndLevel {
        vectoring: clic::attr::Shv::Vectored,
        trigger: clic::attr::Trig::PositiveLevel,
        control: level,
    };
    let disabled = LineStep::AttributesAndLevel {
        vectoring: clic::attr::Shv::Vectored,
        trigger: clic::attr::Trig::PositiveLevel,
        control: Control::level::<1, LEVEL_BITS>(),
    };
    assert_eq!(line_steps(LineWrite::Routed(level)), [Some(wired), None]);
    assert_eq!(
        line_steps(LineWrite::Disable),
        [Some(LineStep::EnableOff), Some(disabled)]
    );
}

/// A level task's line is wired edge-triggered, and its pending byte is
/// cleared once the trigger is an edge: the line enters for its raisers' pends alone.
/// Only a task's wiring writes the pending byte.
#[test]
fn a_task_line_clears_its_pending_byte_after_its_edge() {
    use super::{LineStep, LineWrite, line_steps};
    let level = Control::level::<3, LEVEL_BITS>();
    let edge = LineStep::AttributesAndLevel {
        vectoring: clic::attr::Shv::Vectored,
        trigger: clic::attr::Trig::PositiveEdge,
        control: level,
    };
    assert_eq!(
        line_steps(LineWrite::Task(level)),
        [Some(edge), Some(LineStep::PendingClear)]
    );
}

#[test]
fn a_task_line_is_wired_vectored_positive_edge_at_its_level_with_its_pending_byte_clear() {
    let level = Control::level::<3, LEVEL_BITS>();
    let mut memory = Memory::filled(0);
    // As a boot might leave it: enabled, pending, level-triggered, another
    // level.
    set_line(
        &mut memory,
        34,
        (
            true,
            true,
            clic::attr::Shv::NonVectored,
            clic::attr::Trig::PositiveLevel,
            Control::level::<1, LEVEL_BITS>().byte(),
        ),
    );
    let mut controller = memory.controller();
    controller.disable(clic_line(34));
    controller.wire_task(clic_line(34), level);
    controller.wire(clic_line(35), level);
    drop(controller);
    assert!(
        !memory.stored_pending(34),
        "the controller cleared the pending byte"
    );
    assert!(
        memory.stored_pending(33) == memory.stored_pending(35) && !memory.stored_pending(35),
        "and no other line's"
    );
    assert!(!memory.stored_enabled(34), "the line stays closed");
    let clic = memory.clic();
    let attributes = clic.read_attr(line(34));
    assert_eq!(attributes.shv(), clic::attr::Shv::Vectored);
    assert_eq!(attributes.trig(), clic::attr::Trig::PositiveEdge);
    assert_eq!(clic.read_ctl(line(34)).ctl(), level.byte());
}

/// A line's handle, which the hart's pend lines give for a line fixed at
/// build, stores `0x01`, the pended image, in that line's pending byte and
/// nothing else: not its neighbours' bytes and not the other three bytes
/// of its own word, which another part holds.
#[test]
fn a_line_s_handle_pends_its_own_line_s_byte_and_no_other() {
    // Every byte 0xa4: bit 0 clear, the other bits set.
    let mut memory = vec![0xa4a4_a4a4_u32; instances::clic::SIZE / 4];
    let before = memory.clone();
    {
        let pending = ClicPending::<0, _>::host(&mut memory).expect("the pending bytes");
        let lines = super::PendLines::new(&pending);
        let line = lines.line::<34>();
        line.pend(&OnHart::host());
    }
    let changed = memory
        .iter()
        .zip(&before)
        .flat_map(|(after, before)| after.to_le_bytes().into_iter().zip(before.to_le_bytes()))
        .filter(|(after, before)| after != before)
        .map(|(after, _)| after)
        .collect::<Vec<_>>();
    assert_eq!(changed, [0x01], "one byte changed, to the pended image");
    let lines = clic::clic_host(&mut memory).expect("the CLIC").0;
    assert!(lines.read_ip(line(34)).ip(), "the line's own byte");
    assert!(!lines.read_ip(line(33)).ip() && !lines.read_ip(line(35)).ip());
}

/// The right to a line opens and closes it by the whole stored images of
/// its enable byte, `0x01` and `0x00`, in that line's byte alone: not its
/// neighbours' and not the other three bytes of its word. The controller's take-down
/// stores the second too.
#[test]
fn a_right_and_a_take_down_store_the_enable_images_in_their_line_s_byte_alone() {
    let mut memory = Memory::filled(0);
    // Every enable byte 0xa4: bit 0 clear, the other bits set.
    memory.enables.fill(0xa4a4_a4a4);
    let before = memory.enables.clone();
    let changed = |memory: &Memory| {
        memory
            .enables
            .iter()
            .zip(&before)
            .flat_map(|(after, before)| after.to_le_bytes().into_iter().zip(before.to_le_bytes()))
            .filter(|(after, before)| after != before)
            .map(|(after, _)| after)
            .collect::<Vec<_>>()
    };
    let hart = OnHart::<0>::host();
    for (open, image) in [(true, 0x01), (false, 0x00)] {
        let enables = ClicEnables::<0, _>::host(&mut memory.enables).expect("the enable bytes");
        let byte = super::EnableByte::new(&enables, line(20));
        if open {
            byte.store_open(&hart);
        } else {
            byte.store_closed(&hart);
        }
        assert_eq!(changed(&memory), [image], "one byte, to the image");
        assert_eq!(memory.stored_enabled(20), open);
    }
    memory.enables.fill(0xa4a4_a4a4);
    memory.controller().disable(clic_line(20));
    assert_eq!(changed(&memory), [0x00], "the same byte by the take-down");
}

#[test]
fn every_unserved_line_is_told_once_and_no_other() {
    let unserved = super::Unserved::new();
    for number in [0, 31, 32, 47, 31] {
        unserved.mark(line(number));
    }
    assert_eq!(unserved.lines().collect::<Vec<_>>(), [0, 31, 32, 47]);
}
