//! In-process inventory of captured executables, identified by content.
#![cfg_attr(
    test,
    allow(
        clippy::allow_attributes,
        clippy::allow_attributes_without_reason,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
#![cfg_attr(
    test,
    expect(
        clippy::cast_possible_truncation,
        reason = "test code: a cast or a dropped result in a test loses no product's value"
    )
)]
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    reason = "test code: a test may panic"
)]
#[allow(dead_code)]
mod support;
use oer_tools_analysis_blobray_application::captured::inventory;
use oer_tools_analysis_blobray_application::in_process::Executable;
use oer_tools_analysis_blobray_domain::*;
use oer_tools_analysis_riscv_model::Work;
use oer_tools_analysis_riscv_model::*;

/// The work a test operation may spend: far above what any fixture needs.
const WORK_UNITS: u64 = 1_000_000_000;

fn inventory_of(bytes: Vec<u8>) -> (Executable, ArtifactInventory) {
    let executable = Executable::new(bytes);
    let mut control = Work::new(WORK_UNITS);
    let inventory = inventory(&executable, &mut control).unwrap();
    (executable, inventory)
}

#[test]
fn archive_members_are_occurrences_of_the_archive_content() {
    let elf = support::elf();
    let (archive, inventory) = inventory_of(support::archive(
        &[
            (b"same.o", &elf),
            (b"same.o", &elf),
            (b"notes.txt", b"text"),
        ],
        false,
    ));
    assert_eq!(inventory.kind, ContainerKind::Archive);
    assert!(inventory.members_complete);
    assert_eq!(inventory.objects.len(), 3);
    for (ordinal, object) in inventory.objects.iter().enumerate() {
        assert_eq!(object.id.artifact, *archive.id());
        assert_eq!(
            object.id.location,
            ObjectLocation::ArchiveMember {
                ordinal: ordinal as u64
            }
        );
    }
    // Repeated names and bytes stay distinct occurrences of one content.
    assert_eq!(inventory.objects[0].name.as_deref(), Some(&b"same.o"[..]));
    assert_eq!(
        inventory.objects[0].content,
        Some(ArtifactId::of_bytes(&elf))
    );
    assert_eq!(inventory.objects[0].content, inventory.objects[1].content);
    let symbols = &inventory.objects[1].elf.as_ref().unwrap().symbols;
    assert!(
        symbols
            .iter()
            .all(|s| s.id.object == inventory.objects[1].id)
    );
    assert!(
        symbols
            .iter()
            .any(|s| s.name.as_deref() == Some(&b"same"[..]))
    );
    // A member that is no ELF keeps its bytes' identity and a diagnostic.
    let notes = &inventory.objects[2];
    assert!(notes.elf.is_none());
    assert_eq!(notes.content, Some(ArtifactId::of_bytes(b"text")));
    assert!(
        notes
            .diagnostics
            .iter()
            .any(|d| d.code == DiagnosticCode::UnsupportedFormat)
    );
    assert!(!inventory.complete());
}

#[test]
fn a_standalone_elf_is_one_object_with_its_tables() {
    let elf = support::elf();
    let (executable, inventory) = inventory_of(elf.clone());
    assert_eq!(inventory.kind, ContainerKind::Elf);
    assert_eq!(inventory.objects.len(), 1);
    let object = &inventory.objects[0];
    assert_eq!(object.id.location, ObjectLocation::Standalone);
    assert_eq!(object.content.as_ref(), Some(executable.id()));
    let tables = object.elf.as_ref().unwrap();
    assert!(!tables.sections.is_empty() && !tables.symbols.is_empty());
    assert!(inventory.complete());
}

#[test]
fn thin_members_and_broken_framing_stay_visible_as_incomplete() {
    let elf = support::elf();
    let (_, thin) = inventory_of(support::archive(&[(b"member.o", &elf)], true));
    assert_eq!(thin.kind, ContainerKind::ThinArchive);
    let member = &thin.objects[0];
    assert!(member.content.is_none() && member.elf.is_none());
    assert_eq!(member.diagnostics[0].code, DiagnosticCode::MissingMember);
    assert!(!thin.complete());

    let mut truncated = support::archive(&[(b"first.o", &elf), (b"second.o", &elf)], false);
    truncated.truncate(truncated.len() - 3);
    // An archive cut inside a member: the members before the cut and one
    // diagnostic, the rest of the membership unknown.
    let (_, short) = inventory_of(truncated);
    assert!(!short.members_complete);
    assert_eq!(short.objects.len(), 1);
    assert!(short.objects[0].elf.is_some());
    assert_eq!(
        short.diagnostics.iter().map(|d| d.code).collect::<Vec<_>>(),
        [DiagnosticCode::MalformedContainer]
    );
    assert!(!short.complete());

    // An archive the reading refuses is the file itself, one member that
    // reads as no ELF.
    let (_, header) = inventory_of(b"!<arch>\nnot a member header".to_vec());
    assert_eq!(header.objects.len(), 1);
    assert_eq!(header.objects[0].id.location, ObjectLocation::Standalone);
    assert_eq!(
        header.objects[0].diagnostics[0].code,
        DiagnosticCode::UnsupportedFormat
    );
    assert!(!header.complete());
}

#[test]
fn exhausted_budgets_fail_the_inventory() {
    let executable = Executable::new(support::archive(&[(b"a.o", &support::elf())], false));
    let mut control = Work::new(1);
    let error = inventory(&executable, &mut control).unwrap_err();
    assert_eq!(error.code, ErrorCode::ResourceLimited);
}
