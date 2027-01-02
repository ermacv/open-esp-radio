//! The text of a scenario: its parts, its lines and its lists of numbers, by one grammar for every subject. What the words of a
//! line mean is the subject's ([`crate::radio`]), and nothing here knows one.
//!
//! ```text
//! scenario sent-by-turns
//! of access point
//!
//! there
//!   clients 1 2 4 8 15
//!
//! go
//!   program sends 1 4 8 32 datagrams to each client by turns
//!   air ends
//! ```

use crate::Result;

/// A line of a part: its place in the file and its words. What goes on in the next line, further in, is of it.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Line {
    pub(crate) at: usize,
    pub(crate) words: Vec<String>,
}

impl Line {
    pub(crate) fn words(&self) -> Vec<&str> {
        self.words.iter().map(String::as_str).collect()
    }
}

/// A scenario as it is written.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Scenario {
    /// Its file, for what is said of a line.
    pub(crate) file: String,
    pub(crate) name: String,
    /// Whose words the rest is in.
    pub(crate) of: String,
    /// What stands for the whole of it.
    pub(crate) there: Vec<Line>,
    /// Steps once, which are not counted.
    pub(crate) before: Vec<Line>,
    /// The steps of one go.
    pub(crate) go: Vec<Line>,
}

/// One choice of the lists of a scenario: each by its name, with its number.
pub(crate) type Choice = Vec<(String, u64)>;

impl Scenario {
    /// What `text`, the file `file`, says.
    ///
    /// # Errors
    ///
    /// It is of another form: with the file, the line and why.
    pub(crate) fn read(file: &str, text: &str) -> Result<Self> {
        let mut scenario = Self {
            file: file.to_owned(),
            ..Self::default()
        };
        let mut part: Option<&str> = None;
        // How far in the lines of a part begin.
        let mut inside = 0;
        for (at, line) in (1..).zip(text.lines()) {
            let line = line.split('#').next().unwrap_or("").trim_end();
            let words: Vec<String> = spoken(line);
            let Some(first) = words.first() else { continue };
            let deep = line.len().saturating_sub(line.trim_start().len());
            if deep == 0 {
                inside = 0;
                let rest = words.get(1..).unwrap_or_default().join(" ");
                match first.as_str() {
                    "scenario" => scenario.name = rest,
                    "of" => scenario.of = rest,
                    "there" | "before" | "go" if rest.is_empty() => {
                        part = ["there", "before", "go"].into_iter().find(|of| of == first);
                    }
                    _ => {
                        return scenario
                            .refuse(at, "a scenario has the parts there, before and go");
                    }
                }
                continue;
            }
            let lines = match part {
                Some("there") => &mut scenario.there,
                Some("before") => &mut scenario.before,
                Some(_) => &mut scenario.go,
                None => return scenario.refuse(at, "a step stands in a part"),
            };
            if inside != 0 && deep > inside {
                if let Some(last) = lines.last_mut() {
                    last.words.extend(words);
                }
                continue;
            }
            inside = deep;
            lines.push(Line { at, words });
        }
        let named = file.rsplit('/').next().unwrap_or(file);
        if named.strip_suffix(".pass") != Some(scenario.name.as_str()) {
            return scenario.refuse(1, "a scenario has the name of its file");
        }
        if scenario.of.is_empty() || scenario.go.is_empty() {
            return scenario.refuse(1, "a scenario says of what it is, and what goes on in a go");
        }
        Ok(scenario)
    }

    /// The refusal of the line `at`, for `why`.
    pub(crate) fn refuse<T>(&self, at: usize, why: &str) -> Result<T> {
        Err(format!("{}:{at}: {why}", self.file).into())
    }

    /// Every choice of its lists, each with the scenario that has one number in the place of each: the first list goes the
    /// slowest. One without a list is its own one choice.
    pub(crate) fn choices(&self) -> Vec<(Choice, Self)> {
        self.chosen(None)
    }

    /// The one choice that has `numbers` in the places of its lists, be they in the lists or not; none where it has not so
    /// many lists.
    pub(crate) fn choice_at(&self, numbers: &[u64]) -> Option<(Choice, Self)> {
        let only = self.chosen(Some(numbers)).pop();
        only.filter(|(choice, _)| choice.len() == numbers.len())
    }

    /// Every choice, or the one of the numbers that are `asked` as far as they go.
    fn chosen(&self, asked: Option<&[u64]>) -> Vec<(Choice, Self)> {
        let mut done = Vec::new();
        let mut left = vec![(Choice::new(), self.clone())];
        while let Some((choice, scenario)) = left.pop() {
            let Some((line, from, numbers)) = scenario.first_list() else {
                done.push((choice, scenario));
                continue;
            };
            // The lists are taken in their order, so the next number is for this one.
            let wanted = match asked {
                Some(asked) => asked.get(choice.len()).map_or(Vec::new(), |one| vec![*one]),
                None => numbers.clone(),
            };
            for number in wanted.iter().rev() {
                let mut one = scenario.clone();
                let mut choice = choice.clone();
                if let Some(line) = one.lines().nth(line) {
                    let to = from.saturating_add(numbers.len());
                    // By the word behind it, as `1 8 datagrams`, or where it ends its line by that before, as `clients 1 2`.
                    let behind = line.words.get(to).filter(|word| *word != ",");
                    let before = from.checked_sub(1).and_then(|at| line.words.get(at));
                    let axis = behind.or(before).cloned().unwrap_or_default();
                    line.words.splice(from..to, [number.to_string()]);
                    choice.push((axis, *number));
                }
                left.push((choice, one));
            }
        }
        done
    }

    fn lines(&mut self) -> impl Iterator<Item = &mut Line> {
        let parts = [&mut self.there, &mut self.before, &mut self.go];
        parts.into_iter().flatten()
    }

    /// The lines of all its parts.
    fn parts(&self) -> impl Iterator<Item = &Line> {
        [&self.there, &self.before, &self.go].into_iter().flatten()
    }

    /// The first list of numbers: its line among all, the place of its first word, and the numbers.
    fn first_list(&self) -> Option<(usize, usize, Vec<u64>)> {
        let mut lines = self.parts().enumerate();
        lines.find_map(|(at, line)| {
            let (from, numbers) = list_in(line)?;
            Some((at, from, numbers))
        })
    }
}

/// The first list of two numbers or more in `line`: the place of its first word, and the numbers.
fn list_in(line: &Line) -> Option<(usize, Vec<u64>)> {
    let numbers: Vec<Option<u64>> = line.words.iter().map(|word| word.parse().ok()).collect();
    let from = numbers
        .windows(2)
        .position(|pair| matches!(pair, [Some(_), Some(_)]))?;
    let list = numbers.iter().skip(from).map_while(|number| *number);
    Some((from, list.collect()))
}

/// The words of `line`; a comma is one.
fn spoken(line: &str) -> Vec<String> {
    let line = line.replace(',', " , ");
    line.split_whitespace().map(str::to_owned).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "\
scenario sent-by-turns   # the file's name
of access point

there
  clients 1 2

go
  # what is counted
  program sends 1 8 datagrams
    of 1460 octets to client 1, from socket 1
  air ends
";

    fn read(text: &str) -> Result<Scenario> {
        Scenario::read("a/sent-by-turns.pass", text)
    }

    #[test]
    fn a_text_is_read_by_its_parts_and_a_step_goes_on_further_in() {
        let scenario = read(TEXT).unwrap();
        assert_eq!(scenario.of, "access point");
        assert_eq!(scenario.there.len(), 1);
        let steps: Vec<_> = scenario
            .go
            .iter()
            .map(|line| (line.at, line.words.join(" ")))
            .collect();
        let first =
            "program sends 1 8 datagrams of 1460 octets to client 1 , from socket 1".to_owned();
        assert_eq!(steps, [(9, first), (11, "air ends".to_owned())]);
    }

    /// Two lists are every choice of both, the first the slowest, and a number behind a word of its own is no list.
    #[test]
    fn lists_of_numbers_are_every_choice_of_them() {
        let scenario = read(TEXT).unwrap();
        let choices = scenario.choices();
        let named: Vec<_> = choices
            .iter()
            .map(|(choice, one)| {
                let said = choice.iter().map(|(axis, at)| format!("{axis} {at}"));
                (
                    said.collect::<Vec<_>>().join(", "),
                    one.go[0].words[2].clone(),
                )
            })
            .collect();
        let expected = [
            ("clients 1, datagrams 1", "1"),
            ("clients 1, datagrams 8", "8"),
            ("clients 2, datagrams 1", "1"),
            ("clients 2, datagrams 8", "8"),
        ];
        let expected = expected.map(|(said, number)| (said.to_owned(), number.to_owned()));
        assert_eq!(named, expected);
    }

    #[test]
    fn a_choice_is_made_at_numbers_that_no_list_has() {
        let scenario = read(TEXT).unwrap();
        let (choice, one) = scenario.choice_at(&[3, 5]).expect("a number for each list");
        assert_eq!(
            choice,
            [("clients".to_owned(), 3), ("datagrams".to_owned(), 5)]
        );
        assert_eq!((&*one.there[0].words[1], &*one.go[0].words[2]), ("3", "5"));
        for numbers in [&[3][..], &[3, 5, 7]] {
            assert!(scenario.choice_at(numbers).is_none(), "{numbers:?}");
        }
    }

    #[test]
    fn what_is_not_of_the_form_is_refused_by_its_line() {
        for (text, says) in [
            (
                "scenario other\nof station\ngo\n  a\n",
                "a/sent-by-turns.pass:1: a scenario has the name",
            ),
            (
                "scenario sent-by-turns\nof station\n",
                ":1: a scenario says of what it is",
            ),
            (
                "scenario sent-by-turns\nof station\nbeside\n  a\n",
                ":3: a scenario has the parts",
            ),
            (
                "scenario sent-by-turns\n  a\n",
                ":2: a step stands in a part",
            ),
        ] {
            let refused = read(text).unwrap_err().to_string();
            assert!(refused.contains(says), "{refused}");
        }
    }
}
