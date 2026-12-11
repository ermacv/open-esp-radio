//! The set a file's code is decoded by: the one the file declares
//! (`Tag_RISCV_arch`), an archive's members each by their own; a file that
//! declares none is read by the set its caller names, or refused. No set
//! of the tool's own stands in for a file's.

use oer_tools_analysis_riscv_decode::{Declared, Extensions, FileSet};
use oer_tools_analysis_riscv_model::*;

/// How a file that declares no architecture is read.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Undeclared<'a> {
    /// It is refused: the run ends with the refusal.
    #[default]
    Refused,
    /// It is read by the set the caller names (`--isa`): `written` as
    /// the caller writes it, `declared` as the decoder reads it.
    ReadAs {
        written: &'a str,
        declared: Declared<'a>,
    },
}

/// The decoder of a file, made for the set the file is read by.
pub trait Decoders {
    fn decoder(&self, set: Extensions) -> Box<dyn FunctionSemantics + '_>;
}

/// How a file that declares no architecture is read: as `isa` declares,
/// or refused without it.
///
/// # Errors
///
/// `InvalidRequest`: `isa` is no RV32I ISA string.
pub fn undeclared(isa: Option<&str>) -> Result<Undeclared<'_>> {
    let Some(isa) = isa else {
        return Ok(Undeclared::Refused);
    };
    match FileSet::read(Some(isa)) {
        Ok(FileSet::Declared(declared)) => Ok(Undeclared::ReadAs {
            written: isa,
            declared,
        }),
        Ok(FileSet::Undeclared) | Err(_) => Err(Error::new(
            ErrorCode::InvalidRequest,
            format!("--isa {isa}: no RV32I ISA string"),
        )),
    }
}

/// The RISC-V decoder of each file.
pub struct Riscv;

impl Decoders for Riscv {
    fn decoder(&self, set: Extensions) -> Box<dyn FunctionSemantics + '_> {
        Box::new(oer_tools_analysis_riscv_lift::RiscvDecoder::new(set))
    }
}

/// The tests' reading of their synthetic objects, which declare no
/// architecture: as one that declares every name the decoder decodes.
#[cfg(test)]
pub(crate) fn read_as_every() -> Undeclared<'static> {
    undeclared(Some("rv32imafc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp"))
        .expect("the tests' string declares a set")
}

/// The tests' decoder of a file read as [`read_as_every`] reads it.
#[cfg(test)]
pub(crate) fn every_decoder() -> oer_tools_analysis_riscv_lift::RiscvDecoder {
    match read_as_every() {
        Undeclared::ReadAs { declared, .. } => {
            oer_tools_analysis_riscv_lift::RiscvDecoder::new(declared.set)
        }
        Undeclared::Refused => panic!("the tests read every file"),
    }
}

/// The set the file whose contents are `file` is read by: the one it
/// declares, or for one that declares none, the one `undeclared` names.
/// `file_name` names the file in a refusal.
///
/// # Errors
///
/// `Integrity`: the file's declaration does not read. `Incompatible`: it
/// declares none and `undeclared` refuses it.
pub fn set_of(
    file: &oer_tools_analysis_elf::Contents<'_>,
    undeclared: Undeclared<'_>,
    file_name: &dyn Fn() -> String,
) -> Result<Extensions> {
    let declared = oer_tools_analysis_riscv_program::facts::declared_set(file)
        .map_err(|error| Error::new(error.code, format!("{}: {}", file_name(), error.message)))?;
    match (declared, undeclared) {
        (FileSet::Declared(declared), _)
        | (FileSet::Undeclared, Undeclared::ReadAs { declared, .. }) => Ok(declared.set),
        (FileSet::Undeclared, Undeclared::Refused) => Err(Error::new(
            ErrorCode::Incompatible,
            format!(
                "{} declares no architecture (`Tag_RISCV_arch`): name the set it is read by (--isa)",
                file_name()
            ),
        )),
    }
}

/// How an object is named in a refusal: its input, and in an archive its
/// member.
pub(crate) fn object_name(input: u64, member: Option<&[u8]>) -> String {
    match member {
        Some(member) => format!("input {input}, member {}", String::from_utf8_lossy(member)),
        None => format!("input {input}"),
    }
}
