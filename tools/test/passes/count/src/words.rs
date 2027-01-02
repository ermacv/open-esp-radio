//! The words of a program's subject: whose its functions are, which steps are told apart, what its events are called, and
//! what a case may cost. They lie in a file that the program's manifest names, so this tool knows no subject. A program
//! without one is counted whole.
//!
//! A function is named by its path without what a generic was made with: `crate::module::Type::function`. Of a package it
//! is by the beginning of that path, and of several beginnings the longest has it.

use std::collections::BTreeSet;
use std::path::Path;

use oer_analysis_profile::names::path;
use serde::Deserialize;

use crate::Result;

/// So many owners have a colour on the page.
pub(crate) const MOST_OWNERS: usize = 5;

/// What a case is told by.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case", deny_unknown_fields, default)]
pub(crate) struct Words {
    /// The number of the way that the cases are counted in, from one on: who changes it so that a case's number does not compare
    /// with those before raises this by one, and the lines of the history begin anew.
    pub(crate) counting: u32,
    /// The packages that stand around what is counted, beside the program's own: a model, an allocator.
    pub(crate) around: Vec<String>,
    /// Whose work is told apart. The first has what is nobody's.
    #[serde(rename = "owner")]
    pub(crate) owners: Vec<Owner>,
    /// The functions that are told with everything under them.
    pub(crate) steps: Vec<String>,
    /// What the marks 3, 4, 5, 8 and on tell of, in this order.
    pub(crate) events: Vec<String>,
    /// The function that the evaluator enters where the program says that its device interrupts.
    pub(crate) interrupt: Option<String>,
    pub(crate) condition: Option<Condition>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) struct Owner {
    pub(crate) name: String,
    /// How the paths of its functions begin.
    #[serde(default)]
    pub(crate) of: Vec<String>,
    #[serde(default)]
    pub(crate) turn: Turn,
}

/// In whose turn an owner has what is its.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Turn {
    /// In the first's: what runs of it in the other's is of that turn's owner.
    #[default]
    First,
    /// All that runs in the other's turn, but for those who have theirs in every one.
    Other,
    Every,
}

/// What a case may cost, in cycles by the prices of an instruction.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) struct Condition {
    pub(crate) says: String,
    #[serde(rename = "price")]
    pub(crate) prices: Vec<Price>,
    #[serde(rename = "most")]
    pub(crate) most: Vec<Most>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) struct Price {
    pub(crate) name: String,
    /// Hundredths of a cycle that an instruction takes.
    pub(crate) hundredths: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) struct Most {
    /// How the names of the cases begin.
    pub(crate) cases: String,
    pub(crate) cycles: u64,
}

impl Words {
    /// Those of the file `named` in the checkout at `root`.
    ///
    /// # Errors
    ///
    /// The file is not there or not of this form.
    pub(crate) fn read(root: &Path, named: &str) -> Result<Self> {
        let text = std::fs::read_to_string(root.join(named))
            .map_err(|error| format!("{named}: {error}"))?;
        Self::of(&text).map_err(|error| format!("{named}: {error}").into())
    }

    /// The same of a revision whose words may have another form: without what does not read, where the counts are right without it.
    ///
    /// # Errors
    ///
    /// The file is not there, or does not say which packages stand around what is counted: they would be counted with it.
    pub(crate) fn read_what_is_there(root: &Path, named: &str) -> Result<Self> {
        let text = std::fs::read_to_string(root.join(named))
            .map_err(|error| format!("{named}: {error}"))?;
        Self::what_is_there(&text).map_err(|error| format!("{named}: {error}").into())
    }

    fn what_is_there(text: &str) -> Result<Self> {
        if let Ok(words) = Self::of(text) {
            return Ok(words);
        }
        let table: toml::Table = toml::from_str(text)?;
        let around = table.get("around").cloned();
        let around = around.ok_or("it does not say what stands around a case")?;
        let interrupt = table.get("interrupt").and_then(toml::Value::as_str);
        let counting = table.get("counting").and_then(toml::Value::as_integer);
        Ok(Self {
            around: around.try_into()?,
            interrupt: interrupt.map(str::to_owned),
            counting: counting.map_or(Ok(0), u32::try_from)?,
            ..Self::default()
        })
    }

    /// The number of the way of counting; the first of words that have none.
    pub(crate) fn counting(&self) -> u32 {
        self.counting.max(1)
    }

    fn of(text: &str) -> Result<Self> {
        let words: Self = toml::from_str(text)?;
        if words.owners.len() > MOST_OWNERS {
            return Err(format!("the report tells {MOST_OWNERS} owners apart at the most").into());
        }
        let others = words.owners.iter().filter(|of| of.turn == Turn::Other);
        if others.count() > 1 {
            return Err("one owner has the other's turn".into());
        }
        Ok(words)
    }

    /// Whose the function of `path` is; none where whoever called it has it.
    pub(crate) fn owner(&self, path: &str) -> Option<usize> {
        let beginnings = self.owners.iter().enumerate().flat_map(|(at, owner)| {
            let of = owner.of.iter().filter(|of| path.starts_with(of.as_str()));
            of.map(move |of| (of.len(), at))
        });
        beginnings.max().map(|(_, at)| at)
    }

    /// Who is charged for an instruction that is `of` somebody, in the first's turn or in the `other`'s.
    pub(crate) fn charged(&self, of: Option<usize>, turn: Whose) -> usize {
        let has = |at: usize| self.owners.get(at).map(|owner| owner.turn);
        let others = || {
            self.owners
                .iter()
                .position(|owner| owner.turn == Turn::Other)
        };
        match (of, turn) {
            (Some(at), _) if has(at) == Some(Turn::Every) => at,
            (_, Whose::Others) => others().or(of).unwrap_or(0),
            (_, Whose::Firsts) => of.unwrap_or(0),
        }
    }

    /// The steps that the function of `path` is, a bit each.
    pub(crate) fn steps(&self, path: &str) -> u64 {
        let name = plain(path);
        self.steps
            .iter()
            .zip(0_u32..)
            .filter(|(step, _)| **step == name)
            .fold(0, |steps, (_, bit)| {
                steps | 1_u64.checked_shl(bit).unwrap_or(0)
            })
    }

    /// Every step is one of `functions`, those of a program by their names, whether they are inlined or not.
    ///
    /// # Errors
    ///
    /// One is none of them: it was renamed or is gone, and a report without it would be read as a step that costs nothing.
    pub(crate) fn has_its_steps<'f>(
        &self,
        functions: impl IntoIterator<Item = &'f str>,
    ) -> Result<()> {
        let mut missing: BTreeSet<&str> = self.steps.iter().map(String::as_str).collect();
        for function in functions {
            if missing.is_empty() {
                break;
            }
            missing.remove(plain(&path(function)).as_str());
        }
        if missing.is_empty() {
            return Ok(());
        }
        let missing: Vec<_> = missing.into_iter().collect();
        Err(format!(
            "no function of the program is the step {}",
            missing.join(", ")
        )
        .into())
    }
}

/// In whose turn the program is: the first's, as it begins, or the other's between the marks 6 and 7.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Whose {
    Firsts,
    Others,
}

/// `path` without its closures and the numbers of its `impl` blocks.
pub(crate) fn plain(path: &str) -> String {
    let parts = path.split("::");
    let named = parts.filter(|part| !part.is_empty() && !part.starts_with('{'));
    named.collect::<Vec<_>>().join("::")
}

/// The last name of a step: what the report calls it.
pub(crate) fn last(step: &str) -> &str {
    step.rsplit("::").next().unwrap_or(step)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = r#"
steps = ["oer_a::engine::Engine::intake", "oer_a::publish"]

[[owner]]
name = "the engine"
of = ["oer_a"]

[[owner]]
name = "the driver"
of = ["oer_a_driver", "oer_b"]

[[owner]]
name = "the other's turn"
turn = "other"

[[owner]]
name = "the network"
of = ["oer_n"]
turn = "every"
"#;

    /// A step is the function of that whole path, and no other function of its last name.
    #[test]
    fn a_step_is_one_function_and_not_its_namesakes() {
        let words = Words::of(TEXT).unwrap();
        assert_eq!(words.steps("oer_a::engine::Engine::intake"), 1);
        assert_eq!(words.steps("oer_a::engine::Engine::intake::{closure#0}"), 1);
        assert_eq!(words.steps("oer_a::publish"), 2);
        assert_eq!(words.steps("oer_b::ring::Ring::publish"), 0);
    }

    #[test]
    fn a_step_that_no_function_is_refuses_the_program() {
        let words = Words::of(TEXT).unwrap();
        let intake = "<oer_a::engine::Engine<oer_c::Port, 4>>::intake::<oer_c::X>";
        let publish = "oer_a::publish::<u8>";
        assert!(words.has_its_steps([intake, publish]).is_ok());
        let refused = words
            .has_its_steps([intake, "oer_b::publish"])
            .unwrap_err()
            .to_string();
        assert!(
            refused.contains("oer_a::publish") && !refused.contains("intake"),
            "{refused}"
        );
    }

    /// The longest beginning has a function, and the turn that runs has what is not its owner's everywhere.
    #[test]
    fn an_instruction_is_charged_to_one_owner() {
        let words = Words::of(TEXT).unwrap();
        let [engine, driver, others, network] = [0, 1, 2, 3];
        assert_eq!(words.owner("oer_a::engine::f"), Some(engine));
        assert_eq!(words.owner("oer_a_driver::f"), Some(driver));
        assert_eq!(words.owner("core::ptr::read"), None);
        for (of, firsts, in_others) in [
            (Some(engine), engine, others),
            (Some(driver), driver, others),
            (None, engine, others),
            (Some(network), network, network),
        ] {
            assert_eq!(words.charged(of, Whose::Firsts), firsts);
            assert_eq!(words.charged(of, Whose::Others), in_others);
        }
    }

    #[test]
    fn a_file_that_is_not_of_its_form_is_refused() {
        let owner = "[[owner]]\nname = \"a\"\n";
        for text in [
            "stpes = []".to_owned(),
            owner.repeat(MOST_OWNERS + 1),
            format!("{owner}turn = \"other\"\n").repeat(2),
        ] {
            assert!(Words::of(&text).is_err(), "{text}");
        }
    }

    /// Words of another form are read as far as a count is right without the rest.
    #[test]
    fn words_of_another_revision_lose_their_owners_and_no_count() {
        let whole = Words::what_is_there(TEXT).unwrap();
        assert_eq!((whole.owners.len(), whole.counting()), (4, 1));
        let other =
            "counting = 3\naround = [\"oer_m\"]\ninterrupt = \"entry\"\nowner = \"another form\"\n";
        let words = Words::what_is_there(other).unwrap();
        assert_eq!(words.around, ["oer_m"]);
        assert_eq!(words.interrupt.as_deref(), Some("entry"));
        assert_eq!((words.owners.len(), words.counting()), (0, 3));
        let refused = Words::what_is_there("owner = \"another form\"\n").unwrap_err();
        assert!(refused.to_string().contains("around"), "{refused}");
    }
}
