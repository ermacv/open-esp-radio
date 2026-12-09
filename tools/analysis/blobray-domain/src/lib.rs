//! Captured inventory, data, MMIO and register-access records over the
//! identities and contracts of `oer-tools-analysis-riscv-model`. No filesystem access.
#![cfg_attr(
    not(test),
    expect(
        clippy::wildcard_imports,
        reason = "host tool: the rule covers the code an image reaches"
    )
)]
#![expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::cast_sign_loss,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
#![expect(
    clippy::arithmetic_side_effects,
    reason = "host tool: the ban covers the code an image reaches"
)]

use oer_tools_analysis_riscv_model::*;
use serde::{Deserialize, Serialize};

mod data;
pub use data::*;
mod mmio;
pub use mmio::*;
mod registers;
pub use registers::*;
mod image;
pub use image::*;
mod stream;
pub use stream::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DiagnosticCode {
    UnavailableInput,
    UnsupportedFormat,
    MalformedContainer,
    MalformedObject,
    MalformedName,
    MalformedTable,
    MissingMember,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Diagnostic {
    pub code: DiagnosticCode,
    pub context: String,
    pub message: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ContainerKind {
    Elf,
    Archive,
    ThinArchive,
    Unsupported,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactInventory {
    pub kind: ContainerKind,
    /// False if archive framing prevents enumeration of the remaining payloads.
    pub members_complete: bool,
    pub objects: Vec<ObjectInventory>,
    pub diagnostics: Vec<Diagnostic>,
}

impl ArtifactInventory {
    pub fn complete(&self) -> bool {
        self.members_complete
            && self.diagnostics.is_empty()
            && self
                .objects
                .iter()
                .all(|o| o.elf.is_some() && o.diagnostics.is_empty())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectInventory {
    pub id: ObjectId,
    #[serde(with = "oer_tools_analysis_riscv_model::symbol_name::option")]
    pub name: Option<Vec<u8>>,
    pub content: Option<ArtifactId>,
    pub elf: Option<ElfInventory>,
    pub diagnostics: Vec<Diagnostic>,
}

/// The kind an ELF header declares (`e_type`), named once where the
/// inventory reads the header: no reader compares the number again.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ElfKind {
    /// A relocatable object (`ET_REL`).
    Object,
    /// A linked executable (`ET_EXEC`).
    Executable,
}

impl ObjectInventory {
    /// The ELF record of a linked executable, or none: the one place a
    /// reader of executables' records takes them by the record's kind.
    pub fn executable(&self) -> Option<&ElfInventory> {
        self.elf
            .as_ref()
            .filter(|elf| matches!(elf.kind, ElfKind::Executable))
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ElfInventory {
    pub bits: u8,
    pub little_endian: bool,
    pub machine: u16,
    pub kind: ElfKind,
    pub sections: Vec<SectionRecord>,
    pub symbols: Vec<SymbolRecord>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SectionRecord {
    pub index: u32,
    #[serde(with = "oer_tools_analysis_riscv_model::symbol_name::option")]
    pub name: Option<Vec<u8>>,
    pub section_type: u32,
    pub flags: u64,
    /// Its address in a linked executable; an object's sections have none.
    pub address: Option<u64>,
    pub size: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SymbolRecord {
    pub id: SymbolId,
    #[serde(with = "oer_tools_analysis_riscv_model::symbol_name::option")]
    pub name: Option<Vec<u8>>,
    /// The raw `st_value`.
    pub value: u64,
    pub size: u64,
    pub binding: u8,
    pub symbol_type: u8,
    pub place: SymbolPlace,
}

/// Where a symbol is, as the reading places it, by the section index its
/// header names.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SymbolPlace {
    /// In the section `section`.
    InSection { section: u32 },
    /// A thread-local symbol of an executable, given the section `section`.
    ThreadLocal { section: u32 },
    /// A symbol of an executable whose value lies below the section
    /// `section` its header names.
    Outside { section: u32 },
    /// With no section (`SHN_ABS`, or a reserved index).
    Absolute,
    /// A common symbol.
    Common,
    /// Undefined in this file.
    Undefined,
}

impl SymbolPlace {
    /// The index of the section its header names: the one it lies in, or
    /// for a thread-local or outside symbol the one it is given.
    pub fn section(self) -> Option<u32> {
        match self {
            Self::InSection { section }
            | Self::ThreadLocal { section }
            | Self::Outside { section } => Some(section),
            Self::Absolute | Self::Common | Self::Undefined => None,
        }
    }

    /// Defined or common: anything but undefined.
    pub fn is_defined(self) -> bool {
        !matches!(self, Self::Undefined)
    }
}
