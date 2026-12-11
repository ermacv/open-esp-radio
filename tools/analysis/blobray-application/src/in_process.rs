//! The executables an operation is given, named by their content. No project, content store or journal participates.
use crate::*;
use std::sync::Arc;

/// A static ELF executable with the content identity requests name it by,
/// computed once when the executable is made.
#[derive(Clone, Debug)]
pub struct Executable {
    bytes: Arc<[u8]>,
    id: ArtifactId,
    /// How a file of it that declares no architecture is read.
    undeclared: crate::sets::Undeclared,
}
impl Executable {
    /// An input whose files that declare no architecture are refused.
    pub fn new(bytes: impl Into<Arc<[u8]>>) -> Self {
        Self::reading(bytes, crate::sets::Undeclared::Refused)
    }
    /// An input whose files that declare no architecture are read as
    /// `undeclared` says.
    pub fn reading(bytes: impl Into<Arc<[u8]>>, undeclared: crate::sets::Undeclared) -> Self {
        let bytes = bytes.into();
        Self {
            id: ArtifactId::of_bytes(&bytes),
            bytes,
            undeclared,
        }
    }
    /// How a file of it that declares no architecture is read.
    pub fn undeclared(&self) -> &crate::sets::Undeclared {
        &self.undeclared
    }
    pub fn id(&self) -> &ArtifactId {
        &self.id
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// The executable among `executables` whose content is `id`.
pub(crate) fn find<'e>(executables: &'e [Executable], id: &ArtifactId) -> Result<&'e Executable> {
    executables.iter().find(|e| e.id == *id).ok_or_else(|| {
        Error::new(
            ErrorCode::InvalidRequest,
            "the request names an executable that was not given",
        )
    })
}
