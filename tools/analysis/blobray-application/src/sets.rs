//! The set a file's code is decoded by: the one the file declares
//! (`Tag_RISCV_arch`), an archive's members each by their own; a file of an
//! input that declares none is read by the set the caller names for that
//! input, or refused. No set of the tool's own stands in for a file's.

use oer_tools_analysis_riscv_decode::{Extensions, FileSet};
use oer_tools_analysis_riscv_model::*;
use std::sync::Arc;

/// How a file of an input that declares no architecture is read: a value
/// of the input ([`crate::in_process::Executable::reading`]).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum Undeclared {
    /// It is refused: the run ends with the refusal.
    #[default]
    Refused,
    /// It is read by the set the caller names for the input
    /// (`--isa ROLE=ISA`): `written` as the caller writes it, `set` as the
    /// decoder reads it.
    ReadAs { written: Arc<str>, set: Extensions },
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
pub fn undeclared(isa: Option<&str>) -> Result<Undeclared> {
    let Some(isa) = isa else {
        return Ok(Undeclared::Refused);
    };
    match FileSet::read(Some(isa)) {
        Ok(FileSet::Declared(declared)) => Ok(Undeclared::ReadAs {
            written: Arc::from(isa),
            set: declared.set,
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
pub(crate) fn read_as_every() -> Undeclared {
    undeclared(Some("rv32imafc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp"))
        .expect("the tests' string declares a set")
}

/// The tests' input of synthetic objects, read as [`read_as_every`] reads
/// them.
#[cfg(test)]
pub(crate) fn synthetic(bytes: impl Into<std::sync::Arc<[u8]>>) -> crate::in_process::Executable {
    crate::in_process::Executable::reading(bytes, read_as_every())
}

/// The tests' decoder of a file read as [`read_as_every`] reads it.
#[cfg(test)]
pub(crate) fn every_decoder() -> oer_tools_analysis_riscv_lift::RiscvDecoder {
    match read_as_every() {
        Undeclared::ReadAs { set, .. } => oer_tools_analysis_riscv_lift::RiscvDecoder::new(set),
        Undeclared::Refused => panic!("the tests read every file"),
    }
}

/// The set the file whose contents are `file` is read by: the one it
/// declares, or for one that declares none, the one its input's
/// `undeclared` names.
/// `file_name` names the file in a refusal.
///
/// # Errors
///
/// `Integrity`: the file's declaration does not read. `Incompatible`: it
/// declares none and `undeclared` refuses it.
pub fn set_of(
    file: &oer_tools_analysis_elf::Contents<'_>,
    undeclared: &Undeclared,
    file_name: &dyn Fn() -> String,
) -> Result<Extensions> {
    let declared = oer_tools_analysis_riscv_program::facts::declared_set(file)
        .map_err(|error| Error::new(error.code, format!("{}: {}", file_name(), error.message)))?;
    match (declared, undeclared) {
        (FileSet::Declared(declared), _) => Ok(declared.set),
        (FileSet::Undeclared, Undeclared::ReadAs { set, .. }) => Ok(*set),
        (FileSet::Undeclared, Undeclared::Refused) => Err(Error::new(
            ErrorCode::Incompatible,
            format!(
                "{} declares no architecture (`Tag_RISCV_arch`): name the set its input is read by (--isa ROLE=ISA); `blobray instruction-sets` without it prints the set its code needs",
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
