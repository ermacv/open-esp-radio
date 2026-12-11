//! The set an image's code is decoded by: the one the image declares
//! (`Tag_RISCV_arch`), read once where the image is opened
//! ([`ImageFacts::declared`], [`declared_set`]). An image that declares
//! none is refused: no set of the tool's own stands in for it.

use std::fmt;

use oer_tools_analysis_riscv_decode::{Extensions, FileSet, NotDecoded};
use oer_tools_analysis_riscv_lift::RiscvDecoder;
use oer_tools_analysis_riscv_model::{Error, ErrorCode};
use oer_tools_analysis_riscv_program::facts::ImageFacts;
pub use oer_tools_analysis_riscv_program::facts::declared_set;

/// Why an image gives no set to decode its code by.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SetRefusal {
    /// The image declares no architecture.
    Undeclared,
}

impl fmt::Display for SetRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Undeclared => f.write_str(
                "the image declares no architecture (`Tag_RISCV_arch`): no set to decode it by",
            ),
        }
    }
}

impl std::error::Error for SetRefusal {}

impl From<SetRefusal> for Error {
    fn from(refusal: SetRefusal) -> Self {
        Error::new(ErrorCode::Incompatible, refusal.to_string())
    }
}

/// The set `declared` gives the code to be decoded by.
///
/// # Errors
///
/// [`SetRefusal::Undeclared`]: the file declares none.
pub const fn of(declared: FileSet<'_>) -> Result<Extensions, SetRefusal> {
    match declared {
        FileSet::Declared(declared) => Ok(declared.set),
        FileSet::Undeclared => Err(SetRefusal::Undeclared),
    }
}

/// The set of `image`, as [`of`] gives it.
///
/// # Errors
///
/// [`SetRefusal::Undeclared`].
pub const fn of_image(image: &ImageFacts<'_>) -> Result<Extensions, SetRefusal> {
    of(image.declared())
}

/// The decoder of `image`: its set, as [`of_image`] gives it.
///
/// # Errors
///
/// [`SetRefusal::Undeclared`].
pub const fn decoder(image: &ImageFacts<'_>) -> Result<RiscvDecoder, SetRefusal> {
    match of_image(image) {
        Ok(set) => Ok(RiscvDecoder::new(set)),
        Err(refusal) => Err(refusal),
    }
}

/// The set of the executable whose contents are `file`, read where it is
/// opened, as [`of`] gives it.
///
/// # Errors
///
/// Its declaration does not read ([`declared_set`]), or it declares none.
pub fn of_file(file: &oer_tools_analysis_elf::Contents<'_>) -> Result<Extensions, Error> {
    Ok(of(declared_set(file)?)?)
}

/// The names `declared` holds that the decoder does not decode, each as
/// the file writes it: none for a file that declares nothing.
pub fn not_decoded(declared: FileSet<'_>) -> Vec<String> {
    match declared {
        FileSet::Declared(declared) => declared
            .not_decoded()
            .map(|name| match name {
                NotDecoded::Name(name) => name.text().to_owned(),
                NotDecoded::Written(written) => written.to_owned(),
            })
            .collect(),
        FileSet::Undeclared => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_tools_analysis_riscv_decode::Extension;

    #[test]
    fn a_declared_file_gives_its_set_and_an_undeclared_one_is_refused() {
        let declared = FileSet::read(Some("rv32imc")).unwrap();
        let set = of(declared).unwrap();
        assert!(set.contains(Extension::M) && set.contains(Extension::C));
        assert!(!set.contains(Extension::F));
        assert_eq!(of(FileSet::Undeclared), Err(SetRefusal::Undeclared));
    }

    #[test]
    fn the_names_the_decoder_does_not_decode_are_named_as_written() {
        assert_eq!(
            not_decoded(FileSet::read(Some("rv32imac_zicsr")).unwrap()),
            Vec::<String>::new()
        );
        let names = not_decoded(FileSet::read(Some("rv32imac_zfh_xespv")).unwrap());
        assert!(names.contains(&"zfh".to_owned()), "{names:?}");
        assert!(names.contains(&"xespv".to_owned()), "{names:?}");
        assert!(not_decoded(FileSet::Undeclared).is_empty());
    }
}
