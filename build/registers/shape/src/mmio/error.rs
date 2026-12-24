//! Why a block type file does not load: the file, the entity and the rule.

use oer_portable_values_address_space::Offset;
use std::path::{Path, PathBuf};

/// A block type file that does not load: the file, the entity in it and
/// the rule it breaks.
#[derive(Debug, thiserror::Error)]
#[error("{}: {entity}: {kind}", path.display())]
pub struct Error {
    pub path: PathBuf,
    /// The entity the rule concerns: `TYPE`, `TYPE.REGISTER.FIELD`, a
    /// dictionary or a source.
    pub entity: String,
    pub kind: ErrorKind,
}

impl Error {
    pub fn new(path: &Path, entity: impl Into<String>, kind: ErrorKind) -> Self {
        Self {
            path: path.to_owned(),
            entity: entity.into(),
            kind,
        }
    }
}

/// The rule a block type file breaks.
#[derive(Debug, thiserror::Error)]
pub enum ErrorKind {
    #[error("cannot read the file: {0}")]
    Read(#[source] std::io::Error),
    #[error("invalid TOML or an unknown key: {0}")]
    Parse(String),
    #[error("requires schema = {expected}, found {found}")]
    Schema { expected: u32, found: u32 },
    #[error("invalid name: {0}")]
    InvalidName(String),
    #[error("{0} is declared twice")]
    Duplicate(String),
    #[error("sources are empty, empty strings or repeated")]
    InvalidSources,
    #[error("cites evidence source {0:?}, which no catalog defines")]
    UnknownSource(String),
    #[error("needs a description")]
    MissingDescription,
    #[error("register geometry: {0}")]
    RegisterGeometry(String),
    #[error("field bits {bits:?}: {reason}")]
    FieldBits { bits: String, reason: String },
    #[error("field overlaps field {0}")]
    FieldOverlap(String),
    #[error("reserved mask: {0}")]
    Reserved(String),
    #[error("reset: {0}")]
    Reset(String),
    #[error("values or write constraint: {0}")]
    Values(String),
    #[error("pointer: {0}")]
    Pointer(String),
    #[error("carried layout: {0}")]
    Carries(String),
    #[error("interrupt pair: {0}")]
    InterruptPair(String),
    #[error("dim: {0}")]
    Dim(String),
    #[error("group: {0}")]
    Group(String),
    #[error("expansion exceeds the loader's {0} budget")]
    ExpansionLimit(&'static str),
    #[error("cannot allocate expanded records: {0}")]
    Allocation(#[source] std::collections::TryReserveError),
    #[error("word at offset {offset:#x} overlaps {other}")]
    WordOverlap { offset: Offset, other: String },
    #[error("command register: {0}")]
    Command(String),
    #[error("doorbell: {0}")]
    Doorbell(String),
    #[error("port: {0}")]
    Port(String),
    #[error("{0} is allowed only in a byte-registers type")]
    ByteRegistersOnly(&'static str),
    #[error("stored whole: {0}")]
    StoredWhole(String),
    #[error("store without a read: {0}")]
    StoreWithoutRead(String),
    #[error("read-safe: {0}")]
    ReadSafe(String),
    #[error("view: {0}")]
    View(String),
    #[error("review override names no register or field of the type")]
    ReviewUnknownEntity,
    #[error("review override repeats the default's {0}")]
    ReviewRepeatsDefault(&'static str),
    #[error("review has no {0} after its default and override")]
    ReviewIncomplete(&'static str),
    #[error("a hint is navigation, not a reviewed assertion")]
    ReviewHint,
    #[error("naming: {0}")]
    Naming(String),
}
