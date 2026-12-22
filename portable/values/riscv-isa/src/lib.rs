#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

//! The names of a RISC-V ISA, read once from the standard's string
//! (`rv32imafc_zicsr_zifencei`, `rv32i2p1_m2p0_a2p1_c2p0_zmmul1p0`) into a
//! width, a base and a set of [`Name`]s, closed over what each name
//! implies.
//!
//! SOURCE: The RISC-V Instruction Set Manual, Volume I: Unprivileged ISA
//! (version 20250508), chapter "ISA Extension Naming Conventions": the
//! string names the base (`RV32I`, `RV32E`, `RV64I`, `RV64E`, or `G` for
//! `IMAFD_Zicsr_Zifencei`), then single-letter extensions, then
//! multi-letter ones, each beginning with `Z`, `S` or `X` and separated by
//! underscores; a version follows a name as `<major>` or `<major>p<minor>`;
//! names are case-insensitive, written here in lowercase as compilers and
//! the ELF attribute `Tag_RISCV_arch` write them.
//!
//! The string is text only here: [`Isa::parse`] turns it into values, and
//! what the enum does not hold (a vendor's name, a newer standard's) stays
//! text for a report ([`Isa::unknown`]). The module knows names, not what
//! a tool does with them: it holds no decoder's flag and allocates
//! nothing.

use oer_portable_values_bounded::{Member, Set};

/// The width of the base integer ISA.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Xlen {
    Rv32,
    Rv64,
}

/// The base integer ISA.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BaseIsa {
    /// `I`: 32 integer registers.
    I,
    /// `E`: 16 integer registers.
    E,
}

oer_portable_values_bounded::members! {
    /// An extension this crate knows: what `g` stands for, every name the
    /// implications reach, and the names its readers ask.
    #[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
    pub enum Name {
        M,
        A,
        F,
        D,
        Q,
        C,
        B,
        Zicsr,
        Zifencei,
        Zmmul,
        Zaamo,
        Zalrsc,
        Zca,
        Zcf,
        Zcd,
        Zcb,
        Zcmp,
        Zcmt,
        Zce,
        Zba,
        Zbb,
        Zbs,
    }
}

impl Name {
    /// The name as the string writes it, lowercase.
    pub const fn text(self) -> &'static str {
        match self {
            Self::M => "m",
            Self::A => "a",
            Self::F => "f",
            Self::D => "d",
            Self::Q => "q",
            Self::C => "c",
            Self::B => "b",
            Self::Zicsr => "zicsr",
            Self::Zifencei => "zifencei",
            Self::Zmmul => "zmmul",
            Self::Zaamo => "zaamo",
            Self::Zalrsc => "zalrsc",
            Self::Zca => "zca",
            Self::Zcf => "zcf",
            Self::Zcd => "zcd",
            Self::Zcb => "zcb",
            Self::Zcmp => "zcmp",
            Self::Zcmt => "zcmt",
            Self::Zce => "zce",
            Self::Zba => "zba",
            Self::Zbb => "zbb",
            Self::Zbs => "zbs",
        }
    }

    /// The name `text` writes, if this crate knows it.
    pub fn parse(text: &str) -> Option<Self> {
        <Self as Member>::ALL
            .iter()
            .copied()
            .find(|name| name.text() == text)
    }

    /// The names this one implies, closed: each holds every name it
    /// reaches. A name implied only beside another (`zcf`, `zcd`) is
    /// [`Isa::parse`]'s.
    ///
    /// SOURCE: Unprivileged ISA, each arm's chapter, quoted at the arm.
    pub const fn implies(self) -> Set<Name> {
        match self {
            // "M" Extension for Integer Multiplication and Division: "The
            // Zmmul extension implements the multiplication subset".
            Self::M => names(&[Self::Zmmul]),
            // "A" Extension for Atomic Instructions: "comprises
            // instructions provided by the Zaamo and Zalrsc extensions".
            Self::A => names(&[Self::Zaamo, Self::Zalrsc]),
            // "F" Standard Extension: "depends on the Zicsr extension".
            Self::F => names(&[Self::Zicsr]),
            // "D" Standard Extension: "depends on the base single-precision
            // instruction subset F".
            Self::D => names(&[Self::F, Self::Zicsr]),
            // "Q" Standard Extension: "depends on the double-precision
            // floating-point extension D".
            Self::Q => names(&[Self::D, Self::F, Self::Zicsr]),
            // "Zc*": "The C extension is the superset of ... Zca, Zcf if F
            // is specified (RV32 only), Zcd if D is specified".
            Self::C => names(&[Self::Zca]),
            // "B" Extension for Bit Manipulation: "comprises instructions
            // provided by the Zba, Zbb, and Zbs extensions".
            Self::B => names(&[Self::Zba, Self::Zbb, Self::Zbs]),
            // "Zc*": "Zcb requires Zca", "Zcmp requires Zca", "Zcf",
            // "Zcd" each "requires Zca".
            Self::Zcb | Self::Zcmp | Self::Zcf | Self::Zcd => names(&[Self::Zca]),
            // "Zc*": "Zcmt requires Zca and Zicsr".
            Self::Zcmt => names(&[Self::Zca, Self::Zicsr]),
            // "Zc*", "Zce": "Specifying Zce on RV32 without F includes Zca,
            // Zcb, Zcmp, Zcmt"; with F it includes Zcf as well, which
            // [`Isa::parse`] adds beside F.
            Self::Zce => names(&[Self::Zca, Self::Zcb, Self::Zcmp, Self::Zcmt, Self::Zicsr]),
            Self::Zicsr
            | Self::Zifencei
            | Self::Zmmul
            | Self::Zaamo
            | Self::Zalrsc
            | Self::Zca
            | Self::Zba
            | Self::Zbb
            | Self::Zbs => Set::EMPTY,
        }
    }
}

/// The set of `list`, built in const items.
pub const fn names(list: &[Name]) -> Set<Name> {
    let mut set = Set::EMPTY;
    let mut rest = list;
    while let [first, tail @ ..] = rest {
        set = set.union(first.set());
        rest = tail;
    }
    set
}

/// `set` and what each of its names implies.
#[must_use]
pub fn closed(set: Set<Name>) -> Set<Name> {
    set.members()
        .fold(set, |closed, name| closed.union(name.implies()))
}

/// What `G` stands for besides the base `I`.
///
/// SOURCE: Unprivileged ISA, "ISA Extension Naming Conventions" ("Base
/// Integer ISA"): `G` is `IMAFD_Zicsr_Zifencei`.
const GENERAL: Set<Name> = names(&[
    Name::M,
    Name::A,
    Name::F,
    Name::D,
    Name::Zicsr,
    Name::Zifencei,
]);

/// Why a string is no ISA string.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IsaError {
    /// It does not begin with `rv32` or `rv64`.
    NoWidth,
    /// No base (`i`, `e` or `g`) follows the width.
    NoBase,
    /// A character other than a lowercase letter, a digit or `_`, or a
    /// digit where a name begins.
    Character,
    /// An empty name between two underscores, or at the end.
    EmptyName,
    /// A multi-letter name of one letter (`z`) or beginning with no `z`, `s`
    /// or `x` where a multi-letter name stands.
    MultiLetterName,
    /// A single-letter extension after a multi-letter one.
    Order,
    /// A version that does not fit `u16`, or a `p` with no minor.
    Version,
    /// A name given twice.
    Twice,
}

/// An ISA string read: its width, its base, the names it writes and the
/// names it holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Isa<'a> {
    xlen: Xlen,
    base: BaseIsa,
    /// The names the string writes that this crate knows.
    written: Set<Name>,
    /// What the ISA holds: the names written, `g`'s, and what they imply.
    held: Set<Name>,
    /// The string after the base and its version: read again only for the
    /// names this crate does not know.
    rest: &'a str,
}

impl<'a> Isa<'a> {
    /// Read `string`, refusing what is no ISA string.
    pub fn parse(string: &'a str) -> Result<Self, IsaError> {
        if !string
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        {
            return Err(IsaError::Character);
        }
        let (xlen, after) = match (string.strip_prefix("rv32"), string.strip_prefix("rv64")) {
            (Some(after), _) => (Xlen::Rv32, after),
            (None, Some(after)) => (Xlen::Rv64, after),
            (None, None) => return Err(IsaError::NoWidth),
        };
        let (base, general, after) = match after.strip_prefix('i') {
            Some(after) => (BaseIsa::I, Set::EMPTY, after),
            None => match (after.strip_prefix('e'), after.strip_prefix('g')) {
                (Some(after), _) => (BaseIsa::E, Set::EMPTY, after),
                (None, Some(after)) => (BaseIsa::I, GENERAL, after),
                (None, None) => return Err(IsaError::NoBase),
            },
        };
        let rest = version(after)?;
        let mut written = Set::EMPTY;
        for (index, extension) in written_names(rest).enumerate() {
            let text = extension?;
            match Name::parse(text) {
                Some(name) if written.contains(name) => return Err(IsaError::Twice),
                Some(name) => written = written.union(name.set()),
                None => {
                    if written_names(rest)
                        .take(index)
                        .any(|earlier| earlier == Ok(text))
                    {
                        return Err(IsaError::Twice);
                    }
                }
            }
        }
        let closed = closed(written.union(general));
        // "Zc*": Zcf with C and F on RV32 alone, Zcd with C and D; "Zce":
        // "Specifying Zce on RV32 with F includes ... Zcf".
        let zcf = xlen == Xlen::Rv32
            && (closed.contains(Name::C) || closed.contains(Name::Zce))
            && closed.contains(Name::F);
        let zcd = closed.contains(Name::C) && closed.contains(Name::D);
        let held = match (zcf, zcd) {
            (true, true) => closed.union(Name::Zcf.set()).union(Name::Zcd.set()),
            (true, false) => closed.union(Name::Zcf.set()),
            (false, true) => closed.union(Name::Zcd.set()),
            (false, false) => closed,
        };
        Ok(Self {
            xlen,
            base,
            written,
            held,
            rest,
        })
    }

    pub const fn xlen(&self) -> Xlen {
        self.xlen
    }

    pub const fn base(&self) -> BaseIsa {
        self.base
    }

    /// The names the string writes that this crate knows; `g`'s are not
    /// among them.
    pub const fn written(&self) -> Set<Name> {
        self.written
    }

    /// Every name the ISA holds: written, `g`'s, and what they imply.
    pub const fn held(&self) -> Set<Name> {
        self.held
    }

    /// What the ISA holds, and each name the standard defines as wholly
    /// its parts where it holds every part: `a` with Zaamo and Zalrsc, `b`
    /// with Zba, Zbb and Zbs, `zce` with Zca, Zcb, Zcmp and Zcmt (and Zcf
    /// beside F on RV32). Two strings of one set compose to one set, so a
    /// file that writes `b` and one that writes its parts are compared
    /// alike.
    ///
    /// SOURCE: Unprivileged ISA, "A" Extension: "comprises instructions
    /// provided by the Zaamo and Zalrsc extensions"; "B" Extension:
    /// "comprises instructions provided by the Zba, Zbb, and Zbs
    /// extensions"; "Zc*", "Zce": "Specifying Zce on RV32 without F
    /// includes Zca, Zcb, Zcmp, Zcmt", and with F also Zcf.
    pub fn composed(&self) -> Set<Name> {
        let held = self.held;
        let float = self.xlen == Xlen::Rv32 && held.contains(Name::F);
        [Name::A, Name::B, Name::Zce]
            .into_iter()
            .filter(|name| {
                let parts = match (*name, float) {
                    (Name::Zce, true) => name.implies().union(Name::Zcf.set()),
                    _ => name.implies(),
                };
                held.includes(parts)
            })
            .fold(held, |set, name| set.union(name.set()))
    }

    /// Whether the ISA holds `name`.
    pub const fn holds(&self, name: Name) -> bool {
        self.held.includes(name.set())
    }

    /// The names the string writes that this crate does not know, as they
    /// are written, in its order.
    pub fn unknown(&self) -> impl Iterator<Item = &'a str> + 'a {
        written_names(self.rest)
            .filter_map(Result::ok)
            .filter(|text| Name::parse(text).is_none())
    }
}

/// The names `rest` writes, in its order, each without its version.
fn written_names(rest: &str) -> WrittenNames<'_> {
    WrittenNames { rest, multi: false }
}

/// The names of the string after its base, in its order.
#[derive(Clone, Debug)]
struct WrittenNames<'a> {
    rest: &'a str,
    /// A multi-letter name was read: a single letter may not follow.
    multi: bool,
}

impl<'a> Iterator for WrittenNames<'a> {
    type Item = Result<&'a str, IsaError>;

    fn next(&mut self) -> Option<Self::Item> {
        let at_separator = self.rest.starts_with('_');
        let rest = self.rest.strip_prefix('_').unwrap_or(self.rest);
        if rest.is_empty() {
            self.rest = rest;
            return at_separator.then_some(Err(IsaError::EmptyName));
        }
        let first = rest.chars().next()?;
        if rest.starts_with('_') {
            self.rest = "";
            return Some(Err(IsaError::EmptyName));
        }
        if !first.is_ascii_lowercase() {
            self.rest = "";
            return Some(Err(IsaError::Character));
        }
        let multi_letter = matches!(first, 'z' | 's' | 'x') && at_separator;
        let read = if multi_letter {
            self.multi = true;
            multi(rest)
        } else if self.multi {
            Err(IsaError::Order)
        } else if matches!(first, 'z' | 's' | 'x') {
            // A multi-letter name with no underscore before it.
            Err(IsaError::MultiLetterName)
        } else {
            single(rest, first)
        };
        match read {
            Ok((name, after)) => {
                self.rest = after;
                Some(Ok(name))
            }
            Err(error) => {
                self.rest = "";
                Some(Err(error))
            }
        }
    }
}

/// A single-letter name at the start of `rest` (its first character
/// `letter`), checked with its version, and what follows them.
fn single(rest: &str, letter: char) -> Result<(&str, &str), IsaError> {
    let (name, after) = rest
        .split_at_checked(letter.len_utf8())
        .ok_or(IsaError::EmptyName)?;
    Ok((name, version(after)?))
}

/// A multi-letter name at the start of `rest`, up to the next underscore,
/// its version at its end checked, and what follows them.
fn multi(rest: &str) -> Result<(&str, &str), IsaError> {
    let end = rest.find('_').unwrap_or(rest.len());
    let (word, after) = rest.split_at_checked(end).ok_or(IsaError::EmptyName)?;
    // The version is the word's trailing `<digits>[p<digits>]`.
    let without_minor = word.trim_end_matches(|c: char| c.is_ascii_digit());
    let name_end = match without_minor.strip_suffix('p') {
        Some(major_end)
            if major_end.ends_with(|c: char| c.is_ascii_digit())
                && without_minor.len() < word.len() =>
        {
            major_end
                .trim_end_matches(|c: char| c.is_ascii_digit())
                .len()
        }
        _ => without_minor.len(),
    };
    let (name, tail) = word.split_at_checked(name_end).ok_or(IsaError::EmptyName)?;
    if name.len() < 2 {
        return Err(IsaError::MultiLetterName);
    }
    if !version(tail)?.is_empty() {
        return Err(IsaError::Version);
    }
    Ok((name, after))
}

/// What follows a version at the start of `rest`, checked, if it begins
/// with a digit. The version itself has no reader yet.
fn version(rest: &str) -> Result<&str, IsaError> {
    let digits = |text: &str| {
        text.find(|c: char| !c.is_ascii_digit())
            .unwrap_or(text.len())
    };
    let major_end = digits(rest);
    if major_end == 0 {
        return Ok(rest);
    }
    let (major, after) = rest.split_at_checked(major_end).ok_or(IsaError::Version)?;
    major.parse::<u16>().map_err(|_| IsaError::Version)?;
    let Some(minor_text) = after.strip_prefix('p') else {
        return Ok(after);
    };
    let (minor, after) = minor_text
        .split_at_checked(digits(minor_text))
        .ok_or(IsaError::Version)?;
    // `p` after a number is the version's point, never the extension: the
    // standard asks for an underscore before such a `P`. A `p` without
    // digits leaves an empty minor, which is no number.
    minor.parse::<u16>().map_err(|_| IsaError::Version)?;
    Ok(after)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_is_read_from_its_text_and_back() {
        for &name in <Name as Member>::ALL {
            assert_eq!(Name::parse(name.text()), Some(name));
        }
        assert_eq!(Name::parse("zfoo"), None);
        assert_eq!(Name::parse("M"), None);
        // No two names share a bit.
        for (index, name) in <Name as Member>::ALL.iter().copied().enumerate() {
            let others = <Name as Member>::ALL
                .iter()
                .copied()
                .enumerate()
                .filter(|(other, _)| *other != index)
                .fold(Set::EMPTY, |set, (_, other)| set.union(other.set()));
            assert!(!others.contains(name), "{name:?}");
        }
    }

    #[test]
    fn a_compiler_s_attribute_is_read_with_its_versions_checked() {
        // The complete rev0 ROM's `Tag_RISCV_arch`.
        let isa = Isa::parse("rv32i2p1_m2p0_a2p1_f2p2_c2p0_zicsr2p0_zifencei2p0").unwrap();
        assert_eq!((isa.xlen(), isa.base()), (Xlen::Rv32, BaseIsa::I));
        assert_eq!(
            isa.written(),
            names(&[
                Name::M,
                Name::A,
                Name::F,
                Name::C,
                Name::Zicsr,
                Name::Zifencei
            ])
        );
        assert_eq!(isa.unknown().count(), 0);
    }

    #[test]
    fn a_multi_letter_name_s_own_digits_and_p_are_not_its_version() {
        let unknown = |string| Isa::parse(string).unwrap().unknown().next();
        // A name ending in `p` with a major version: the `p` is the name's.
        assert_eq!(unknown("rv32i_zfoop1"), Some("zfoop"));
        // Digits then `p` and no minor: no version, the whole word a name,
        // as the digits inside `zve32x`.
        assert_eq!(unknown("rv32i_zfoo2p"), Some("zfoo2p"));
        assert_eq!(unknown("rv32i_zve32x"), Some("zve32x"));
        // The shortest multi-letter name has two letters (Zk).
        assert_eq!(unknown("rv32i_zk"), Some("zk"));
        assert_eq!(Isa::parse("rv32i_z"), Err(IsaError::MultiLetterName));
    }

    #[test]
    fn a_string_without_versions_is_read_letter_by_letter() {
        // The S31 facts' `isa`.
        let isa = Isa::parse("rv32imafc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp_zcmt").unwrap();
        assert_eq!(
            isa.written(),
            names(&[
                Name::M,
                Name::A,
                Name::F,
                Name::C,
                Name::Zicsr,
                Name::Zifencei,
                Name::Zba,
                Name::Zbb,
                Name::Zbs,
                Name::Zcb,
                Name::Zcmp,
                Name::Zcmt,
            ])
        );
        let major = Isa::parse("rv64e2_m").unwrap();
        assert_eq!((major.xlen(), major.base()), (Xlen::Rv64, BaseIsa::E));
        assert_eq!(major.written(), names(&[Name::M]));
    }

    #[test]
    fn a_name_outside_the_enum_is_kept_as_written_in_its_order() {
        let isa = Isa::parse("rv32imac_xespv_zicsr_zfoo1p0").unwrap();
        let mut unknown = isa.unknown();
        assert_eq!(unknown.next(), Some("xespv"));
        assert_eq!(unknown.next(), Some("zfoo"));
        assert_eq!(unknown.next(), None);
        assert!(isa.holds(Name::Zicsr));
    }

    #[test]
    fn the_implied_names_are_held() {
        let isa = Isa::parse("rv32imafc_zcmp").unwrap();
        assert_eq!(
            isa.held(),
            names(&[
                Name::M,
                Name::Zmmul,
                Name::A,
                Name::Zaamo,
                Name::Zalrsc,
                Name::F,
                Name::Zicsr,
                Name::C,
                Name::Zca,
                Name::Zcf,
                Name::Zcmp,
            ])
        );
        // `zcf` is RV32's alone; `zcd` needs `d`.
        assert!(!Isa::parse("rv64ifc").unwrap().holds(Name::Zcf));
        assert!(!Isa::parse("rv32ic").unwrap().holds(Name::Zcf));
        assert!(Isa::parse("rv64ifdc").unwrap().holds(Name::Zcd));
        assert!(!Isa::parse("rv64ifd").unwrap().holds(Name::Zcd));
        // `zce` is its parts, and `zcf` beside `f` on RV32, without `c`;
        // the string the pinned compiler writes into the images' objects
        // holds what the harts' facts hold.
        let zce = Isa::parse("rv32if_zce").unwrap();
        assert_eq!(
            zce.held(),
            names(&[
                Name::F,
                Name::Zicsr,
                Name::Zce,
                Name::Zca,
                Name::Zcb,
                Name::Zcmp,
                Name::Zcmt,
                Name::Zcf,
            ])
        );
        assert!(!Isa::parse("rv32i_zce").unwrap().holds(Name::Zcf));
        assert!(!Isa::parse("rv64if_zce").unwrap().holds(Name::Zcf));
        assert_eq!(Isa::parse("rv32i_zce").unwrap().unknown().count(), 0);
        let object = Isa::parse(
            "rv32i2p1_m2p0_a2p1_f2p2_c2p0_b1p0_zicsr2p0_zifencei2p0_zmmul1p0_zaamo1p0_\
             zalrsc1p0_zca1p0_zcb1p0_zce1p0_zcf1p0_zcmp1p0_zcmt1p0_zba1p0_zbb1p0_zbs1p0",
        )
        .unwrap();
        let harts = Isa::parse("rv32imafc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp_zcmt").unwrap();
        assert_eq!(
            object.held().without(Name::B.set().union(Name::Zce.set())),
            harts.held()
        );
        // Composed, the two are one set: the harts hold `b` and `zce` by
        // their parts.
        assert_eq!(object.composed(), harts.composed());
        assert!(
            harts
                .composed()
                .includes(Name::B.set().union(Name::Zce.set()))
        );
        // A part missing composes nothing: no Zbs, no `b`; no Zcf beside F
        // on RV32, no `zce`; without F, `zce` needs no Zcf.
        assert!(
            !Isa::parse("rv32i_zba_zbb")
                .unwrap()
                .composed()
                .contains(Name::B)
        );
        assert!(
            !Isa::parse("rv32if_zca_zcb_zcmp_zcmt")
                .unwrap()
                .composed()
                .contains(Name::Zce)
        );
        assert!(
            Isa::parse("rv32i_zca_zcb_zcmp_zcmt")
                .unwrap()
                .composed()
                .contains(Name::Zce)
        );
        assert!(
            Isa::parse("rv32i_zaamo_zalrsc")
                .unwrap()
                .composed()
                .contains(Name::A)
        );
        // Closed over chains: `q` reaches `d`, `f` and `zicsr`.
        let wide = Isa::parse("rv32iqb_zcmt").unwrap();
        assert_eq!(
            wide.held(),
            names(&[
                Name::Q,
                Name::D,
                Name::F,
                Name::Zicsr,
                Name::B,
                Name::Zba,
                Name::Zbb,
                Name::Zbs,
                Name::Zcmt,
                Name::Zca,
            ])
        );
        // `g` is `imafd_zicsr_zifencei` and what those imply.
        let general = Isa::parse("rv32gc").unwrap();
        assert_eq!(general.written(), names(&[Name::C]));
        assert_eq!(
            general.held(),
            names(&[
                Name::M,
                Name::Zmmul,
                Name::A,
                Name::Zaamo,
                Name::Zalrsc,
                Name::F,
                Name::D,
                Name::Zicsr,
                Name::Zifencei,
                Name::C,
                Name::Zca,
                Name::Zcf,
                Name::Zcd,
            ])
        );
    }

    /// Each name's row of `implies`, written out: what the standard says
    /// it implies, and nothing for a name that implies nothing.
    #[test]
    fn each_name_implies_what_its_chapter_says() {
        use Name::*;
        for (name, implied) in [
            (M, &[Zmmul][..]),
            (A, &[Zaamo, Zalrsc]),
            (F, &[Zicsr]),
            (D, &[F, Zicsr]),
            (Q, &[D, F, Zicsr]),
            (C, &[Zca]),
            (B, &[Zba, Zbb, Zbs]),
            (Zicsr, &[]),
            (Zifencei, &[]),
            (Zmmul, &[]),
            (Zaamo, &[]),
            (Zalrsc, &[]),
            (Zca, &[]),
            (Zcf, &[Zca]),
            (Zcd, &[Zca]),
            (Zcb, &[Zca]),
            (Zcmp, &[Zca]),
            (Zcmt, &[Zca, Zicsr]),
            (Zce, &[Zca, Zcb, Zcmp, Zcmt, Zicsr]),
            (Zba, &[]),
            (Zbb, &[]),
            (Zbs, &[]),
        ] {
            assert_eq!(name.implies(), names(implied), "{name:?}");
        }
    }

    #[test]
    fn what_a_name_implies_is_closed() {
        for &name in <Name as Member>::ALL {
            let implied = name.implies();
            assert_eq!(closed(implied), implied, "{name:?}");
            assert!(!implied.contains(name), "{name:?}");
        }
        assert_eq!(Name::B.implies(), names(&[Name::Zba, Name::Zbb, Name::Zbs]));
        assert_eq!(Name::Zcmt.implies(), names(&[Name::Zca, Name::Zicsr]));
        // Adding a name a set has leaves the set as it was.
        assert_eq!(names(&[Name::M]).union(Name::M.set()), names(&[Name::M]));
        assert!(names(&[Name::M, Name::A]).includes(names(&[Name::A])));
        assert!(!names(&[Name::M]).includes(names(&[Name::M, Name::A])));
        assert!(
            names(&[Name::Zba, Name::M])
                .members()
                .eq([Name::M, Name::Zba])
        );
    }

    #[test]
    fn what_is_no_isa_string_is_refused() {
        for (string, error) in [
            ("rv128i", IsaError::NoWidth),
            ("riscv32i", IsaError::NoWidth),
            ("rv32", IsaError::NoBase),
            ("rv32mac", IsaError::NoBase),
            ("rv32iMac", IsaError::Character),
            ("rv32i-m", IsaError::Character),
            ("rv32i_2", IsaError::Character),
            ("rv32imac_", IsaError::EmptyName),
            ("rv32i__m", IsaError::EmptyName),
            ("rv32imac_z", IsaError::MultiLetterName),
            ("rv32imaczicsr", IsaError::MultiLetterName),
            ("rv32i_zicsr_m", IsaError::Order),
            ("rv32i2p", IsaError::Version),
            ("rv32i99999", IsaError::Version),
            ("rv32im2p", IsaError::Version),
            ("rv32i_zicsr99999", IsaError::Version),
            ("rv32i_zicsr2p99999", IsaError::Version),
            ("rv32imam", IsaError::Twice),
            ("rv32im2p0m", IsaError::Twice),
            ("rv32i_zicsr_zicsr2p0", IsaError::Twice),
            ("rv32i_zfoo_zfoo1", IsaError::Twice),
        ] {
            assert_eq!(Isa::parse(string), Err(error), "{string}");
        }
    }
}
