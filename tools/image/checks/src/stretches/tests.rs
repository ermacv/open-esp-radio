use oer_tools_image_stack::stretch::{Loop, Open, Stretch};

use super::count;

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
