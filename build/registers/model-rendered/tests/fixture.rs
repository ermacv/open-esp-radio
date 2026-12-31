//! The synthetic chip as it is: every owner on host memory.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/fixture.rs"));
}
use pac::*;

use oer_build_registers_model_rendered::{printed, println};

/// Every accessor of the fixture's owners on host memory.
fn hex(word: u32) -> String {
    format!("{word:08x}")
}

fn behaviour() {
    // RADIO0: the task and the interrupt handler divide one block.
    let mut memory = [0_u32; 0x40];
    memory[0] = 0xab08_0000 | 0x0001_0000 | 0x0002_0000 | 0x0000_0200;
    memory[0x08 / 4] = 0b11;
    memory[0x0c / 4] = 0b11;
    memory[0x14 / 4] = 0x0000_0103;
    memory[0x18 / 4] = 0x0000_0004;
    memory[0x1c / 4] = 0x0000_01ff;
    memory[0x48 / 4] = 0xffff_0000;
    memory[0x8c / 4] = 0x0000_0042;
    {
        let (mut task, mut irq) = radio::radio0_host(&mut memory).expect("memory holds the block");
        let config = task.read_config();
        println!(
            "config version={} mode={:?}",
            config.version(),
            config.mode_variant()
        );
        // The modify keeps read-only and reserved bits, zeroes the trigger
        // and the zero-only field.
        task.modify_config(|w| {
            w.set_enable()
                .set_level(radio::config::LevelRange::new(3).expect("3 is writable"));
        });
        println!(
            "after modify {}",
            hex(task.read_config().level().get() | (u32::from(task.read_config().enable()) << 8))
        );
        task.trigger_config_start();
        task.write_command(|w| {
            w.set_opcode(radio::command::Opcode::Run).set_argument(7);
        });
        let status = task.sample_status();
        println!("status done={} error={}", status.done(), status.error());
        task.acknowledge_status(status.drop_error());
        let busy = task.start_cmd_go(true).expect_err("BUSY reads one");
        println!(
            "busy running={:x} go_busy={}",
            busy.running,
            task.cmd_go_busy()
        );
        println!("pop {:x}", task.pop_fifo());
        task.push_fifo(0x12);
        task.write_port(0xdead_beef);
        task.modify_slot(oer_portable_values_bounded::Index::constant::<2>(), |w| {
            w.set_value(0x1234);
        });
        task.modify_ch_conf(
            oer_portable_values_bounded::Index::new(1).expect("index 1"),
            |w| {
                w.set_en();
            },
        );
        println!("ch1 cnt {:x}", task.read_ch1_cnt().n());
        task.store_vendor_word();
        task.publish_low(
            oer_portable_values_bounded::bits::U32::new(0x00ab_cdef).expect("24 bits"),
        );
        println!("mixed on={}", task.read_mixed().on());
        println!("observed version {}", irq.read_config().version());
        let events = irq.sample_radio_events();
        println!("events rx={} tx={}", events.rx(), events.tx());
        irq.acknowledge_radio_events(events.drop_tx(), Some(radio::RadioEventsConsumed::Aux));
        irq.mask_and_clear_events();
    }
    for (offset, what) in [
        (0x00, "config"),
        (0x04, "command"),
        (0x08, "status"),
        (0x10, "event clear"),
        (0x14, "enable"),
        (0x1c, "fifo"),
        (0x20, "port"),
        (0x48, "slot 2"),
        (0x88, "ch1 conf"),
        (0x60, "vendor word"),
        (0x64, "publish"),
    ] {
        println!("{what} {}", hex(memory[offset / 4]));
    }
    memory[0x18 / 4] = 0x0000_0050;
    {
        let (mut task, _irq) = radio::radio0_host(&mut memory).expect("memory holds the block");
        task.start_cmd_go(true).expect("nothing runs");
        println!("cmd busy={}", task.cmd_go_busy());
    }
    println!("cmd {}", hex(memory[0x18 / 4]));
    println!(
        "source {}",
        <radio::Irq as oer_portable_machine_mmio::InterruptSource>::SOURCE.get()
    );

    // ETM: two parts split one trigger word by field.
    let mut memory = [0_u32; 0x10];
    {
        let (mut low, mut high) = etm::etm_host(&mut memory).expect("memory holds the block");
        low.trigger_channel_enable_set_ch1();
        println!("set after low {}", hex(memory_word(&low)));
        high.trigger_channel_enable_set_ch2();
        low.modify_ch1_event(|w| {
            w.set_id(9);
        });
        high.modify_ch2_event(|w| {
            w.set_id(7);
        });
        println!("high observes {}", high.read_channel_enable().ch2());
    }
    println!(
        "etm set {} ch1 {} ch2 {}",
        hex(memory[1]),
        hex(memory[5]),
        hex(memory[6])
    );

    // The shared counter: every context strobes and stores through `&self`.
    let mut memory = [0_u32; 4];
    {
        let counter = counter::Counter::host(&mut memory).expect("memory holds the block");
        let shared = &counter;
        shared.trigger_update_update();
        shared.store_latch(5);
    }
    println!("counter {} {}", hex(memory[1]), hex(memory[3]));

    // A read-only copy owner.
    let mut memory = [0_u32; 8];
    memory[0x0c / 4] = 0b10;
    {
        let events = radio::SecondEvents::host(&mut memory).expect("memory holds the block");
        let copy = events;
        println!(
            "copies {} {}",
            events.read_events().tx(),
            copy.read_events().rx()
        );
    }

    println!(
        "interrupts {:?} {} {:x}",
        Interrupt::from_source(oer_portable_machine_mmio::SourceNumber::new(2)),
        instances::radio1::RADIO1_INTR.source().get(),
        instances::radio1::BASE
    );
}

fn memory_word(_low: &etm::EtmLow<oer_portable_machine_mmio::Host<'_>>) -> u32 {
    0
}

#[test]
fn a_one_bit_field_is_set_cleared_and_assigned_and_its_neighbours_kept() {
    let mut memory = [0_u32; 0x40];
    let (mut task, _irq) = radio::radio0_host(&mut memory).expect("memory holds the block");
    let level = || radio::config::LevelRange::new(3).expect("3 is writable");
    task.modify_config(|w| {
        w.set_enable().set_level(level());
    });
    assert!(task.read_config().enable());
    task.modify_config(|w| {
        w.clear_enable();
    });
    assert!(!task.read_config().enable());
    assert_eq!(task.read_config().level().get(), 3, "the level is kept");
    for value in [true, false, true] {
        task.modify_config(|w| {
            w.assign_enable(value);
        });
        assert_eq!(task.read_config().enable(), value);
        assert_eq!(task.read_config().level().get(), 3);
    }
}

#[test]
fn a_snapshot_keeps_a_field_by_the_caller_s_value_and_drops_it_otherwise() {
    let mut memory = [0_u32; 0x40];
    memory[0x08 / 4] = 0b11;
    let (task, _irq) = radio::radio0_host(&mut memory).expect("memory holds the block");
    let sample = task.sample_status();
    assert!(sample.error());
    let kept = sample.retain_error_if(true);
    assert!(
        kept.error() && kept.done(),
        "kept: the field and the others"
    );
    let dropped = kept.retain_error_if(false);
    assert!(
        !dropped.error() && dropped.done(),
        "dropped: the field alone"
    );
    let dropped = task.sample_status().drop_error();
    assert!(!dropped.error() && dropped.done());
}

/// A block divided into its owners is joined from them, though they split a trigger word that none of
/// them owns, and is divided again.
#[test]
fn a_block_is_joined_from_its_owners_and_divided_again() {
    let mut memory = [0_u32; 0x10];
    let (mut low, mut high) = etm::etm_host(&mut memory).expect("memory holds the block");
    low.modify_ch1_event(|w| {
        w.set_id(9);
    });
    high.modify_ch2_event(|w| {
        w.set_id(7);
    });
    let (low, high) = etm::etm_divide(etm::etm_join((low, high)));
    assert_eq!(
        (low.read_ch1_event().id(), high.read_ch2_event().id()),
        (9, 7)
    );
}

#[test]
fn every_owner_reaches_its_words_with_the_accessors_of_their_classes() {
    behaviour();
    let output = printed();
    let lines = output.lines().collect::<Vec<_>>();
    assert_eq!(
        lines,
        [
            "config version=171 mode=Some(Turbo)",
            "after modify 00000103",
            "status done=true error=true",
            "busy running=4 go_busy=false",
            "pop ff",
            "ch1 cnt 42",
            "mixed on=false",
            "observed version 171",
            "events rx=true tx=true",
            // Read-only and reserved bits kept, the trigger set alone, the
            // zero-only field zero, the mode kept.
            "config ab090231",
            // The reserved bits at their reset value, the fields set.
            "command 01000701",
            // Only the sampled bit kept is acknowledged.
            "status 00000001",
            // The mask image's value, written after the acknowledgement.
            "event clear 00000003",
            // The acknowledged sources masked, the other enable kept.
            "enable 00000100",
            "fifo 00000012",
            "port deadbeef",
            "slot 2 ffff1234",
            "ch1 conf 00000001",
            "vendor word 12345678",
            "publish ffabcdef",
            "cmd busy=true",
            // CFG kept, GO and FAST set.
            "cmd 00000053",
            "source 0",
            "set after low 00000000",
            "high observes false",
            // The last strobe's own bit alone.
            "etm set 00000004 ch1 00000009 ch2 00000007",
            "counter 00000001 00000005",
            "copies true false",
            "interrupts Some(SPARE) 1 60001000",
        ]
    );
}

/// A whole-word step of a fixed sequence stores its image whole, and a
/// snapshot token reads back the bits it sampled.
fn sequence_and_sample() {
    let mut memory = [0_u32; 0x40];
    memory[0x0c / 4] = 0b10;
    {
        let (mut task, mut irq) = radio::radio0_host(&mut memory).expect("memory holds the block");
        task.initialize_vendor_words_word_0060_opaque();
        let events = irq.sample_radio_events();
        println!("sampled {:x}", events.bits());
        irq.acknowledge_radio_events(events, None);
    }
    println!("vendor word {:08x}", memory[0x60 / 4]);
}

#[test]
fn a_whole_word_sequence_step_is_one_method_and_a_snapshot_reads_its_bits() {
    sequence_and_sample();
    assert_eq!(
        printed().lines().collect::<Vec<_>>(),
        ["sampled 2", "vendor word 0badf00d"]
    );
}

/// The words the hardware shares start from their zero image: a layout
/// and its cells are `Zeroable`.
#[test]
fn a_hardware_layout_starts_zeroed() {
    fn zeroable<T: bytemuck::Zeroable>() {}
    zeroable::<layouts::RxDescriptor>();
    zeroable::<layouts::RxDescriptorControlCell>();
}

#[test]
fn an_owner_without_a_named_place_is_at_its_own_instance() {
    use oer_portable_machine_mmio::{At, Instance};

    // Two instances of one type: each owner's place is its instance's type,
    // checked as the test compiles.
    let _of_radio_0: fn(radio::Task) -> radio::Task<At<instances::Radio0>> = |owner| owner;
    let _of_radio_1: fn(radio::Second) -> radio::Second<At<instances::Radio1>> = |owner| owner;
    assert_eq!(instances::Radio0::BASE, 0x6000_0000);
    assert_eq!(instances::Radio1::BASE, instances::radio1::BASE);
}
