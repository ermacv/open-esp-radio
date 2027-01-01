//! What each address of a program is, by numbers: read of the debug information once, for all its cases. The names of the
//! numbers are asked for as a case is over.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use oer_analysis_profile::names::{path, short};
use oer_ip_espressif_cache_block::LINE_BYTES as LINE;

use crate::copies::{self, Around};
use crate::image::{At, Image};
use crate::names::{Writer, writer};
use crate::never::{Function, Functions};
use crate::words::{Whose, Words, plain};

/// The functions of one list of the report by their numbers, and by a number of its own each line that one runs through.
#[derive(Default)]
pub(crate) struct Names {
    places: BTreeMap<String, usize>,
    names: Vec<String>,
    lines: BTreeMap<(usize, u32), usize>,
}

impl Names {
    /// The number of the function `name`.
    pub(crate) fn of(&mut self, name: String) -> usize {
        let next = self.names.len();
        let at = *self.places.entry(name.clone()).or_insert(next);
        if at == next {
            self.names.push(name);
        }
        at
    }

    /// The number of `line` in the function of number `of`.
    pub(crate) fn line(&mut self, of: usize, line: u32) -> usize {
        let next = self.lines.len();
        *self.lines.entry((of, line)).or_insert(next)
    }

    /// The name of the function of number `at`.
    pub(crate) fn name(&self, at: usize) -> Option<&str> {
        self.names.get(at).map(String::as_str)
    }
}

/// A function that an instruction is laid to, and its line in it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct In {
    pub(crate) function: usize,
    pub(crate) line: usize,
}

/// What an address of the program is.
#[derive(Clone, Copy)]
pub(crate) struct Place {
    /// The function of the image that holds it, among [`Places::placed`], and that one's octets.
    pub(crate) placed: In,
    pub(crate) octets: u32,
    /// The innermost function around it that is no library's, if one is inlined there, among [`Places::written`].
    pub(crate) written: Option<(In, Writer)>,
    /// Its place among the owners of the words.
    pub(crate) owner: Option<usize>,
    /// The steps that it lies in, a bit each.
    pub(crate) steps: u64,
    /// Whether the function that holds it copies memory.
    pub(crate) copies: bool,
    /// The number of its chain ([`Places::chain`]).
    chain: usize,
}

/// Chains of functions by their numbers, each kept once.
#[derive(Default)]
struct Chains {
    known: BTreeMap<Arc<[usize]>, usize>,
    chains: Vec<Arc<[usize]>>,
}

/// The addresses of a program.
pub(crate) struct Places<'a> {
    image: &'a Image,
    words: &'a Words,
    /// The packages that stand around what is counted.
    around: &'a [String],
    /// The lowest address of its code, and a place for each halfword from there.
    first: u32,
    places: Vec<OnceLock<Place>>,
    placed: Mutex<Names>,
    written: Mutex<Names>,
    /// The written functions by their whole paths, and the chains of them that the addresses have.
    paths: Mutex<Names>,
    chains: Mutex<Chains>,
    /// By the halfword of the code whether a case ran it.
    ran: Mutex<Vec<bool>>,
    /// The functions around an address that asks for a copy.
    asking: Mutex<BTreeMap<u32, Arc<[Around]>>>,
}

/// What a worker that panicked left is whole: each change of it is one.
fn held<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<'a> Places<'a> {
    pub(crate) fn of(image: &'a Image, words: &'a Words, around: &'a [String]) -> Self {
        let (first, octets) = image.code();
        let halves = usize::try_from(octets / 2).unwrap_or(0).saturating_add(1);
        Self {
            image,
            words,
            around,
            first: first & !1,
            places: (0..halves).map(|_| OnceLock::new()).collect(),
            placed: Mutex::default(),
            written: Mutex::default(),
            paths: Mutex::default(),
            chains: Mutex::default(),
            ran: Mutex::new(vec![false; halves]),
            asking: Mutex::default(),
        }
    }

    pub(crate) const fn around(&self) -> &'a [String] {
        self.around
    }

    /// The place of `pc` among the halfwords of the code.
    pub(crate) fn half(&self, pc: u32) -> usize {
        usize::try_from(pc.wrapping_sub(self.first) / 2).unwrap_or(usize::MAX)
    }

    pub(crate) const fn halves(&self) -> usize {
        self.places.len()
    }

    /// A case ran these halfwords of the code.
    pub(crate) fn ran(&self, by: &[bool]) {
        for (ran, by) in held(&self.ran).iter_mut().zip(by) {
            *ran |= by;
        }
    }

    /// The functions of the program that the words give an owner, and whether a case ran each, are added to `all`.
    pub(crate) fn functions(&self, all: &mut Functions) {
        let ran = held(&self.ran);
        for function in &self.image.functions {
            let path = plain(&path(&function.name));
            if writer(&path, self.around) != Writer::Ours {
                continue;
            }
            let owner = self.words.owner(&path);
            let Some(owner) = owner.and_then(|at| self.words.owners.get(at)) else {
                continue;
            };
            let from = self.half(function.begins);
            let to = self.half(function.begins.saturating_add(function.octets));
            let ran = ran.get(from..to).is_some_and(|ran| ran.contains(&true));
            let octets = function.octets.into();
            let marked = self.image.marked(function.begins).map(str::to_owned);
            let owner = owner.name.clone();
            all.add(
                path,
                Function {
                    owner,
                    octets,
                    marked,
                    ran,
                },
            );
        }
    }

    /// What `pc` is.
    pub(crate) fn place(&self, pc: u32) -> Place {
        match self.places.get(self.half(pc)) {
            Some(place) => *place.get_or_init(|| self.read(pc)),
            // Of no segment that runs: the machine stops there.
            None => self.read(pc),
        }
    }

    /// The functions around `pc` that are counted, each by the number of its path, from the one that the image has a place of
    /// down to the one that is inlined the deepest. A library's is none of them, unless it is the image's own there.
    pub(crate) fn chain(&self, pc: u32) -> Arc<[usize]> {
        let at = self.place(pc).chain;
        held(&self.chains)
            .chains
            .get(at)
            .cloned()
            .unwrap_or_default()
    }

    /// The path of this number.
    pub(crate) fn path(&self, number: usize) -> String {
        held(&self.paths)
            .name(number)
            .unwrap_or_default()
            .to_owned()
    }

    /// Who is charged for the function of `path` in `turn`; none where whoever called it is.
    pub(crate) fn owner(&self, path: &str, turn: Whose) -> Option<usize> {
        let owner = self.words.owner(path)?;
        Some(self.words.charged(Some(owner), turn))
    }

    /// The addresses of the function that holds `pc`.
    pub(crate) fn around_of(&self, pc: u32) -> Option<(u32, u32)> {
        let function = self.image.function_at(pc)?;
        let ends = function.begins.saturating_add(function.octets);
        Some((function.begins, ends))
    }

    /// The number of `line` in the written function of number `of`, for one that its callers name.
    pub(crate) fn line(&self, of: usize, line: u32) -> usize {
        held(&self.written).line(of, line)
    }

    /// `had`, which was counted by the numbers of the image's functions, by their names.
    pub(crate) fn by_placed<T>(
        &self,
        had: impl Iterator<Item = (usize, T)>,
    ) -> BTreeMap<String, T> {
        by(&held(&self.placed), had)
    }

    /// The same by the numbers of the functions as they were written.
    pub(crate) fn by_written<T>(
        &self,
        had: impl Iterator<Item = (usize, T)>,
    ) -> BTreeMap<String, T> {
        by(&held(&self.written), had)
    }

    /// The functions around `site`, the innermost first, with the file and the line of each.
    pub(crate) fn asking(&self, site: u32) -> Arc<[Around]> {
        if let Some(around) = held(&self.asking).get(&site) {
            return around.clone();
        }
        let around: Arc<[Around]> = self
            .image
            .frames(At::new(site))
            .into_iter()
            .filter_map(|frame| {
                let file = frame.file.unwrap_or_default();
                let file = file.rsplit('/').next().unwrap_or("");
                Some(Around {
                    name: frame.function?,
                    at: format!("{file}:{}", frame.line.unwrap_or(0)),
                })
            })
            .collect();
        held(&self.asking).insert(site, around.clone());
        around
    }

    fn read(&self, pc: u32) -> Place {
        let line = pc / LINE;
        let function = self.image.function_at(pc);
        let name = path(function.map_or("?", |function| function.name.as_str()));
        let frames = self.image.frames(At::new(pc));
        let functions = frames.into_iter().filter_map(|frame| frame.function);
        let mut around: Vec<String> = functions.map(|name| path(&name)).collect();
        if around.is_empty() {
            around.push(name.clone());
        }
        let number = |of: &Mutex<Names>, path: &str| {
            let mut names = held(of);
            let function = names.of(short(path));
            let line = names.line(function, line);
            In { function, line }
        };
        let whole = (writer(&name, self.around) == Writer::Language).then_some(&name);
        let inlined = around.iter().rev();
        let inlined = inlined.filter(|path| writer(path, self.around) == Writer::Ours);
        let chain: Arc<[usize]> = {
            let mut paths = held(&self.paths);
            whole
                .into_iter()
                .chain(inlined)
                .map(|path| paths.of(plain(written_in(path))))
                .collect()
        };
        let chain = {
            let mut chains = held(&self.chains);
            let next = chains.chains.len();
            let at = *chains.known.entry(chain.clone()).or_insert(next);
            if at == next {
                chains.chains.push(chain);
            }
            at
        };
        let mut place = Place {
            chain,
            placed: number(&self.placed, &name),
            octets: function.map_or(0, |function| function.octets),
            written: None,
            owner: None,
            steps: 0,
            copies: copies::copies(&name),
        };
        for path in &around {
            let by = writer(path, self.around);
            if by == Writer::Language {
                continue;
            }
            if place.owner.is_none() {
                place.owner = self.words.owner(path);
            }
            if by == Writer::Ours {
                place.steps |= self.words.steps(path);
            }
            if place.written.is_none() {
                place.written = Some((number(&self.written, path), by));
            }
        }
        place
    }
}

/// The function that `path` was written in: of a closure, and of what the compiler makes to call it, the one around it.
fn written_in(path: &str) -> &str {
    path.split("::{closure").next().unwrap_or(path)
}

/// `had` by the names of its numbers.
fn by<T>(names: &Names, had: impl Iterator<Item = (usize, T)>) -> BTreeMap<String, T> {
    had.filter_map(|(at, had)| Some((names.name(at)?.to_owned(), had)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A closure is its function's, and so is the call of it that the compiler makes.
    #[test]
    fn a_closure_is_of_the_function_that_it_was_written_in() {
        for (path, function) in [
            ("oer_a::E::turn", "oer_a::E::turn"),
            ("oer_a::E::turn::{closure#0}", "oer_a::E::turn"),
            (
                "oer_a::E::turn::{closure#0}::{closure#1}::call_mut",
                "oer_a::E::turn",
            ),
            ("oer_a::{impl#3}::turn", "oer_a::{impl#3}::turn"),
        ] {
            assert_eq!(written_in(path), function);
        }
    }
}
