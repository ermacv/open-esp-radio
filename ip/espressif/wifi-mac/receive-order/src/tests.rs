//! What a cursor blocks. The order over a walker is `tests/order.rs`.

use oer_portable_values_bounded::Index;

use crate::{Cursor, Pointer, RebindBlocked};

const N: usize = 8;

#[test]
fn a_rebind_is_blocked_at_next_and_at_last_with_nothing_armed_ahead() {
    let at = |index| Index::<N>::new(index).unwrap();
    let zero = Cursor {
        last: Pointer::At(at(3)),
        next: Pointer::Zero,
    };
    assert_eq!(zero.blocks(at(3)), Some(RebindBlocked::NothingArmedAhead));
    assert_eq!(zero.blocks(at(2)), None);
    let moving = Cursor {
        last: Pointer::At(at(3)),
        next: Pointer::At(at(4)),
    };
    assert_eq!(moving.blocks(at(4)), Some(RebindBlocked::AtNext));
    assert_eq!(moving.blocks(at(3)), None);
}
