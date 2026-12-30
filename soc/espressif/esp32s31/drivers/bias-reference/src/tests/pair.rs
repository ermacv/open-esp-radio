//! The pair of `esp_ocode_calib_init`: the vendor's steps on the bus against ours, over the
//! same reference.
//!
//! The vendor's steps are **taken from his source and not from a run**: the function is
//! ESP-IDF's own code, and none of the images that `tools/vendor/run` lays out has it.
//! SOURCE: ESP_IDF_B30AD8BA_S31_OCODE. Left out, for the bus does not see it: the CPU taken
//! to the crystal and back, and the clock of the bus.

use super::*;

/// When the vendor calls the function: at a power-on alone (`pmu_init.c:256`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Start {
    PowerOn,
    Other,
}

/// The vendor's steps at `start` of a chip whose eFuse has `code`, line by line.
fn vendor(reference: &Rc<Reference>, start: Start, code: Option<u8>) -> Vec<Command> {
    let (commands, ()) = over(reference, HostIdle::AtFirstRead, |mut master, deadline| {
        let bus = deadline.bounded(WAITS.bus);
        if start == Start::Other {
            return;
        }
        let mut set = |field: FieldValue<Request>| {
            write_field(master.renew(), field, bus).expect("the bus answers");
        };
        if let Some(code) = code {
            // set_ocode_by_efuse
            set(routed!(EXT_CODE).value_in(code));
            set(bit!(IR_FORCE_CODE, 1));
            return;
        }
        // calibrate_ocode
        set(bit!(IR_RESETB, 0));
        set(bit!(IR_RESETB, 1));
        let mut flag =
            |field| read_field(master.renew(), field, bus).expect("the bus answers") == 1;
        while !flag(routed!(O_DONE_FLAG)) || !flag(routed!(BG_O_DONE_FLAG)) {
            // His timer's 10 ms, asked behind each look.
            assert!(!deadline.remaining().is_zero(), "the flags stand in time");
        }
    });
    once(commands)
}

/// `commands`, a look that found what the one before it found left out: how often a side looks at a flag
/// is its own pace. A write made twice stands.
fn once(mut commands: Vec<Command>) -> Vec<Command> {
    commands.dedup_by(|look, before| look.direction == ReadWrite::Read && look == before);
    commands
}

fn ours(reference: &Rc<Reference>, code: Option<u8>) -> Vec<Command> {
    let (commands, answered) = over(reference, HostIdle::AtFirstRead, |master, deadline| {
        take(master, code.map(BiasCode::new), WAITS, deadline)
    });
    answered.expect("the reference is set");
    once(commands)
}

/// The one step that is ours alone: the code read.
fn looks(reference: &Rc<Reference>) -> Vec<Command> {
    over(reference, HostIdle::AtFirstRead, |master, deadline| {
        let bus = deadline.bounded(WAITS.bus);
        read_field(master, routed!(CODE), bus).expect("the bus answers");
    })
    .0
}

/// A chip with its maker's code: the vendor's steps exactly, and at every start, where his
/// other starts make none. The code is a constant, so a start that writes it again leaves
/// what it found, and no start has to know which reset came before it (the owner's word,
/// 2026-12-25).
#[test]
fn the_makers_code_is_the_vendor_s_steps_at_every_start() {
    let fresh = || Rc::new(Reference::new(82, &[], QUICK));
    let power_on = vendor(&fresh(), Start::PowerOn, Some(79));
    assert!(vendor(&fresh(), Start::Other, Some(79)).is_empty());
    assert_eq!(ours(&fresh(), Some(79)), power_on);
}

/// A chip without a code whose power-on calibrated well: the vendor calibrates it anew, ours
/// looks at the code and leaves it.
///
/// SOURCE: HW_S31_BIAS_REFERENCE_20261225: each calibration drops the USB, and 56 of 60
/// power-ons needed none.
#[test]
fn a_good_calibration_is_looked_at_and_not_made_anew() {
    let good = || Rc::new(Reference::new(87, &[86], SLOW));
    assert!(!vendor(&good(), Start::PowerOn, None).is_empty());
    assert_eq!(ours(&good(), None), looks(&good()));
}

/// A chip whose power-on failed: ours looks, makes the vendor's calibration step by step,
/// and looks at what it came to, which he does not.
///
/// SOURCE: HW_S31_BIAS_REFERENCE_20261225: the flags stand at a failed one too.
#[test]
fn a_failed_one_is_the_vendor_s_calibration_between_two_looks() {
    let failed = || Rc::new(Reference::new(129, &[87], SLOW));
    let reference = failed();
    let mut expected = looks(&reference);
    expected.extend(vendor(&reference, Start::PowerOn, None));
    expected.extend(looks(&reference));
    assert_eq!(ours(&failed(), None), expected);
}
