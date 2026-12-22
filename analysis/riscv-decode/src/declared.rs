//! A file's set, read from the architecture it declares: the names
//! `oer_portable_values_riscv_isa` reads, turned into what this crate decodes.

use crate::Extension;
use core::fmt;
use oer_portable_values_bounded::{Member, Set};
use oer_portable_values_riscv_isa::{BaseIsa, Isa, IsaError, Name, Xlen};

use crate::Extensions;

/// What the decoder makes of a name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Decoding {
    /// One extension the decoder decodes.
    Member(Extension),
    /// Nothing of its own: it is wholly its parts ([`Name::implies`]).
    Parts,
    /// Encodings the decoder names and decodes into no instruction.
    Named(Extension),
    /// The decoder does not decode it, unless as a part of a name it
    /// decodes.
    Not,
}

/// What the decoder makes of `name`: a new [`Name`] does not compile
/// until this says which.
const fn decoding(name: Name) -> Decoding {
    match name {
        Name::M => Decoding::Member(Extension::M),
        Name::A => Decoding::Member(Extension::A),
        Name::F => Decoding::Member(Extension::F),
        Name::C => Decoding::Member(Extension::C),
        Name::Zba => Decoding::Member(Extension::Zba),
        Name::Zbb => Decoding::Member(Extension::Zbb),
        Name::Zbs => Decoding::Member(Extension::Zbs),
        Name::Zcb => Decoding::Member(Extension::Zcb),
        Name::Zcmp => Decoding::Member(Extension::Zcmp),
        Name::Zicsr => Decoding::Member(Extension::Zicsr),
        Name::Zifencei => Decoding::Member(Extension::Zifencei),
        Name::B | Name::Zce => Decoding::Parts,
        Name::D
        | Name::Q
        | Name::Zmmul
        | Name::Zaamo
        | Name::Zalrsc
        | Name::Zca
        | Name::Zcf
        | Name::Zcd => Decoding::Not,
        Name::Zcmt => Decoding::Named(Extension::Zcmt),
    }
}

/// A name a file declares that the decoder does not decode.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotDecoded<'a> {
    /// A name the ISA reader knows.
    Name(Name),
    /// A name outside it (a vendor's, a newer standard's), as written.
    Written(&'a str),
}

/// What a file says of the set it was built for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileSet<'a> {
    /// The file declares an architecture (`Tag_RISCV_arch`).
    Declared(Declared<'a>),
    /// The file declares none: it says nothing of itself.
    Undeclared,
}

/// A declared architecture, as this crate decodes it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Declared<'a> {
    /// The names the file declares.
    pub isa: Isa<'a>,
    /// What the decoder decodes of it, implied names included.
    pub set: Extensions,
}

impl<'a> Declared<'a> {
    /// The names the file declares that this crate does not decode: the
    /// reader's names in their enum's order, then the names outside it in
    /// the string's. A name wholly made of decoded parts (`b`), or a part
    /// of a decoded name the ISA holds (`zmmul` of `m`, `zca` of `c`,
    /// `zcf` of `c` with `f`), is decoded.
    pub fn not_decoded(&self) -> impl Iterator<Item = NotDecoded<'a>> + 'a {
        let parts = parts_of_decoded(self.isa.held());
        self.isa
            .written()
            .members()
            .filter(move |name| !decoded(*name, parts))
            .map(NotDecoded::Name)
            .chain(self.isa.unknown().map(NotDecoded::Written))
    }
}

/// Whether the decoder decodes `name`, given the parts of the decoded
/// names the ISA holds.
fn decoded(name: Name, parts: Set<Name>) -> bool {
    match decoding(name) {
        Decoding::Member(_) => true,
        Decoding::Parts => name
            .implies()
            .members()
            .all(|part| matches!(decoding(part), Decoding::Member(_))),
        Decoding::Named(_) | Decoding::Not => parts.contains(name),
    }
}

/// What the decoded names of `held` imply, and `zcf` where `held` has `c`
/// and `f`: the decoder's C with its F decodes `c.flw` and its kin.
fn parts_of_decoded(held: Set<Name>) -> Set<Name> {
    let parts = held
        .members()
        .filter(|name| matches!(decoding(*name), Decoding::Member(_)))
        .fold(Set::EMPTY, |parts, name| parts.union(name.implies()));
    if held.contains(Name::C) && held.contains(Name::F) {
        parts.union(Name::Zcf.set())
    } else {
        parts
    }
}

/// The decoder's set of what `held` holds.
fn set(held: Set<Name>) -> Extensions {
    held.members()
        .fold(Extensions::EMPTY, |set, name| match decoding(name) {
            Decoding::Member(member) | Decoding::Named(member) => set.union(member.set()),
            Decoding::Parts | Decoding::Not => set,
        })
}

/// The ISA string of the RV32I base with the extensions of a set, as a
/// file declares one and `--isa` takes it: the names in the reader's
/// order, single letters first, with no versions. [`FileSet::read`] reads
/// it back to a set that holds this one (and what its names imply).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IsaString(pub Extensions);

impl fmt::Display for IsaString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("rv32i")?;
        for name in <Name as Member>::ALL.iter().copied() {
            let extension = match decoding(name) {
                Decoding::Member(extension) | Decoding::Named(extension) => extension,
                Decoding::Parts | Decoding::Not => continue,
            };
            if !self.0.contains(extension) {
                continue;
            }
            let text = name.text();
            if text.len() > 1 {
                f.write_str("_")?;
            }
            f.write_str(text)?;
        }
        Ok(())
    }
}

/// Why a declared architecture gives no set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeclaredError {
    /// The string is no ISA string.
    Isa(IsaError),
    /// Not RV32I: this crate decodes the RV32I base alone.
    Base,
}

impl<'a> FileSet<'a> {
    /// The set of a file that declares `string`, or none.
    pub fn read(declared: Option<&'a str>) -> Result<Self, DeclaredError> {
        let Some(string) = declared else {
            return Ok(Self::Undeclared);
        };
        let isa = Isa::parse(string).map_err(DeclaredError::Isa)?;
        if (isa.xlen(), isa.base()) != (Xlen::Rv32, BaseIsa::I) {
            return Err(DeclaredError::Base);
        }
        Ok(Self::Declared(Declared {
            isa,
            set: set(isa.held()),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn not_decoded<'a>(declared: &Declared<'a>) -> Vec<NotDecoded<'a>> {
        declared.not_decoded().collect()
    }

    fn declared(string: &str) -> Declared<'_> {
        match FileSet::read(Some(string)).unwrap() {
            FileSet::Declared(declared) => declared,
            FileSet::Undeclared => panic!("{string} is declared"),
        }
    }

    #[test]
    fn a_set_is_written_as_the_string_that_reads_it_back() {
        let set = |extensions: &[Extension]| {
            extensions.iter().fold(Extensions::EMPTY, |set, extension| {
                set.union(extension.set())
            })
        };
        assert_eq!(IsaString(Extensions::EMPTY).to_string(), "rv32i");
        assert_eq!(
            IsaString(set(&[Extension::M, Extension::C])).to_string(),
            "rv32imc"
        );
        assert_eq!(
            IsaString(set(&[Extension::C, Extension::F, Extension::M])).to_string(),
            "rv32imfc"
        );
        assert_eq!(
            IsaString(set(&[
                Extension::Zbb,
                Extension::C,
                Extension::Zicsr,
                Extension::Zcmt
            ]))
            .to_string(),
            "rv32ic_zicsr_zcmt_zbb"
        );
        // Every set reads back to one that holds it.
        for bits in 0..1u32 << Extension::ALL.len() {
            let written = Extension::ALL
                .iter()
                .enumerate()
                .filter(|(place, _)| bits & 1 << place != 0)
                .fold(Extensions::EMPTY, |set, (_, extension)| {
                    set.union(extension.set())
                });
            let string = IsaString(written).to_string();
            match FileSet::read(Some(&string)) {
                Ok(FileSet::Declared(declared)) => {
                    assert!(declared.set.includes(written), "{string}");
                }
                other => panic!("{string}: {other:?}"),
            }
        }
    }

    #[test]
    fn a_file_without_the_attribute_is_undeclared() {
        assert_eq!(FileSet::read(None), Ok(FileSet::Undeclared));
    }

    #[test]
    fn a_versioned_declaration_decodes_imafc_zicsr_and_zifencei() {
        // A `Tag_RISCV_arch` with every version written.
        let base = declared("rv32i2p1_m2p0_a2p1_f2p2_c2p0_zicsr2p0_zifencei2p0");
        assert_eq!(
            base.set,
            Extension::M
                .set()
                .union(Extension::A.set())
                .union(Extension::F.set())
                .union(Extension::C.set())
                .union(Extension::Zicsr.set())
                .union(Extension::Zifencei.set())
        );
        assert_eq!(not_decoded(&base), []);
    }

    #[test]
    fn implied_names_a_compiler_writes_are_not_reported() {
        // A built image of ours: `i, m, a, f, c, zicsr` with LLVM's implied
        // names.
        let image = declared(
            "rv32i2p1_m2p0_a2p1_f2p2_c2p0_zicsr2p0_zmmul1p0_zaamo1p0_zalrsc1p0_zca1p0_zcf1p0",
        );
        assert_eq!(not_decoded(&image), []);
        // `f` implies `zicsr`; `b` is the three bit-manipulation sets.
        let implied = declared("rv32ifb");
        assert!(implied.set.contains(Extension::Zicsr));
        assert!(
            implied.set.includes(
                Extension::Zba
                    .set()
                    .union(Extension::Zbb.set())
                    .union(Extension::Zbs.set())
            )
        );
        // `b` is wholly its three parts, each decoded.
        assert_eq!(not_decoded(&implied), []);
        // `zce` is its parts, Zcb and Zcmp decoded among them; Zcmt is not,
        // so `zce` itself is reported, by its name (no longer as written
        // outside the reader's enum).
        let compact = declared("rv32ifc_zce");
        assert!(
            compact
                .set
                .includes(Extension::Zcb.set().union(Extension::Zcmp.set()))
        );
        assert!(compact.set.contains(Extension::Zcmt));
        assert_eq!(not_decoded(&compact), [NotDecoded::Name(Name::Zce)]);
    }

    #[test]
    fn a_name_without_its_decoded_extension_is_reported() {
        // `zmmul` alone is not M: the decoder's M would also take division.
        let multiply = declared("rv32i_zmmul");
        assert_eq!(multiply.set, Extensions::EMPTY);
        assert_eq!(not_decoded(&multiply), [NotDecoded::Name(Name::Zmmul)]);
        // A set with D, Zifencei and Zcmt: D and Zcmt are not decoded.
        let wide = declared("rv32imafdc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp_zcmt");
        assert_eq!(
            not_decoded(&wide),
            [NotDecoded::Name(Name::D), NotDecoded::Name(Name::Zcmt)]
        );
        // A name outside the reader's enum is reported as written.
        let vendor = declared("rv32imac_xmadeup");
        assert_eq!(not_decoded(&vendor), [NotDecoded::Written("xmadeup")]);
        // `zcf` without `f` is no part of the decoder's C.
        let no_float = declared("rv32ic_zcf");
        assert_eq!(not_decoded(&no_float), [NotDecoded::Name(Name::Zcf)]);
        assert!(
            wide.set
                .includes(Extension::Zcmp.set().union(Extension::Zcb.set()))
        );
        // Zcmt is named by its flag and still not decoded.
        assert!(wide.set.contains(Extension::Zcmt));
        assert!(!declared("rv32imac").set.contains(Extension::Zcmt));
    }

    #[test]
    fn what_is_no_rv32i_string_is_refused() {
        assert_eq!(
            FileSet::read(Some("rv32imaM")),
            Err(DeclaredError::Isa(IsaError::Character))
        );
        assert_eq!(FileSet::read(Some("rv64imac")), Err(DeclaredError::Base));
        assert_eq!(FileSet::read(Some("rv32emc")), Err(DeclaredError::Base));
    }
}
