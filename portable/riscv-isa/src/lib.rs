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

//! The names of a RISC-V ISA: a base and its extensions, each with its
//! version, read from the standard's string (`rv32imafc_zicsr_zifencei`,
//! `rv32i2p1_m2p0_a2p1_c2p0_zmmul1p0`), and the names the standard implies.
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
//! The module knows names, not what a tool does with them: it holds no
//! decoder's flag and allocates nothing.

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

/// A name's version: `<major>` or `<major>p<minor>`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Version {
    pub major: u16,
    pub minor: Option<u16>,
}

/// One extension the string names, with its version where it gives one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Extension<'a> {
    /// The lowercase name: one letter (`m`) or a multi-letter one
    /// (`zicsr`).
    pub name: &'a str,
    pub version: Option<Version>,
}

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

/// A parsed ISA string: it holds the string and answers from it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Isa<'a> {
    xlen: Xlen,
    base: BaseIsa,
    base_version: Option<Version>,
    /// The string after the base and its version.
    rest: &'a str,
    /// `g`: the base implies `imafd_zicsr_zifencei`.
    general: bool,
}

/// What `G` stands for.
///
/// SOURCE: Unprivileged ISA, "ISA Extension Naming Conventions" ("Base
/// Integer ISA"): `G` is `IMAFD_Zicsr_Zifencei`.
const GENERAL: &[&str] = &["i", "m", "a", "f", "d", "zicsr", "zifencei"];

/// The names an extension implies, closed: each row holds every name its
/// name reaches through the rows. A conditional name (`zcf`, `zcd`) is
/// answered by [`Isa::holds`].
///
/// SOURCE: Unprivileged ISA, each row's chapter:
/// - `m`: "M" Extension for Integer Multiplication and Division ("The
///   Zmmul extension implements the multiplication subset").
/// - `a`: "A" Extension for Atomic Instructions ("The A extension
///   comprises instructions provided by the Zaamo and Zalrsc extensions").
/// - `f`: "F" Standard Extension for Single-Precision Floating-Point
///   ("The F extension depends on the Zicsr extension").
/// - `d`: "D" Standard Extension for Double-Precision Floating-Point
///   ("The D extension depends on the base single-precision instruction
///   subset F").
/// - `q`: "Q" Standard Extension for Quad-Precision Floating-Point
///   ("depends on the double-precision floating-point extension D").
/// - `c`: "Zc*" Extension for Code Size Reduction ("The C extension is the
///   superset of the following extensions: Zca, Zcf if F is specified
///   (RV32 only), Zcd if D is specified").
/// - `b`: "B" Extension for Bit Manipulation ("comprises instructions
///   provided by the Zba, Zbb, and Zbs extensions").
/// - `zcb`, `zcmp`: "Zc*" ("Zcb requires Zca", "Zcmp requires Zca").
/// - `zcmt`: "Zc*" ("Zcmt requires Zca and Zicsr").
/// - `zcf`, `zcd`: "Zc*" (each "requires Zca").
const IMPLIED: &[(&str, &[&str])] = &[
    ("m", &["zmmul"]),
    ("a", &["zaamo", "zalrsc"]),
    ("f", &["zicsr"]),
    ("d", &["f", "zicsr"]),
    ("q", &["d", "f", "zicsr"]),
    ("c", &["zca"]),
    ("b", &["zba", "zbb", "zbs"]),
    ("zcb", &["zca"]),
    ("zcmp", &["zca"]),
    ("zcmt", &["zca", "zicsr"]),
    ("zcf", &["zca"]),
    ("zcd", &["zca"]),
];

/// The names `name` implies, closed; none for a name without a row.
pub fn implied(name: &str) -> &'static [&'static str] {
    IMPLIED
        .iter()
        .find_map(|(row, names)| (*row == name).then_some(*names))
        .unwrap_or(&[])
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
            Some(after) => (BaseIsa::I, false, after),
            None => match (after.strip_prefix('e'), after.strip_prefix('g')) {
                (Some(after), _) => (BaseIsa::E, false, after),
                (None, Some(after)) => (BaseIsa::I, true, after),
                (None, None) => return Err(IsaError::NoBase),
            },
        };
        let (base_version, rest) = version(after)?;
        let isa = Self {
            xlen,
            base,
            base_version,
            rest,
            general,
        };
        isa.check()?;
        Ok(isa)
    }

    pub const fn xlen(&self) -> Xlen {
        self.xlen
    }

    pub const fn base(&self) -> BaseIsa {
        self.base
    }

    pub const fn base_version(&self) -> Option<Version> {
        self.base_version
    }

    /// The extensions the string names, in its order; `g`'s names are not
    /// among them (see [`Isa::holds`]).
    pub fn extensions(&self) -> Extensions<'a> {
        Extensions {
            rest: self.rest,
            multi: false,
        }
    }

    /// Whether the ISA holds the extension `name` (lowercase), named or
    /// implied: by `g`, by the closed table, or as `zcf` (`c` and `f` on
    /// RV32) and `zcd` (`c` and `d`).
    pub fn holds(&self, name: &str) -> bool {
        let named = |wanted: &str| {
            (self.general && GENERAL.contains(&wanted))
                || self
                    .extensions()
                    .filter_map(Result::ok)
                    .any(|extension| extension.name == wanted)
        };
        let given = |wanted: &str| {
            named(wanted)
                || IMPLIED
                    .iter()
                    .any(|(row, names)| names.contains(&wanted) && named(row))
        };
        match name {
            "i" => self.base == BaseIsa::I,
            "e" => self.base == BaseIsa::E,
            "zcf" => given("zcf") || (self.xlen == Xlen::Rv32 && given("c") && given("f")),
            "zcd" => given("zcd") || (given("c") && given("d")),
            other => given(other),
        }
    }

    /// Every name parses, none is given twice, and no single letter follows
    /// a multi-letter name.
    fn check(&self) -> Result<(), IsaError> {
        for (index, extension) in self.extensions().enumerate() {
            let extension = extension?;
            if self
                .extensions()
                .take(index)
                .filter_map(Result::ok)
                .any(|other| other.name == extension.name)
            {
                return Err(IsaError::Twice);
            }
        }
        Ok(())
    }
}

/// The extensions of an [`Isa`], in the string's order.
#[derive(Clone, Debug)]
pub struct Extensions<'a> {
    rest: &'a str,
    /// A multi-letter name was read: a single letter may not follow.
    multi: bool,
}

impl<'a> Iterator for Extensions<'a> {
    type Item = Result<Extension<'a>, IsaError>;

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
            Ok((extension, after)) => {
                self.rest = after;
                Some(Ok(extension))
            }
            Err(error) => {
                self.rest = "";
                Some(Err(error))
            }
        }
    }
}

/// A single-letter name at the start of `rest` (its first character
/// `letter`) and its version.
fn single(rest: &str, letter: char) -> Result<(Extension<'_>, &str), IsaError> {
    let (name, after) = rest
        .split_at_checked(letter.len_utf8())
        .ok_or(IsaError::EmptyName)?;
    let (version, after) = version(after)?;
    Ok((Extension { name, version }, after))
}

/// A multi-letter name at the start of `rest`, up to the next underscore,
/// with the version at its end.
fn multi(rest: &str) -> Result<(Extension<'_>, &str), IsaError> {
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
    let (version, left) = version(tail)?;
    if !left.is_empty() {
        return Err(IsaError::Version);
    }
    Ok((Extension { name, version }, after))
}

/// A version at the start of `rest`, if it begins with a digit, and what
/// follows it.
fn version(rest: &str) -> Result<(Option<Version>, &str), IsaError> {
    let digits = |text: &str| {
        text.find(|c: char| !c.is_ascii_digit())
            .unwrap_or(text.len())
    };
    let major_end = digits(rest);
    if major_end == 0 {
        return Ok((None, rest));
    }
    let (major, after) = rest.split_at_checked(major_end).ok_or(IsaError::Version)?;
    let major = major.parse().map_err(|_| IsaError::Version)?;
    let Some(minor_text) = after.strip_prefix('p') else {
        return Ok((Some(Version { major, minor: None }), after));
    };
    let minor_end = digits(minor_text);
    if minor_end == 0 {
        // `p` after a number is the version's point, never the extension:
        // the standard asks for an underscore before such a `P`.
        return Err(IsaError::Version);
    }
    let (minor, after) = minor_text
        .split_at_checked(minor_end)
        .ok_or(IsaError::Version)?;
    let minor = minor.parse().map_err(|_| IsaError::Version)?;
    Ok((
        Some(Version {
            major,
            minor: Some(minor),
        }),
        after,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names<'a>(isa: &Isa<'a>) -> [Option<(&'a str, Option<Version>)>; 8] {
        let mut found = [None; 8];
        for (slot, extension) in found.iter_mut().zip(isa.extensions()) {
            let extension = extension.unwrap();
            *slot = Some((extension.name, extension.version));
        }
        found
    }

    const fn v(major: u16, minor: u16) -> Option<Version> {
        Some(Version {
            major,
            minor: Some(minor),
        })
    }

    #[test]
    fn a_compiler_s_attribute_is_read_with_its_versions() {
        // The complete rev0 ROM's `Tag_RISCV_arch`.
        let isa = Isa::parse("rv32i2p1_m2p0_a2p1_f2p2_c2p0_zicsr2p0_zifencei2p0").unwrap();
        assert_eq!((isa.xlen(), isa.base()), (Xlen::Rv32, BaseIsa::I));
        assert_eq!(isa.base_version(), v(2, 1));
        assert_eq!(
            names(&isa),
            [
                Some(("m", v(2, 0))),
                Some(("a", v(2, 1))),
                Some(("f", v(2, 2))),
                Some(("c", v(2, 0))),
                Some(("zicsr", v(2, 0))),
                Some(("zifencei", v(2, 0))),
                None,
                None,
            ]
        );
    }

    #[test]
    fn a_multi_letter_name_s_own_digits_and_p_are_not_its_version() {
        fn first(string: &str) -> Extension<'_> {
            Isa::parse(string)
                .unwrap()
                .extensions()
                .next()
                .unwrap()
                .unwrap()
        }
        // A name ending in `p` with a major version: the `p` is the name's.
        let zfoop = first("rv32i_zfoop1");
        assert_eq!(
            (zfoop.name, zfoop.version),
            (
                "zfoop",
                Some(Version {
                    major: 1,
                    minor: None
                })
            )
        );
        // Digits then `p` and no minor: no version, the whole word a name,
        // as the digits inside `zve32x`.
        let zfoo2p = first("rv32i_zfoo2p");
        assert_eq!((zfoo2p.name, zfoo2p.version), ("zfoo2p", None));
        assert_eq!(first("rv32i_zve32x").name, "zve32x");
        // The shortest multi-letter name has two letters (Zk).
        let isa = Isa::parse("rv32i_zk").unwrap();
        assert!(isa.holds("zk"));
        assert_eq!(Isa::parse("rv32i_z"), Err(IsaError::MultiLetterName));
    }

    #[test]
    fn a_string_without_versions_is_read_letter_by_letter() {
        // The S31 facts' `isa`.
        let isa = Isa::parse("rv32imafc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp_zcmt").unwrap();
        assert_eq!(isa.base_version(), None);
        let all: [&str; 12] = [
            "m", "a", "f", "c", "zicsr", "zifencei", "zba", "zbb", "zbs", "zcb", "zcmp", "zcmt",
        ];
        assert!(isa.extensions().map(Result::unwrap).map(|e| e.name).eq(all));
        assert!(isa.extensions().all(|e| e.unwrap().version.is_none()));
        // A major version alone.
        let major = Isa::parse("rv64e2_m").unwrap();
        assert_eq!((major.xlen(), major.base()), (Xlen::Rv64, BaseIsa::E));
        assert_eq!(
            major.base_version(),
            Some(Version {
                major: 2,
                minor: None
            })
        );
    }

    #[test]
    fn the_implied_names_are_held() {
        let isa = Isa::parse("rv32imafc_zcmp").unwrap();
        for held in [
            "i", "m", "zmmul", "a", "zaamo", "zalrsc", "f", "zicsr", "c", "zca", "zcf", "zcmp",
        ] {
            assert!(isa.holds(held), "{held}");
        }
        for not in ["e", "d", "zcd", "zba", "zifencei", "b", "zcb", "q"] {
            assert!(!isa.holds(not), "{not}");
        }
        // `zcf` is RV32's alone; `zcd` needs `d`.
        assert!(!Isa::parse("rv64ifc").unwrap().holds("zcf"));
        assert!(Isa::parse("rv64ifdc").unwrap().holds("zcd"));
        // `b`, `q` and `zcmt` close over their rows.
        let wide = Isa::parse("rv32iqb_zcmt").unwrap();
        for held in ["zba", "zbb", "zbs", "d", "f", "zicsr", "zca"] {
            assert!(wide.holds(held), "{held}");
        }
        // `g` is `imafd_zicsr_zifencei` and what those imply.
        let general = Isa::parse("rv32gc").unwrap();
        for held in [
            "i", "m", "a", "f", "d", "zicsr", "zifencei", "zmmul", "zaamo", "c", "zca", "zcf",
            "zcd",
        ] {
            assert!(general.holds(held), "{held}");
        }
        assert!(!general.holds("e") && !general.holds("q"));
        assert_eq!(implied("b"), ["zba", "zbb", "zbs"]);
        assert_eq!(implied("zba"), [] as [&str; 0]);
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
            ("rv32imam", IsaError::Twice),
            ("rv32im2p0m", IsaError::Twice),
            ("rv32i_zicsr_zicsr2p0", IsaError::Twice),
        ] {
            assert_eq!(Isa::parse(string), Err(error), "{string}");
        }
    }
}
