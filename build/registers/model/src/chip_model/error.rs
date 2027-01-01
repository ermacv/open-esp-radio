//! Typed load errors: each names the file, the entity and the rule.

use std::path::{Path, PathBuf};

use oer_build_registers_shape::mmio::{self, Context};

/// A chip model that does not load: the file, the entity in it and the
/// rule it breaks.
#[derive(Debug, thiserror::Error)]
#[error("{}: {entity}: {kind}", path.display())]
pub struct Error {
    pub path: PathBuf,
    /// The entity the rule concerns: `TYPE`, `TYPE.REGISTER.FIELD`, an
    /// instance, an interrupt, a region or a layout.
    pub entity: String,
    pub kind: ErrorKind,
}

impl Error {
    pub(crate) fn new(path: &Path, entity: impl Into<String>, kind: impl Into<ErrorKind>) -> Self {
        Self {
            path: path.to_owned(),
            entity: entity.into(),
            kind: kind.into(),
        }
    }
}

impl From<mmio::Error> for Error {
    fn from(mmio::Error { path, entity, kind }: mmio::Error) -> Self {
        Self {
            path,
            entity,
            kind: kind.into(),
        }
    }
}

/// The entity of the file `context` checks breaks `kind`.
pub(super) fn refused(
    context: Context<'_>,
    entity: impl Into<String>,
    kind: impl Into<ErrorKind>,
) -> Error {
    Error::new(context.path, entity, kind)
}

/// The rule a chip model breaks.
#[derive(Debug, thiserror::Error)]
pub enum ErrorKind {
    /// A rule of the block type files, which the root's own rows keep too.
    #[error(transparent)]
    Type(#[from] mmio::ErrorKind),
    #[error("include {0:?} is not a safe relative path")]
    UnsafePath(String),
    #[error("include {0:?} is listed twice")]
    DuplicateInclude(String),
    #[error("the tree of peripherals: {0}")]
    Tree(String),
    #[error("lies in the root, which names files of instances")]
    InstanceOfRoot,
    #[error("names type {0:?}, which no included file declares")]
    UnknownType(String),
    #[error("type {block_type} is a {found} type, not a {expected} one")]
    WrongSpace {
        block_type: String,
        expected: &'static str,
        found: &'static str,
    },
    #[error("sources: {0}")]
    Sources(String),
    #[error("unit: {0}")]
    Unit(String),
    #[error("extent: {0}")]
    Extent(String),
    #[error("hart-local: {0}")]
    HartLocal(String),
    #[error("{0} lies outside the instance's extent")]
    OutsideExtent(String),
    #[error("address range overlaps {0}")]
    AddressOverlap(String),
    #[error("interrupt source number {0} is used twice")]
    DuplicateSourceNumber(u16),
    #[error("names instance {0:?}, which the root does not declare")]
    UnknownInstance(String),
    #[error("interrupt output: {0}")]
    Output(String),
    #[error("interrupt coverage: {0}")]
    InterruptCoverage(String),
    #[error("interrupt source {0} is neither bound nor explicitly unbound")]
    MissingInterruptSource(u16),
    #[error("names no expanded MMIO field: {0}")]
    UnknownField(String),
    #[error(
        "{kind} field {field} has class {class} and width {width}; gates require one plain bit; resets require one plain, write-only or write-trigger bit; muxes require plain"
    )]
    ControlField {
        field: String,
        kind: &'static str,
        class: &'static str,
        width: usize,
    },
    #[error("control link: {0}")]
    Control(String),
    #[error("shared control: {0}")]
    SharedControl(String),
    #[error("gate group: {0}")]
    GateGroup(String),
    #[error("clock source: {0}")]
    ClockSource(String),
    #[error("analog-I2C route: {0}")]
    Route(String),
    #[error("analog-I2C block code {0:#04x} is used twice")]
    DuplicateCode(u8),
    #[error("command port: {0}")]
    CommandPort(String),
    #[error("memory layouts: {0}")]
    Layouts(#[source] Box<oer_build_registers_shape::Error>),
    #[error("layout placement: {0}")]
    Placement(String),
    #[error("RAM region: {0}")]
    RamRegion(String),
}
