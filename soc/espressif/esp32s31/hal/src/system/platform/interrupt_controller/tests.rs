use oer_portable_machine_riscv::clic::Control;
use oer_soc_espressif_family_platform_interrupt_table::{LineExpectation, LineObservation};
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
use oer_soc_espressif_family_platform_interrupt_table::{Controller, Error, NoBindings, Router};

use oer_portable_machine_riscv::OnHart;

use super::{
    Hart0Routes, Hart1Routes, InterruptController, InterruptGrant, InterruptView, Observer,
    facts::{self, LEVEL_BITS, LINES},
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
        .into_controller_with(OnHart::host())
    }

    /// The enable bytes the controller stored, carried into the CLIC the
    /// router reads: on the chip the two are one byte.
    fn settle(&mut self) {
        let first = clic::ie::OFFSET / 4;
        for word in first..first + usize::from(LINES.count) {
            self.clic[word] = (self.clic[word] & !0x0000_ff00) | (self.enables[word] & 0x0000_ff00);
        }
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

/// Inject hardware-owned INT_INFO into private host memory. The field
/// geometry comes from the model; VERSION and unassigned bits are deliberately
/// nonzero, since neither is part of the boot geometry contract.
fn configured_memory(control_bits: u8, lines: u16, level_bits: u8) -> Memory {
    let mut memory = Memory::filled(0);
    memory.clic[clic::int_info::OFFSET / 4] = (u32::from(control_bits)
        << clic::int_info::CTLBITS_MASK.trailing_zeros())
        | (u32::from(lines) << clic::int_info::NUM_INT_MASK.trailing_zeros())
        | clic::int_info::VERSION_MASK
        | !(clic::int_info::CTLBITS_MASK | clic::int_info::NUM_INT_MASK);
    memory.clic_observer().modify_int_config(|config| {
        config.set_mnlbits(U32::new(u32::from(level_bits)).expect("four-bit fixture"));
    });
    memory
}

#[test]
fn controller_geometry_mismatches_refuse_installation_before_route_or_line_writes() {
    let expected_count = u16::from(LINES.count);
    for (control_bits, lines, level_bits, error) in [
        (
            facts::CONTROL_BITS - 1,
            expected_count,
            LEVEL_BITS,
            Error::WrongControlBits {
                actual: facts::CONTROL_BITS - 1,
                expected: facts::CONTROL_BITS,
            },
        ),
        (
            facts::CONTROL_BITS + 1,
            expected_count,
            LEVEL_BITS,
            Error::WrongControlBits {
                actual: facts::CONTROL_BITS + 1,
                expected: facts::CONTROL_BITS,
            },
        ),
        (
            facts::CONTROL_BITS,
            expected_count - 1,
            LEVEL_BITS,
            Error::WrongInterruptCount {
                actual: expected_count - 1,
                expected: expected_count,
            },
        ),
        (
            facts::CONTROL_BITS,
            expected_count + 1,
            LEVEL_BITS,
            Error::WrongInterruptCount {
                actual: expected_count + 1,
                expected: expected_count,
            },
        ),
        (
            facts::CONTROL_BITS,
            expected_count,
            0,
            Error::WrongLevelBits {
                actual: 0,
                expected: LEVEL_BITS,
            },
        ),
        (
            facts::CONTROL_BITS,
            expected_count,
            LEVEL_BITS + 1,
            Error::WrongLevelBits {
                actual: LEVEL_BITS + 1,
                expected: LEVEL_BITS,
            },
        ),
    ] {
        let mut memory = configured_memory(control_bits, lines, level_bits);
        let matrix_before = memory.matrix.clone();
        let clic_before = memory.clic.clone();
        assert_eq!(
            Router::<_, 0, _>::install(memory.controller(), NoBindings).err(),
            Some(error)
        );
        assert_eq!(memory.matrix, matrix_before, "no route writes on mismatch");
        assert_eq!(memory.clic, clic_before, "no line writes on mismatch");
    }
}

#[test]
fn verification_rechecks_mnlbits_after_installation() {
    let mut memory = configured_memory(facts::CONTROL_BITS, u16::from(LINES.count), LEVEL_BITS);
    let matrix = interrupt_core::interrupt_core0_host(&mut memory.matrix)
        .expect("matrix")
        .0;
    let (clic, mut config) = clic::clic_host(&mut memory.clic).expect("CLIC");
    let controller = InterruptGrant::new(
        Hart0Routes::new(matrix),
        clic,
        None,
        super::HostLines::<0>::host(&mut memory.pending, &mut memory.enables)
            .expect("pending and enable bytes"),
    )
    .into_controller_with(OnHart::host());
    let router =
        Router::<_, 0, _>::install(controller, NoBindings).expect("matching geometry installs");
    assert_eq!(router.verify(), Ok(()));
    config.modify_int_config(|config| {
        config.set_mnlbits(U32::constant::<0>());
    });
    assert_eq!(
        router.verify(),
        Err(Error::WrongLevelBits {
            actual: 0,
            expected: LEVEL_BITS
        })
    );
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
    let mut controller = memory.controller();
    let neighbour = controller.routed(bank_source(11));
    let routed_before = controller.routed(bank_source(12));
    controller.route(bank_source(12), clic_line(20));
    assert_eq!(controller.routed(bank_source(12)), Some(20));
    assert_eq!(
        controller.routed(bank_source(11)),
        neighbour,
        "the next source is untouched"
    );
    drop(controller);
    assert_eq!(
        memory.matrix().read_route(source(12)).pass_level().get(),
        3,
        "the route keeps its source's PASS_LEVEL"
    );
    let mut controller = memory.controller();
    controller.route(
        bank_source(12),
        clic_line(routed_before.expect("the filled word routes the source")),
    );
    drop(controller);
    assert!(
        memory.matrix == before,
        "routing back restores every word, reserved bits included"
    );
}

#[test]
fn a_silenced_source_is_routed_nowhere_and_writes_its_word_alone() {
    let mut memory = Memory::filled(u32::MAX);
    let mut controller = memory.controller();
    controller.silence(bank_source(5));
    assert_eq!(controller.routed(bank_source(5)), None);
    drop(controller);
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
fn a_bound_and_a_disabled_line_check_as_written_and_keep_their_pending_byte_and_mode() {
    let mut memory = Memory::filled(u32::MAX);
    let mut controller = memory.controller();
    controller.bind(clic_line(30), Control::level::<3, LEVEL_BITS>());
    let level = Control::level::<3, LEVEL_BITS>();
    assert_eq!(
        controller.check(clic_line(30), LineExpectation::Bound(level)),
        Ok(())
    );
    assert!(
        controller
            .check(clic_line(30), LineExpectation::Disabled)
            .is_err()
    );
    drop(controller);
    let clic = memory.clic();
    let attributes = clic.read_attr(line(30));
    assert!(clic.read_ie(line(30)).ie());
    assert_eq!(attributes.shv(), clic::attr::Shv::Vectored);
    assert_eq!(attributes.trig(), clic::attr::Trig::PositiveLevel);
    assert_eq!(clic.read_ctl(line(30)).ctl(), level.byte());
    assert!(
        clic.read_ip(line(30)).ip(),
        "the pending byte set before the bind stays"
    );
    assert_eq!(attributes.mode().get(), 3, "the privilege mode stays");
    drop(clic);
    memory.controller().disable(clic_line(30));
    memory.settle();
    assert_eq!(
        memory
            .controller()
            .check(clic_line(30), LineExpectation::Disabled),
        Ok(())
    );
    let clic = memory.clic();
    assert!(
        !clic.read_ie(line(30)).ie()
            && clic.read_attr(line(30)).shv() == clic::attr::Shv::NonVectored
            && clic.read_ctl(line(30)).ctl() == 0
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
    // Neither the bind nor the take-down stored a pending byte.
    assert!(
        memory.pending.iter().all(|&word| word == u32::MAX),
        "no pending byte stored"
    );
}

#[test]
fn a_line_another_writer_left_edge_triggered_is_no_binding() {
    let mut memory = Memory::filled(0);
    set_line(
        &mut memory,
        20,
        (
            false,
            true,
            clic::attr::Shv::Vectored,
            clic::attr::Trig::PositiveEdge,
            Control::level::<3, 3>().byte(),
        ),
    );
    let controller = memory.controller();
    let expected = LineExpectation::Bound(Control::level::<3, LEVEL_BITS>());
    assert_eq!(
        controller.check(clic_line(20), expected),
        Err(LineObservation::of_word(0x5f03_0100)),
        "the router's check sees the line differ from a binding"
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

pub fn on_wake(_: &mut WakeIrq) {}

oer_soc_espressif_family_platform_interrupt_table::interrupt_table! {
    lines: LINES,
    handler_attributes: [];
    contexts { radio: 3; }
    wake: WakeToken = WakeIrq => on_wake, line 20, context radio, hart 0, Hardware;
}

#[test]
fn the_router_silences_boot_leftovers_then_binds_a_line_on_its_level() {
    // Every source routed to line 20 and every line enabled, as a boot
    // before the table might leave them.
    let mut memory = configured_memory(facts::CONTROL_BITS, u16::from(LINES.count), LEVEL_BITS);
    {
        let mut controller = memory.controller();
        for &source in Ours::SOURCES {
            controller.route(source, clic_line(20));
        }
        for &line in Ours::LINES {
            controller.bind(line, Control::level::<1, LEVEL_BITS>());
        }
    }
    memory.settle();
    {
        let mut router = Router::<_, 0, _>::install(memory.controller(), InterruptTable)
            .expect("a host controller installs");
        let tokens = Interrupts::take().expect("the test takes the tokens once");
        let _bound = router
            .bind(tokens.wake, WakeIrq)
            .expect("the wake entry is the table's");
    }
    // The router's own check of the lines it bound reads the CLIC: the
    // stored enable bytes are in it once settled, and the lines are checked
    // one by one below, as `verify` checks them.
    memory.settle();
    let controller = memory.controller();
    for (&source, number) in Ours::SOURCES.iter().zip(0u16..) {
        let expected = (number == WakeIrq::SOURCE.get()).then_some(20);
        assert_eq!(controller.routed(source), expected, "source {number}");
    }
    for (&line, number) in Ours::LINES.iter().zip(0u8..) {
        let expected = if number == 20 {
            LineExpectation::Bound(Control::level::<3, LEVEL_BITS>())
        } else {
            LineExpectation::Disabled
        };
        assert_eq!(controller.check(line, expected), Ok(()), "line {number}");
    }
    drop(controller);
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
    let mut memory = Memory::filled(0);
    assert_eq!(memory.controller().hart(), 0);
    let mut bank = vec![0; instances::interrupt_core1::SIZE / 4];
    let mut clic_words = vec![0; instances::clic::SIZE / 4];
    let mut pending_words = vec![0; instances::clic::SIZE / 4];
    let mut enable_words = vec![0; instances::clic::SIZE / 4];
    let (lines, config) = clic::clic_host(&mut clic_words).expect("CLIC");
    // Only hart 1's proof builds hart 1's controller: another hart's does
    // not type-check (`tests/ui/interrupt_grant_is_one_per_hart.rs`).
    let controller = InterruptGrant::new(
        Hart1Routes::new(interrupt_core::InterruptCore1::host(&mut bank).expect("hart 1's bank")),
        lines,
        Some(config),
        super::HostLines::<1>::host(&mut pending_words, &mut enable_words)
            .expect("pending and enable bytes"),
    )
    .into_controller_with(OnHart::<1>::host());
    assert_eq!(controller.hart(), 1);
}

#[test]
fn a_bound_line_with_any_one_of_its_four_facts_wrong_is_no_binding() {
    let level = Control::level::<3, LEVEL_BITS>();
    let expected = LineExpectation::Bound(level);
    // Each fact of the binding undone alone, with the bytes it leaves in
    // their order: level byte 0x5f, attributes 0x01 (vectored), enable 1.
    type Undo = fn(&mut Memory);
    let cases: [(&str, Undo, u32); 4] = [
        (
            "enable",
            |memory| memory.set_enabled(20, false),
            0x5f01_0000,
        ),
        (
            "vectoring",
            |memory| {
                memory.clic().modify_attr(line(20), |byte| {
                    byte.set_shv(clic::attr::Shv::NonVectored);
                });
            },
            0x5f00_0100,
        ),
        (
            "trigger",
            |memory| {
                memory.clic().modify_attr(line(20), |byte| {
                    byte.set_trig(clic::attr::Trig::PositiveEdge);
                });
            },
            0x5f03_0100,
        ),
        (
            "level",
            |memory| {
                memory.clic().modify_ctl(line(20), |byte| {
                    byte.set_ctl(Control::level::<1, LEVEL_BITS>().byte());
                });
            },
            0x1f01_0100,
        ),
    ];
    for (fact, undo, word) in cases {
        let mut memory = Memory::filled(0);
        memory.controller().bind(clic_line(20), level);
        memory.settle();
        assert_eq!(
            memory.controller().check(clic_line(20), expected),
            Ok(()),
            "{fact}"
        );
        undo(&mut memory);
        let controller = memory.controller();
        assert_eq!(
            controller.check(clic_line(20), expected),
            Err(LineObservation::of_word(word)),
            "{fact}"
        );
    }
}

/// The bind writes the enable last, after the attributes and the level; the
/// take-down writes it first: the line is never enabled with another level
/// or trigger than its binding's. No step is of the pending byte.
#[test]
fn a_bind_enables_last_and_a_take_down_disables_first() {
    use super::{LineStep, LineWrite, line_steps};
    let level = Control::level::<3, LEVEL_BITS>();
    let bound = LineStep::AttributesAndLevel {
        vectoring: clic::attr::Shv::Vectored,
        trigger: clic::attr::Trig::PositiveLevel,
        control: level,
    };
    let disabled = LineStep::AttributesAndLevel {
        vectoring: clic::attr::Shv::NonVectored,
        trigger: clic::attr::Trig::PositiveLevel,
        control: Control::DISABLED,
    };
    assert_eq!(
        line_steps(LineWrite::Bind(level), true),
        [
            Some(LineStep::EnableOff),
            Some(bound),
            Some(LineStep::EnableOn),
            None
        ]
    );
    assert_eq!(
        line_steps(LineWrite::Bind(level), false),
        [None, Some(bound), Some(LineStep::EnableOn), None]
    );
    assert_eq!(
        line_steps(LineWrite::Disable, true),
        [Some(LineStep::EnableOff), Some(disabled), None, None]
    );
    assert_eq!(
        line_steps(LineWrite::Disable, false),
        [None, Some(disabled), None, None]
    );
}

/// A level task's line is bound edge-triggered, and its pending byte is
/// cleared once the trigger is an edge and before the enable: the line
/// enters for its raisers' pends alone. Only a task's bind writes the
/// pending byte.
#[test]
fn a_task_line_clears_its_pending_byte_between_its_edge_and_its_enable() {
    use super::{LineStep, LineWrite, line_steps};
    let level = Control::level::<3, LEVEL_BITS>();
    let edge = LineStep::AttributesAndLevel {
        vectoring: clic::attr::Shv::Vectored,
        trigger: clic::attr::Trig::PositiveEdge,
        control: level,
    };
    for (enabled, off) in [(true, Some(LineStep::EnableOff)), (false, None)] {
        assert_eq!(
            line_steps(LineWrite::Task(level), enabled),
            [
                off,
                Some(edge),
                Some(LineStep::PendingClear),
                Some(LineStep::EnableOn)
            ]
        );
        for write in [LineWrite::Bind(level), LineWrite::Disable] {
            assert!(
                !line_steps(write, enabled).contains(&Some(LineStep::PendingClear)),
                "{write:?}"
            );
        }
    }
}

#[test]
fn a_task_line_binds_vectored_positive_edge_at_its_level_with_its_pending_byte_clear() {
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
    controller.bind_task(clic_line(34), level);
    assert_eq!(
        controller.check(clic_line(34), LineExpectation::Task(level)),
        Ok(())
    );
    // A task's line is no routed line's binding, and the other way round.
    // The record reads the CLIC's pending byte as the boot left it: in the
    // host model the controller's pending bytes lie in their own memory.
    assert_eq!(
        controller.check(clic_line(34), LineExpectation::Bound(level)),
        Err(LineObservation::of_bytes([1, 1, 0x03, level.byte()]))
    );
    controller.bind(clic_line(35), level);
    assert!(
        controller
            .check(clic_line(35), LineExpectation::Task(level))
            .is_err()
    );
    drop(controller);
    assert!(
        !memory.stored_pending(34),
        "the controller cleared the pending byte"
    );
    assert!(
        memory.stored_pending(33) == memory.stored_pending(35) && !memory.stored_pending(35),
        "and no other line's"
    );
    let clic = memory.clic();
    assert!(clic.read_ie(line(34)).ie());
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

/// The controller enables and disables a line by the whole stored images of
/// its enable byte, `0x01` and `0x00`, in that line's byte alone: not its
/// neighbours' and not the other three bytes of its word.
#[test]
fn a_bind_and_a_disable_store_the_enable_images_in_their_line_s_byte_alone() {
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
    memory
        .controller()
        .bind(clic_line(20), Control::level::<3, LEVEL_BITS>());
    assert_eq!(changed(&memory), [0x01], "one byte, to the enabled image");
    assert!(memory.stored_enabled(20) && !memory.stored_enabled(21));
    memory.controller().disable(clic_line(20));
    assert_eq!(
        changed(&memory),
        [0x00],
        "the same byte, to the disabled image"
    );
    assert!(!memory.stored_enabled(20));
}

#[test]
fn a_line_whose_control_byte_reads_a_higher_level_is_not_held() {
    let expected = Control::level::<3, LEVEL_BITS>();
    let higher = Control::level::<4, LEVEL_BITS>();
    // The higher level's byte has every bit of the expected one set, and
    // more: the line holds another level, not the one bound.
    assert_eq!(higher.byte() & expected.byte(), expected.byte());
    assert_ne!(higher, expected);
    let routed = |control: Control| {
        let mut memory = Memory::filled(0);
        set_line(
            &mut memory,
            30,
            (
                false,
                true,
                clic::attr::Shv::Vectored,
                clic::attr::Trig::PositiveLevel,
                control.byte(),
            ),
        );
        memory
            .controller()
            .check(clic_line(30), LineExpectation::Bound(expected))
    };
    assert_eq!(routed(expected), Ok(()));
    assert!(routed(higher).is_err());
}
