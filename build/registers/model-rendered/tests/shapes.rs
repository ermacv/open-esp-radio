//! The shapes the review of the first renderer found mishandled and the hardware facts of the second.
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        clippy::expect_used,
        clippy::unwrap_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::erasing_op,
        clippy::identity_op,
        clippy::upper_case_acronyms,
        clippy::cast_possible_truncation,
        clippy::cast_lossless,
        unused,
        clippy::double_parens,
        reason = "test code: what the in-tests options of clippy.toml do not cover, in the \
                  programs outside the tests' functions and in the synthetic chip's \
                  rendering, which each test uses in part"
    )
)]

mod pac {
    include!(concat!(env!("OUT_DIR"), "/shapes.rs"));
}
use oer_build_registers_model_rendered::{printed, println};
use pac::*;

/// The shapes' accessors on host memory.
fn hex(word: u32) -> String {
    format!("{word:08x}")
}

/// A typed address reaches the pointer's setter; never called, as only
/// the hardware's placement makes one.
fn publish(
    task: &mut radio::Task<oer_portable_machine_mmio::Host<'_>>,
    next: oer_portable_memory_dma::DmaRef<layouts::RxDescriptor>,
) {
    task.modify_low(|w| {
        w.set_address(next);
    });
}

fn shapes_behaviour() {
    let mut memory = [0_u32; 0x40];
    memory[0x08 / 4] = 0x8000_0003;
    memory[0x14 / 4] = 0x0000_0103;
    memory[0x18 / 4] = 0x0000_0100;
    memory[0x6c / 4] = 0x0000_1234;
    memory[0x78 / 4] = 0x0000_0001;
    memory[0x84 / 4] = 0x0000_0011;
    memory[0x8c / 4] = 0x0000_0022;
    {
        let (mut task, mut irq) = radio::radio0_host(&mut memory).expect("memory holds the block");
        // The command start zeroes the write-one-to-clear lane it read.
        task.start_cmd_go(false).expect("nothing runs");
        // The acknowledgement keeps the reserved bit it reads now.
        let status = task.sample_status();
        task.acknowledge_status(status.drop_error());
        // A write from zero takes the argument no write may leave zero.
        task.write_command(
            radio::command::ArgumentRange::new(7).expect("7 is writable"),
            |w| {
                w.set_opcode(radio::command::Opcode::Run);
            },
        );
        // The high field takes its placement's prefix alone.
        task.modify_high(|w| {
            w.set_address_high_prefix();
        });
        // The doorbell: pending, written back as read, rung alone.
        println!("pending {}", task.rxctl_append_pending());
        task.modify_rxctl(|w| {
            w.set_walk();
        });
        println!(
            "rxctl {}",
            hex(task.read_rxctl().append() as u32 | ((task.read_rxctl().walk() as u32) << 31))
        );
        // The readable word with a write-only lane, written from zero.
        task.write_mixed(|w| {
            w.set_on().set_key(0x5a);
        });
        // The FIFO of a repeated group, by index.
        println!(
            "fifo {:x} {:x}",
            task.pop_ch_cnt(oer_portable_values_bounded::Index::constant::<0>()),
            task.pop_ch_cnt(oer_portable_values_bounded::Index::constant::<1>())
        );
        // The whole-word image masks its sources first.
        irq.mask_and_clear_events();
    }
    for (offset, what) in [
        (0x18, "cmd"),
        (0x08, "status"),
        (0x04, "command"),
        (0x6c, "high"),
        (0x50, "mixed"),
        (0x14, "enable"),
        (0x10, "event clear"),
    ] {
        println!("{what} {}", hex(memory[offset / 4]));
    }
    memory[0x78 / 4] = 0;
    {
        let (mut task, _irq) = radio::radio0_host(&mut memory).expect("memory holds the block");
        task.trigger_rxctl_append();
    }
    println!("rung {}", hex(memory[0x78 / 4]));

    // The shared array's elements and the wide trigger, through `&self`.
    let mut memory = [0_u32; 6];
    {
        let counter = counter::Counter::host(&mut memory).expect("memory holds the block");
        let shared = &counter;
        shared
            .trigger_update_update(oer_portable_values_bounded::bits::U32::new(9).expect("4 bits"));
        shared.store_latch1(5);
    }
    println!("counter {} {}", hex(memory[1]), hex(memory[4]));
}

#[test]
fn the_reviewed_shapes_keep_their_lanes_and_constraints() {
    shapes_behaviour();
    let output = printed();
    let lines = output.lines().collect::<Vec<_>>();
    assert_eq!(
        lines,
        [
            "pending true",
            // The pending doorbell written back as read beside WALK.
            "rxctl 80000001",
            "fifo 11 22",
            // GO set; the write-one-to-clear EVENT lane zero.
            "cmd 00000001",
            // The reserved bit kept, the sampled DONE acknowledged.
            "status 80000001",
            // The reserved reset, ARGUMENT 7, RUN.
            "command 01000701",
            // The dma-window's prefix 0x4080 in bits 31:16; the bits of no
            // field kept.
            "high 40801234",
            "mixed 00005a01",
            // The masked sources cleared, the other enable kept.
            "enable 00000100",
            "event clear 00000003",
            "rung 00000001",
            "counter 00000009 00000005",
        ]
    );
}
