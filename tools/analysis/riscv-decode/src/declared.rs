//! A file's set, read from the architecture it declares: the names
//! `oer_portable_riscv::isa` reads, turned into what this crate decodes.

use oer_portable_riscv::isa::{BaseIsa, Isa, IsaError, Xlen};

use crate::Extensions;

/// Each extension this crate decodes, by the standard's name.
const DECODED: [(&str, Extensions); 10] = [
    ("m", Extensions::M),
    ("a", Extensions::A),
    ("f", Extensions::F),
    ("c", Extensions::C),
    ("zba", Extensions::ZBA),
    ("zbb", Extensions::ZBB),
    ("zbs", Extensions::ZBS),
    ("zcb", Extensions::ZCB),
    ("zcmp", Extensions::ZCMP),
    ("zicsr", Extensions::ZICSR),
];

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
    /// The names the string gives that this crate does not decode, in its
    /// order (`d`, `zifencei`, `zcmt`, …): neither an extension it decodes
    /// nor a part of one the ISA holds.
    pub fn not_decoded(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.isa
            .extensions()
            .filter_map(Result::ok)
            .map(|extension| extension.name)
            .filter(|name| !DECODED.iter().any(|(decoded, _)| decoded == name))
            .filter(|name| !implied_by_decoded(&self.isa, name))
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
        let set = DECODED
            .iter()
            .filter(|(name, _)| isa.holds(name))
            .fold(Extensions::NONE, |set, (_, single)| set.union(*single));
        Ok(Self::Declared(Declared { isa, set }))
    }
}

/// Whether `name` is part of an extension this crate decodes and the ISA
/// holds: `zmmul` of `m`, `zaamo` and `zalrsc` of `a`, `zca` of `c` (or of
/// `zcb`, `zcmp`), `zicsr` of `f`, and `zcf` of `c` with `f`.
fn implied_by_decoded(isa: &Isa<'_>, name: &str) -> bool {
    DECODED.iter().any(|(decoded, _)| {
        isa.holds(decoded) && oer_portable_riscv::isa::implied(decoded).contains(&name)
    }) || (name == "zcf" && isa.holds("c") && isa.holds("f"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn not_decoded<'a>(declared: &Declared<'a>) -> Vec<&'a str> {
        declared.not_decoded().collect()
    }

    fn declared(string: &str) -> Declared<'_> {
        match FileSet::read(Some(string)).unwrap() {
            FileSet::Declared(declared) => declared,
            FileSet::Undeclared => panic!("{string} is declared"),
        }
    }

    #[test]
    fn a_file_without_the_attribute_is_undeclared() {
        assert_eq!(FileSet::read(None), Ok(FileSet::Undeclared));
    }

    #[test]
    fn the_rom_s_declaration_decodes_imafc_and_zicsr_and_names_zifencei() {
        // The complete rev0 ROM's `Tag_RISCV_arch`.
        let rom = declared("rv32i2p1_m2p0_a2p1_f2p2_c2p0_zicsr2p0_zifencei2p0");
        assert_eq!(
            rom.set,
            Extensions::M
                .union(Extensions::A)
                .union(Extensions::F)
                .union(Extensions::C)
                .union(Extensions::ZICSR)
        );
        assert_eq!(not_decoded(&rom), ["zifencei"]);
    }

    #[test]
    fn implied_names_a_compiler_writes_are_not_reported() {
        // A built image of ours: `i, m, a, f, c, zicsr` with LLVM's implied
        // names.
        let image = declared(
            "rv32i2p1_m2p0_a2p1_f2p2_c2p0_zicsr2p0_zmmul1p0_zaamo1p0_zalrsc1p0_zca1p0_zcf1p0",
        );
        assert_eq!(not_decoded(&image), [] as [&str; 0]);
        // `f` implies `zicsr`; `b` is the three bit-manipulation sets.
        let implied = declared("rv32ifb");
        assert!(implied.set.contains(Extensions::ZICSR));
        assert!(
            implied.set.contains(
                Extensions::ZBA
                    .union(Extensions::ZBB)
                    .union(Extensions::ZBS)
            )
        );
        assert_eq!(not_decoded(&implied), ["b"]);
    }

    #[test]
    fn a_name_without_its_decoded_extension_is_reported() {
        // `zmmul` alone is not M: the decoder's M would also take division.
        let multiply = declared("rv32i_zmmul");
        assert_eq!(multiply.set, Extensions::NONE);
        assert_eq!(not_decoded(&multiply), ["zmmul"]);
        // The S31 harts' set: Zcmt and D are not decoded.
        let harts = declared("rv32imafdc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp_zcmt");
        assert_eq!(not_decoded(&harts), ["d", "zifencei", "zcmt"]);
        assert!(harts.set.contains(Extensions::ZCMP.union(Extensions::ZCB)));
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
