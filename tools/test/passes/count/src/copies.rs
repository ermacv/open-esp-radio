//! The copies of memory that a case makes by a call of `memcpy` or `memmove`: who made each, how many octets, how
//! often. What the compiler copies by loads and stores in place is no call, and is not seen here.

use std::collections::BTreeMap;

use oer_analysis_profile::names::{path, short};

use crate::names::{Writer, writer};

/// What a copy moves.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Moved {
    /// A value of the program's: a record, a set, a part of a machine.
    State,
    /// Octets by a slice of them: a frame's, or a header's on its way into one.
    Frame,
}

/// Copies of one length that one place in the program makes.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct Copy {
    pub(crate) moved: Moved,
    /// The function that asked for it, with its line, and the one around it.
    pub(crate) by: String,
    pub(crate) octets: u32,
}

/// How often a copy was made in a case, and the instructions of it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Copied {
    pub(crate) times: u64,
    pub(crate) instructions: u64,
}

/// The copies of a case.
pub(crate) type Copies = BTreeMap<Copy, Copied>;

/// A function around a place of the program.
#[derive(Clone)]
pub(crate) struct Around {
    pub(crate) name: String,
    /// Its file's name, and the line in it.
    pub(crate) at: String,
}

/// Whether the function of `path` copies memory.
pub(crate) fn copies(path: &str) -> bool {
    matches!(path.rsplit("::").next(), Some("memcpy" | "memmove"))
}

/// The copy of `octets` that is asked for inside `around`, the innermost first, where the packages `beside` are of a case.
pub(crate) fn copy<A: std::borrow::Borrow<Around>>(
    around: impl IntoIterator<Item = A>,
    octets: u32,
    beside: &[String],
) -> Copy {
    let mut moved = Moved::State;
    let mut by = String::new();
    for of in around {
        let Around { name, at } = of.borrow();
        let path = path(name);
        if writer(&path, beside) == Writer::Language {
            // Of a library's functions those that lie inside the first of the program's are the copy's own.
            if by.is_empty() && path.starts_with("[u8]::") {
                moved = Moved::Frame;
            }
            continue;
        }
        let name = short(&path);
        if by.is_empty() {
            by = format!("`{name}` {at}");
        } else {
            by.push_str(&format!(", in `{name}`"));
            break;
        }
    }
    Copy { moved, by, octets }
}

/// The octets of `moved` that `copies` have, and how often one is made.
pub(crate) fn total(copies: &Copies, moved: Moved) -> (u64, u64) {
    let of = copies.iter().filter(|(copy, _)| copy.moved == moved);
    of.fold((0, 0), |(octets, times), (copy, copied)| {
        (
            octets.saturating_add(copied.times.saturating_mul(copy.octets.into())),
            times.saturating_add(copied.times),
        )
    })
}

/// `copies` of `moved`, those that move the most first.
pub(crate) fn largest(copies: &Copies, moved: Moved) -> Vec<(&Copy, &Copied)> {
    let mut rows: Vec<_> = copies
        .iter()
        .filter(|(copy, _)| copy.moved == moved)
        .collect();
    rows.sort_by_key(|(copy, copied)| {
        core::cmp::Reverse(copied.times.saturating_mul(copy.octets.into()))
    });
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inside(names: &[&str], octets: u32) -> Copy {
        let around = names.iter().zip(1..).map(|(name, line)| Around {
            name: (*name).to_owned(),
            at: format!("a.rs:{line}"),
        });
        copy(around, octets, &[])
    }

    /// A value that is replaced is state, octets of a slice are a frame's, and each is of the function that is no
    /// library's, with the one around it.
    #[test]
    fn a_copy_is_of_who_asked_for_it() {
        let state = inside(
            &[
                "core::mem::replace::<oer_a::Buffer>",
                "<oer_a::book::Book<Q>>::take",
                "core::option::Option::map",
                "<oer_b::Port<Q> as oer_c::TxPort>::lend",
                "oer_d::turn",
            ],
            64,
        );
        assert_eq!(state.moved, Moved::State);
        assert_eq!(
            state.by,
            "`book::Book::take` a.rs:2, in `oer_b::Port::lend`"
        );
        let frame = inside(
            &["<[u8]>::copy_from_slice", "oer_a::plane::Linked::lay"],
            34,
        );
        assert_eq!(frame.moved, Moved::Frame);
        assert_eq!(frame.by, "`plane::Linked::lay` a.rs:2");
        // A slice's function further out has nothing to do with it.
        let within = inside(&["oer_a::f", "<[u8]>::sort"], 8);
        assert_eq!(within.moved, Moved::State);
    }

    #[test]
    fn what_moves_the_most_stands_first() {
        let of = |octets, moved| Copy {
            moved,
            by: String::new(),
            octets,
        };
        let copies = Copies::from(
            [
                (of(64, Moved::State), 1),
                (of(16, Moved::State), 8),
                (of(1_500, Moved::Frame), 1),
            ]
            .map(|(copy, times)| {
                (
                    copy,
                    Copied {
                        times,
                        instructions: 0,
                    },
                )
            }),
        );
        assert_eq!(total(&copies, Moved::State), (192, 9));
        assert_eq!(total(&copies, Moved::Frame), (1_500, 1));
        let first = largest(&copies, Moved::State);
        assert_eq!(
            first
                .iter()
                .map(|(copy, _)| copy.octets)
                .collect::<Vec<_>>(),
            [16, 64]
        );
    }

    #[test]
    fn a_function_copies_by_its_own_name() {
        assert!(copies("compiler_builtins::mem::memcpy") && copies("memmove"));
        assert!(!copies("compiler_builtins::mem::memset") && !copies("oer_a::memcpy::of"));
    }
}
