//! The code that no case runs: the functions of the programs that are an owner's and that no case entered, in the count, in what
//! goes before it, or in the setting up.

use std::collections::BTreeMap;

use crate::document::{Block, Column, Table};
use crate::report::heads;

/// A function of a program.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Function {
    /// Whose it is, by the words.
    pub(crate) owner: String,
    pub(crate) octets: u64,
    /// What its author said of its place: `hot 1`, `uncached`.
    pub(crate) marked: Option<String>,
    pub(crate) ran: bool,
}

/// The functions of all programs by their paths: one that a case of any entered is run.
#[derive(Debug, Default)]
pub(crate) struct Functions(BTreeMap<String, Function>);

impl Functions {
    /// `function`, whose path is `path`: another copy of it, made with other types or in another program, is the same one.
    pub(crate) fn add(&mut self, path: String, function: Function) {
        match self.0.get_mut(&path) {
            Some(known) => {
                known.ran |= function.ran;
                known.octets = known.octets.max(function.octets);
                known.marked = known.marked.take().or(function.marked);
            }
            None => {
                self.0.insert(path, function);
            }
        }
    }

    /// Those that no case entered, `most` of them: the marked ones first, then the largest.
    pub(crate) fn blocks(&self, most: usize) -> Vec<Block> {
        if self.0.is_empty() {
            return Vec::new();
        }
        let mut never: Vec<_> = self.0.iter().filter(|(_, of)| !of.ran).collect();
        never.sort_by_key(|(path, of)| (of.marked.is_none(), core::cmp::Reverse(of.octets), *path));
        let octets: u64 = never.iter().map(|(_, of)| of.octets).sum();
        let all: u64 = self.0.values().map(|of| of.octets).sum();
        let says = format!(
            "The code that no case runs: {} of {} functions that the words give an owner, {octets} of {all} octets. A function that is \
             inlined everywhere is not among them, for it has no place of its own. Those that are marked for a place come first.",
            never.len(),
            self.0.len(),
        );
        let rows = never.into_iter().take(most).map(|(path, of)| {
            vec![
                format!("`{path}`"),
                of.owner.clone(),
                of.marked.clone().unwrap_or_default(),
                of.octets.to_string(),
            ]
        });
        let table = Table {
            heads: heads([
                ("function", Column::Text),
                ("whose", Column::Text),
                ("marked", Column::Text),
                ("octets", Column::Number),
            ]),
            rows: rows.collect(),
        };
        vec![
            Block::Says(says),
            Block::Folds("what no case runs".to_owned(), vec![Block::Table(table)]),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A function that one copy of ran is run; of the others the marked stand first, and then the largest.
    #[test]
    fn what_no_copy_of_ran_is_told() {
        let of = |octets, ran, marked: Option<&str>| Function {
            owner: "the engine".to_owned(),
            octets,
            marked: marked.map(str::to_owned),
            ran,
        };
        let mut functions = Functions::default();
        for (path, function) in [
            ("oer_a::small", of(8, false, None)),
            ("oer_a::large", of(80, false, None)),
            ("oer_a::hot", of(4, false, Some("hot 1"))),
            ("oer_a::both", of(16, false, None)),
            ("oer_a::both", of(24, true, None)),
        ] {
            functions.add(path.to_owned(), function);
        }
        let text = crate::document::markdown(&functions.blocks(2));
        assert!(text.contains("3 of 4 functions"), "{text}");
        assert!(text.contains("92 of 116 octets"), "{text}");
        let rows =
            "| `oer_a::hot` | the engine | hot 1 | 4 |\n| `oer_a::large` | the engine | | 80 |\n";
        assert!(text.contains(rows) && !text.contains("small"), "{text}");
    }
}
