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
