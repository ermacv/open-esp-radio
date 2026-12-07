use super::*;
use crate::tests::{RET, RODATA, Rodata, Symbol, TEXT, built, with_facts};

/// Two functions of two words, `f` at `TEXT` and `g` 8 bytes on, and
/// `words` in `.rodata` with a relocation each, under `objects`.
fn held(words: &[u32], objects: &[(&'static str, u32, u32)]) -> Census {
    let relocated: Vec<usize> = (0..words.len()).collect();
    let elf = built(
        TEXT,
        &[
            Symbol {
                name: "f",
                words: vec![0x0000_0013, RET],
                frame: Some(0),
            },
            Symbol {
                name: "g",
                words: vec![0x0000_0013, RET],
                frame: Some(0),
            },
        ],
        &Rodata {
            words,
            relocated: &relocated,
            objects,
        },
    );
    with_facts(&elf, |image| census(image, &mut Work::new(u64::MAX))).unwrap()
}

#[test]
fn a_word_outside_every_object_puts_its_function_in_u() {
    let found = held(&[TEXT + 8], &[]);
    assert_eq!(found.set(), Some(BTreeSet::from([TEXT + 8])), "{found:?}");
    assert_eq!(
        found.members[&(TEXT + 8)],
        BTreeSet::from([Holding::Word { address: RODATA }])
    );
}

#[test]
fn a_word_of_an_object_no_code_reaches_leaves_u() {
    // A table only the host reads, as the level tasks' table is.
    let found = held(&[TEXT + 8], &[("table", 0, 4)]);
    assert_eq!(found.set(), Some(BTreeSet::new()), "{found:?}");
}

#[test]
fn an_address_inside_a_function_held_outside_a_table_is_refused() {
    let found = held(&[TEXT + 4], &[]);
    assert_eq!(found.set(), None);
    assert_eq!(
        found.refusals,
        BTreeSet::from([Refusal::Interior {
            word: RODATA,
            address: TEXT + 4,
        }])
    );
}

#[test]
fn a_compiler_table_no_code_reaches_holds_no_member_and_marks_its_function() {
    let found = held(&[TEXT + 4, TEXT], &[(".LJTI0_0", 0, 0)]);
    assert!(found.refusals.is_empty(), "{found:?}");
    assert!(found.members.is_empty(), "{found:?}");
    assert_eq!(found.interior, BTreeSet::from([TEXT]));
}
