//! Which functions of an image are those of a path.
//!
//! The program of a role and an image are built apart, so a symbol of one is none of the other's: the two meet by the
//! path of a function without its types.

use std::collections::BTreeMap;

use crate::form::Function;

/// A function of an image that nobody gave a place, in an input section of its own.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Candidate {
    /// Its path without types.
    pub name: String,
    pub octets: u32,
}

/// What an image has in the place of a function of the path, by the places of its functions among the candidates.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Found {
    /// The one function of its name.
    One(usize),
    /// Several of its name: instances by other types, of which nothing says which one runs.
    Several(Vec<usize>),
    /// None of its name, and this one has the most of it inlined.
    Holder(usize),
    /// Nothing, or a name that tells no function from another.
    Nothing,
}

/// What the compiler names every destructor of a type: an image has as many as types.
const NAMES_NOTHING: [&str; 1] = ["core::ptr::drop_glue"];

/// What `there` has for each of `functions`. `holder` says for a name that no candidate has which of them has the most
/// of its code inlined.
pub fn find(
    functions: &[Function],
    there: &[Candidate],
    holder: impl Fn(&str) -> Option<usize>,
) -> Vec<Found> {
    let mut by_name: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (at, candidate) in there.iter().enumerate() {
        by_name.entry(&candidate.name).or_default().push(at);
    }
    let of = |function: &Function| {
        let name = function.name.as_str();
        if NAMES_NOTHING.contains(&name) {
            return Found::Nothing;
        }
        match by_name.get(name).map(Vec::as_slice) {
            Some([one]) => Found::One(*one),
            Some(several) => Found::Several(several.to_vec()),
            None => holder(name).map_or(Found::Nothing, Found::Holder),
        }
    };
    functions.iter().map(of).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_function_is_found_by_its_name_or_by_who_holds_it() {
        let function = |name: &str| Function {
            name: name.into(),
            octets: 8,
        };
        let candidate = |name: &str| Candidate {
            name: name.into(),
            octets: 8,
        };
        let there = [
            "a::one",
            "b::made",
            "b::made",
            "core::ptr::drop_glue",
            "c::host",
        ]
        .map(candidate);
        let asked = [
            "a::one",
            "b::made",
            "c::inlined",
            "gone",
            "core::ptr::drop_glue",
        ]
        .map(function);
        let holder = |name: &str| (name == "c::inlined").then_some(4);
        assert_eq!(
            find(&asked, &there, holder),
            [
                Found::One(0),
                Found::Several(vec![1, 2]),
                Found::Holder(4),
                Found::Nothing,
                Found::Nothing,
            ]
        );
    }
}
