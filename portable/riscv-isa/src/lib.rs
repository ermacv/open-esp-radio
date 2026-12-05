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
    Zba,
    Zbb,
    Zbs,
}

impl Name {
    /// Every name, in the order of the enum.
    pub const ALL: [Self; 21] = [
        Self::M,
        Self::A,
        Self::F,
        Self::D,
        Self::Q,
        Self::C,
        Self::B,
        Self::Zicsr,
        Self::Zifencei,
        Self::Zmmul,
        Self::Zaamo,
        Self::Zalrsc,
        Self::Zca,
        Self::Zcf,
        Self::Zcd,
        Self::Zcb,
        Self::Zcmp,
        Self::Zcmt,
        Self::Zba,
        Self::Zbb,
        Self::Zbs,
    ];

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
            Self::Zba => "zba",
            Self::Zbb => "zbb",
            Self::Zbs => "zbs",
        }
    }

    /// The name `text` writes, if this crate knows it.
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|name| name.text() == text)
    }

    /// The names this one implies, closed: each holds every name it
    /// reaches. A name implied only beside another (`zcf`, `zcd`) is
    /// [`Isa::parse`]'s.
    ///
    /// SOURCE: Unprivileged ISA, each arm's chapter, quoted at the arm.
    pub const fn implies(self) -> Names {
        match self {
            // "M" Extension for Integer Multiplication and Division: "The
            // Zmmul extension implements the multiplication subset".
            Self::M => Names::of(&[Self::Zmmul]),
            // "A" Extension for Atomic Instructions: "comprises
            // instructions provided by the Zaamo and Zalrsc extensions".
            Self::A => Names::of(&[Self::Zaamo, Self::Zalrsc]),
            // "F" Standard Extension: "depends on the Zicsr extension".
            Self::F => Names::of(&[Self::Zicsr]),
            // "D" Standard Extension: "depends on the base single-precision
            // instruction subset F".
            Self::D => Names::of(&[Self::F, Self::Zicsr]),
            // "Q" Standard Extension: "depends on the double-precision
            // floating-point extension D".
            Self::Q => Names::of(&[Self::D, Self::F, Self::Zicsr]),
            // "Zc*": "The C extension is the superset of ... Zca, Zcf if F
            // is specified (RV32 only), Zcd if D is specified".
            Self::C => Names::of(&[Self::Zca]),
            // "B" Extension for Bit Manipulation: "comprises instructions
            // provided by the Zba, Zbb, and Zbs extensions".
            Self::B => Names::of(&[Self::Zba, Self::Zbb, Self::Zbs]),
            // "Zc*": "Zcb requires Zca", "Zcmp requires Zca", "Zcf",
            // "Zcd" each "requires Zca".
            Self::Zcb | Self::Zcmp | Self::Zcf | Self::Zcd => Names::of(&[Self::Zca]),
            // "Zc*": "Zcmt requires Zca and Zicsr".
            Self::Zcmt => Names::of(&[Self::Zca, Self::Zicsr]),
            Self::Zicsr
            | Self::Zifencei
            | Self::Zmmul
            | Self::Zaamo
            | Self::Zalrsc
            | Self::Zca
            | Self::Zba
            | Self::Zbb
            | Self::Zbs => Names::NONE,
        }
    }

    const fn bit(self) -> u32 {
        1 << (self as u32)
    }
}

/// A set of [`Name`]s.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Names(u32);

impl Names {
    pub const NONE: Self = Self(0);

    /// The set of `names`.
    pub const fn of(names: &[Name]) -> Self {
        let mut set = 0;
        let mut rest = names;
        while let [first, tail @ ..] = rest {
            set |= first.bit();
            rest = tail;
        }
        Self(set)
    }

    #[must_use]
    pub const fn with(self, name: Name) -> Self {
        Self(self.0 | name.bit())
    }

    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn contains(self, name: Name) -> bool {
        self.0 & name.bit() != 0
    }

    /// Every name of `other` is in this set.
    pub const fn includes(self, other: Self) -> bool {
        other.0 & !self.0 == 0
    }

    /// Its names, in the order of the enum.
    pub fn iter(self) -> impl Iterator<Item = Name> {
        Name::ALL
            .into_iter()
            .filter(move |name| self.contains(*name))
    }

    /// This set and what each of its names implies.
    #[must_use]
    pub fn closed(self) -> Self {
        self.iter()
            .fold(self, |set, name| set.union(name.implies()))
    }
}

/// What `G` stands for besides the base `I`.
///
/// SOURCE: Unprivileged ISA, "ISA Extension Naming Conventions" ("Base
/// Integer ISA"): `G` is `IMAFD_Zicsr_Zifencei`.
const GENERAL: Names = Names::of(&[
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
    written: Names,
    /// What the ISA holds: the names written, `g`'s, and what they imply.
    held: Names,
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
            Some(after) => (BaseIsa::I, Names::NONE, after),
            None => match (after.strip_prefix('e'), after.strip_prefix('g')) {
                (Some(after), _) => (BaseIsa::E, Names::NONE, after),
                (None, Some(after)) => (BaseIsa::I, GENERAL, after),
                (None, None) => return Err(IsaError::NoBase),
            },
        };
        let rest = version(after)?;
        let mut written = Names::NONE;
        for (index, extension) in written_names(rest).enumerate() {
            let text = extension?;
            match Name::parse(text) {
                Some(name) if written.contains(name) => return Err(IsaError::Twice),
                Some(name) => written = written.with(name),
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
        let closed = written.union(general).closed();
        // "Zc*": Zcf with C and F on RV32 alone, Zcd with C and D.
        let zcf = xlen == Xlen::Rv32 && closed.contains(Name::C) && closed.contains(Name::F);
        let zcd = closed.contains(Name::C) && closed.contains(Name::D);
        let held = match (zcf, zcd) {
            (true, true) => closed.with(Name::Zcf).with(Name::Zcd),
            (true, false) => closed.with(Name::Zcf),
            (false, true) => closed.with(Name::Zcd),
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
    pub const fn written(&self) -> Names {
        self.written
    }

    /// Every name the ISA holds: written, `g`'s, and what they imply.
    pub const fn held(&self) -> Names {
        self.held
    }

    /// Whether the ISA holds `name`.
    pub const fn holds(&self, name: Name) -> bool {
        self.held.contains(name)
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

    fn names(names: &[Name]) -> Names {
        Names::of(names)
    }

    #[test]
    fn every_name_is_read_from_its_text_and_back() {
        for name in Name::ALL {
            assert_eq!(Name::parse(name.text()), Some(name));
        }
        assert_eq!(Name::parse("zfoo"), None);
        assert_eq!(Name::parse("M"), None);
        // No two names share a bit.
        for (index, name) in Name::ALL.into_iter().enumerate() {
            let others = Name::ALL
                .into_iter()
                .enumerate()
                .filter(|(other, _)| *other != index)
                .fold(Names::NONE, |set, (_, other)| set.with(other));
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
            (Zba, &[]),
            (Zbb, &[]),
            (Zbs, &[]),
        ] {
            assert_eq!(name.implies(), names(implied), "{name:?}");
        }
    }

    #[test]
    fn what_a_name_implies_is_closed() {
        for name in Name::ALL {
            let implied = name.implies();
            assert_eq!(implied.closed(), implied, "{name:?}");
            assert!(!implied.contains(name), "{name:?}");
        }
        assert_eq!(Name::B.implies(), names(&[Name::Zba, Name::Zbb, Name::Zbs]));
        assert_eq!(Name::Zcmt.implies(), names(&[Name::Zca, Name::Zicsr]));
        // Adding a name a set has leaves the set as it was.
        assert_eq!(names(&[Name::M]).with(Name::M), names(&[Name::M]));
        assert!(names(&[Name::M, Name::A]).includes(names(&[Name::A])));
        assert!(!names(&[Name::M]).includes(names(&[Name::M, Name::A])));
        assert!(names(&[Name::Zba, Name::M]).iter().eq([Name::M, Name::Zba]));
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
