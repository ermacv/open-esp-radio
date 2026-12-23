//! The chip's definitions: a dictionary `GATE` and a flag set `STATE_MAP`.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/definitions.rs"));
}
use dictionaries::{State, StateMap};
use oer_build_registers_model_rendered::{printed, println};
use pac::*;

/// The variant's rendering.
const RENDERED: &str = include_str!(concat!(env!("OUT_DIR"), "/definitions.rs"));

fn carry() {
    let mut memory = [0_u32; 128];
    // CONFIG: STATES (15:12) holds SLEEP and ACTIVE; the fields beside it,
    // below (RAD_ENABLE, LEVEL) and above (QUIET at 17), are set too.
    memory[0] = 0x0002_5031;
    // Radio 1's CONFIG: every field set but STATES.
    let mut second = [0x0002_0031_u32; 128];
    {
        let (task, _) = radio::radio0_host(&mut memory).expect("host block");
        let read = task.read_config().states();
        println!(
            "{}",
            read == StateMap::EMPTY.with(State::Sleep).with(State::Active)
        );
        let mut radio1 = radio::Second::host(&mut second).expect("host block");
        radio1.modify_config(|w| {
            w.set_states(read);
        });
    }
    println!("{:x}", second[0]);
}

#[test]
fn a_flag_set_read_is_exactly_its_flags_and_carries_to_another_word() {
    carry();
    // Radio 1's STATES takes SLEEP and ACTIVE; its other fields stay, but
    // the zero-only QUIET (17), which a modify writes zero.
    assert_eq!(printed().trim(), "true\n5031");
}

#[test]
fn the_chips_definitions_render_once_in_the_root() {
    let rust = RENDERED;
    assert_eq!(rust.matches("pub enum Gate {").count(), 1, "{rust}");
    assert_eq!(
        rust.matches("pub struct StateMap(u32);").count(),
        1,
        "{rust}"
    );
    assert_eq!(rust.matches("pub enum State {").count(), 1, "{rust}");
    assert!(
        rust.contains("pub const fn enable(self) -> super::super::dictionaries::Gate {"),
        "{rust}"
    );
    assert!(
        rust.contains("pub const fn states(self) -> super::super::dictionaries::StateMap {"),
        "{rust}"
    );
    // A set has no reader of one value: its flags are asked one by one.
    assert!(!rust.contains("states_variant"), "{rust}");
}

fn add() {
    // Bits 13 (MODEM) and 15 (named by no flag) are set.
    let mut memory = [0x0000_a000_u32; 128];
    {
        let (mut task, _) = radio::radio0_host(&mut memory).expect("host block");
        let read = task.read_config().states();
        println!(
            "{} {} {}",
            read.contains(State::Sleep),
            read.contains(State::Modem),
            read.contains(State::Active)
        );
        task.modify_config(|w| {
            w.set_states(w.states().with(State::Active));
        });
        let read = task.read_config().states();
        println!(
            "{} {}",
            read.contains(State::Active),
            read == StateMap::EMPTY
        );
        task.modify_config(|w| {
            w.set_states(StateMap::EMPTY.with(State::Sleep).union(StateMap::EMPTY));
        });
    }
    println!("{:x}", memory[0] & 0xf000);
}

#[test]
fn a_flag_set_adds_its_flags_and_keeps_the_bits_no_flag_names() {
    add();
    // ACTIVE joins the read set and bit 15 stays as read; the set written
    // whole holds only what it names.
    assert_eq!(printed().trim(), "false true false\ntrue false\n1000");
}
