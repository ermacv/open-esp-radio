//! What a reader asks for by a name and a point: whether there is such a case, and which are near where there is none.

use std::collections::BTreeSet;

use crate::growth::Point;

/// The point that is asked of a way that grows: a number for each of its axes, in their order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct At(pub(crate) Vec<u64>);

impl At {
    /// The numbers of `text`, as `8` or `2,32`.
    pub(crate) fn read(text: &str) -> Result<Self, String> {
        let numbers = text.split(',').map(|number| number.trim().parse());
        let numbers: Result<Vec<u64>, _> = numbers.collect();
        numbers.map(Self).map_err(|_| {
            format!("\"{text}\" is no point: it has a number for each axis, as 8 or 2,32")
        })
    }

    /// Whether `point` is this one.
    pub(crate) fn is(&self, point: &Point) -> bool {
        point.at.iter().map(|(_, number)| number).eq(&self.0)
    }
}

/// What a program has: a case by itself, or a way with the names of its axes.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct Known {
    pub(crate) name: String,
    pub(crate) axes: Vec<String>,
}

impl Known {
    /// Its name, and where it grows by what.
    fn says(&self) -> String {
        match self.axes.as_slice() {
            [] => self.name.clone(),
            axes => format!("{} (by {})", self.name, axes.join(", ")),
        }
    }
}

/// So many near names are told.
const NEAR: usize = 8;

/// Why nothing was counted where a case is `asked` for, `at` a point or as it stands, among those that are `known`.
pub(crate) fn refusal(asked: &str, at: Option<&At>, known: &BTreeSet<Known>) -> String {
    let named: Vec<&Known> = known.iter().filter(|of| of.name.contains(asked)).collect();
    if let (Some(At(numbers)), false) = (at, named.is_empty()) {
        let says: Vec<_> = named.iter().take(NEAR).map(|of| of.says()).collect();
        return format!(
            "no case with \"{asked}\" in its name has a point of {} numbers; there are: {}",
            numbers.len(),
            says.join("; ")
        );
    }
    let mut near: Vec<(usize, &Known)> = known
        .iter()
        .map(|of| (alike(asked, &of.name), of))
        .filter(|(alike, _)| *alike != 0)
        .collect();
    near.sort_by_key(|(alike, of)| (core::cmp::Reverse(*alike), of.name.len()));
    let says: Vec<_> = near.iter().take(NEAR).map(|(_, of)| of.says()).collect();
    if says.is_empty() {
        let whose: BTreeSet<&str> = known.iter().map(|of| first(&of.name)).collect();
        return format!(
            "no case has \"{asked}\" in its name, and none is near; the {} there are begin with: {}",
            known.len(),
            whose.into_iter().collect::<Vec<_>>().join(", ")
        );
    }
    format!(
        "no case has \"{asked}\" in its name; near are: {}",
        says.join("; ")
    )
}

/// Whose a case is: what stands before its comma, or its first word.
fn first(name: &str) -> &str {
    let whose = name.split_once(',').map(|(whose, _)| whose);
    whose.or_else(|| name.split(' ').next()).unwrap_or(name)
}

/// How many of the words of `asked` stand in `name`, as they are or with a letter or two amiss.
fn alike(asked: &str, name: &str) -> usize {
    let words = |text: &str| -> Vec<String> {
        text.split(|letter: char| !letter.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(str::to_lowercase)
            .collect()
    };
    let there = words(name);
    let is_there = |word: &String| {
        there
            .iter()
            .any(|other| amiss(word, other) <= word.len() / 4)
    };
    words(asked).iter().filter(|word| is_there(word)).count()
}

/// How many letters are put in, left out or changed from `one` to `other`.
fn amiss(one: &str, other: &str) -> usize {
    let mut row: Vec<usize> = (0..=other.chars().count()).collect();
    for (at, letter) in one.chars().enumerate() {
        // What stood over the cell before this one.
        let mut over = at;
        let mut before = at.saturating_add(1);
        if let Some(first) = row.first_mut() {
            *first = before;
        }
        for (cell, with) in row.iter_mut().skip(1).zip(other.chars()) {
            let changed = over.saturating_add(usize::from(letter != with));
            over = *cell;
            *cell = changed
                .min(before.saturating_add(1))
                .min(cell.saturating_add(1));
            before = *cell;
        }
    }
    row.last().copied().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known() -> BTreeSet<Known> {
        let of = |name: &str, axes: &[&str]| Known {
            name: name.to_owned(),
            axes: axes.iter().map(|axis| (*axis).to_owned()).collect(),
        };
        [
            of("port received 1", &[]),
            of("station, received", &["datagrams"]),
            of("station, sent", &["datagrams"]),
            of("access point, received by turns", &["clients", "datagrams"]),
        ]
        .into()
    }

    #[test]
    fn letters_that_are_amiss_are_counted() {
        for (one, other, count) in [
            ("received", "received", 0),
            ("recieved", "received", 2),
            ("sent", "send", 1),
            ("", "ab", 2),
            ("abc", "", 3),
        ] {
            assert_eq!(amiss(one, other), count, "{one} {other}");
        }
    }

    #[test]
    fn a_name_that_is_not_there_is_refused_with_those_that_are_near() {
        let said = refusal("station, recieved", None, &known());
        assert!(said.contains("\"station, recieved\""), "{said}");
        let first = said
            .find("station, received (by datagrams)")
            .expect("the nearest");
        // What shares one word of the two stands behind it.
        assert!(said.find("station, sent").expect("near") > first, "{said}");
        let far = refusal("zzz", None, &known());
        assert!(
            far.contains("begin with: access point, port, station"),
            "{far}"
        );
    }

    #[test]
    fn a_point_is_a_number_for_each_axis() {
        assert_eq!(At::read("8"), Ok(At(vec![8])));
        assert_eq!(At::read("2, 32"), Ok(At(vec![2, 32])));
        assert!(At::read("two").is_err());
        let said = refusal("received", Some(&At(vec![1, 2, 3])), &known());
        for part in [
            "a point of 3 numbers",
            "access point, received by turns (by clients, datagrams)",
        ] {
            assert!(said.contains(part), "{said}");
        }
    }
}
