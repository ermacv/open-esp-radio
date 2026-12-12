use oer_tools_image_stack::stretch::{Loop, Open, Stretch};

use std::collections::BTreeSet;

use super::{count, unmasking_callees};

#[test]
fn a_count_with_a_loop_or_an_open_call_is_at_least() {
    let mut stretch = Stretch {
        instructions: 12,
        ..Stretch::default()
    };
    assert_eq!(count(&stretch), "12 instructions");
    stretch.loops.push(Loop {
        function: 0,
        head: 4,
        instructions: 3,
        calls: false,
    });
    assert_eq!(count(&stretch), "at least 12 instructions");
    stretch.loops.clear();
    stretch.open.insert(Open::Call(8));
    assert_eq!(count(&stretch), "at least 12 instructions");
    stretch.instructions = 0;
    assert_eq!(
        count(&stretch),
        "no path from here ends: it does not return"
    );
}

#[test]
fn a_callee_of_the_path_that_may_unmask_is_named() {
    let mut stretch = Stretch {
        instructions: 40,
        ..Stretch::default()
    };
    stretch.functions.insert(0x100, (10, 1));
    stretch.functions.insert(0x200, (20, 1));
    stretch.functions.insert(0x300, (10, 1));
    // The start masks and unmasks itself: not a callee.
    let unmasking = BTreeSet::from([0x100, 0x300]);
    assert_eq!(unmasking_callees(&stretch, 0x100, &unmasking), [0x300]);
    assert!(unmasking_callees(&stretch, 0x100, &BTreeSet::from([0x100])).is_empty());
}

#[test]
fn a_mask_whose_path_calls_an_unmasking_function_names_it_in_place_of_a_length() {
    use crate::stack::tests::{
        Code, LOAD_RA, RET, SAVE_RA, SP_DOWN_16, SP_UP_16, TEXT, call, image,
    };
    // `csrrci`/`csrrsi zero, mstatus, 8`.
    const MASK: u32 = (0x300 << 20) | (8 << 15) | (7 << 12) | 0x73;
    const UNMASK: u32 = (0x300 << 20) | (8 << 15) | (6 << 12) | 0x73;
    const UNMASKING: u32 = TEXT + 28;
    let image = image(
        &[
            Code {
                name: "masking",
                words: vec![
                    SP_DOWN_16,
                    SAVE_RA,
                    MASK,
                    call(TEXT + 12, UNMASKING),
                    LOAD_RA,
                    SP_UP_16,
                    RET,
                ],
                frame: Some(16),
            },
            Code {
                name: "unmasking",
                words: vec![UNMASK, RET],
                frame: Some(0),
            },
        ],
        &[],
    );
    let sites = crate::interrupt_masks::sites(&image).unwrap();
    let report = super::render(&image, &[], &sites);
    assert!(
        report.contains(
            "0x00001008 csrrci zero, 0x300, 8 in masking: unmasked in a callee, not followed: \
             unmasking\n"
        ),
        "{report}"
    );
    assert!(!report.contains("in masking: at least"), "{report}");
}
