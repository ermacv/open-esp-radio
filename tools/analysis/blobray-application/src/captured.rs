//! Captured executables read in process, identified by content: their
//! container members, object inventory and bytes.
use crate::in_process::Executable;
use crate::*;

#[cfg(test)]
mod tests;

/// One object of a captured executable, borrowed for a visit: its name for
/// the visit, its bytes for as long as the executable's.
pub(crate) struct Member<'n, 'e> {
    pub id: ObjectId,
    pub name: Option<&'n [u8]>,
    /// The object's bytes, or why the container holds none: a thin archive
    /// member names an external file.
    pub bytes: std::result::Result<&'e [u8], Diagnostic>,
}

/// Container framing of a captured executable.
pub(crate) struct Container {
    pub kind: ContainerKind,
    /// Framing that stops member enumeration; later members are unknown.
    pub framing: Option<Diagnostic>,
}

type MemberVisit<'v, 'e> = dyn for<'n> FnMut(Member<'n, 'e>, &mut Work) -> Result<()> + 'v;

/// Present every object of `executable` to `visit` in container order: an
/// archive's members as the ELF reading walks them, or the file itself.
pub(crate) fn visit_members<'e>(
    executable: &'e Executable,
    control: &mut Work,
    visit: &mut MemberVisit<'_, 'e>,
) -> Result<Container> {
    control.phase(RunPhase::Members)?;
    let source: &'e [u8] = executable.bytes();
    let kind = if source.starts_with(b"!<arch>\n") {
        ContainerKind::Archive
    } else if source.starts_with(b"!<thin>\n") {
        ContainerKind::ThinArchive
    } else if source.starts_with(b"\x7fELF") {
        ContainerKind::Elf
    } else {
        ContainerKind::Unsupported
    };
    let framing = |context: &str, error: &dyn std::fmt::Display| Diagnostic {
        code: DiagnosticCode::MalformedContainer,
        context: context.into(),
        message: error.to_string(),
    };
    // An archive is walked by its members; an archive the reading refuses
    // has no known member; any other file, read or refused, is its own one
    // member.
    let archive = match oer_tools_analysis_elf::File::read(source) {
        Ok(oer_tools_analysis_elf::File::Archive(archive)) => archive,
        Err(error) if matches!(kind, ContainerKind::Archive | ContainerKind::ThinArchive) => {
            return Ok(Container {
                kind,
                framing: Some(framing("archive header; membership unknown", &error)),
            });
        }
        Ok(
            oer_tools_analysis_elf::File::Object(_) | oer_tools_analysis_elf::File::Executable(_),
        )
        | Err(_) => {
            visit(
                Member {
                    id: ObjectId {
                        artifact: executable.id().clone(),
                        location: ObjectLocation::Standalone,
                    },
                    name: None,
                    bytes: Ok(source),
                },
                control,
            )?;
            return Ok(Container {
                kind,
                framing: None,
            });
        }
    };
    for item in archive.members() {
        control.checkpoint(1)?;
        let (index, name, bytes) = match item {
            Ok(member) => (member.index, member.name, Ok(member.bytes)),
            Err(oer_tools_analysis_elf::NotObject {
                index,
                member,
                reason,
            }) => match reason {
                oer_tools_analysis_elf::Reason::NotElf(bytes)
                | oer_tools_analysis_elf::Reason::Bitcode(bytes)
                | oer_tools_analysis_elf::Reason::Malformed(_, bytes)
                | oer_tools_analysis_elf::Reason::NotRelocatable(_, bytes) => {
                    (index, member, Ok(bytes))
                }
                oer_tools_analysis_elf::Reason::Thin => (
                    index,
                    member,
                    Err(Diagnostic {
                        code: DiagnosticCode::MissingMember,
                        context: "thin member".into(),
                        message: "a thin archive names its member files; give the members \
                                  themselves"
                            .into(),
                    }),
                ),
                oer_tools_analysis_elf::Reason::Unreadable(error) => {
                    return Ok(Container {
                        kind,
                        framing: Some(framing(
                            "archive member; remaining membership unknown",
                            &error,
                        )),
                    });
                }
            },
        };
        let ordinal = index as u64;
        let mut position = control.position();
        position.member = Some(ordinal);
        position.table = None;
        position.entry = None;
        control.set_position(position);
        visit(
            Member {
                id: ObjectId {
                    artifact: executable.id().clone(),
                    location: ObjectLocation::ArchiveMember { ordinal },
                },
                name: Some(name.as_bytes()),
                bytes,
            },
            control,
        )?;
    }
    Ok(Container {
        kind,
        framing: None,
    })
}

/// Every ELF record of one object, materialized.
#[derive(Default)]
struct Tables {
    sections: Vec<SectionRecord>,
    symbols: Vec<SymbolRecord>,
    diagnostics: Vec<Diagnostic>,
}
impl ElfSink for Tables {
    fn section(&mut self, record: &SectionRecord, _: &mut Work) -> Result<()> {
        self.sections.push(record.clone());
        Ok(())
    }
    fn symbol(&mut self, record: &SymbolRecord, _: &mut Work) -> Result<()> {
        self.symbols.push(record.clone());
        Ok(())
    }
    fn diagnostic(&mut self, record: &Diagnostic, _: &mut Work) -> Result<()> {
        self.diagnostics.push(record.clone());
        Ok(())
    }
}

/// The inventory of one object: its content identity, ELF tables and
/// diagnostics.
pub(crate) fn object_inventory(
    member: Member<'_, '_>,
    control: &mut Work,
) -> Result<ObjectInventory> {
    let mut tables = Tables::default();
    let (content, elf) = match member.bytes {
        Ok(bytes) => {
            let (content, elf) = inspect_source(&bytes, &member.id, control, &mut tables)?;
            (Some(content), elf)
        }
        Err(diagnostic) => {
            tables.diagnostics.push(diagnostic);
            (None, None)
        }
    };
    Ok(ObjectInventory {
        id: member.id,
        name: member.name.map(<[u8]>::to_vec),
        content,
        elf: elf.map(|elf| ElfInventory {
            sections: tables.sections,
            symbols: tables.symbols,
            ..elf
        }),
        diagnostics: tables.diagnostics,
    })
}

/// The inventory of every object `executable` contains, in container order.
pub fn inventory(executable: &Executable, control: &mut Work) -> Result<ArtifactInventory> {
    let mut objects = Vec::new();
    let container = visit_members(executable, control, &mut |member, c| {
        objects.push(object_inventory(member, c)?);
        Ok(())
    })?;
    Ok(ArtifactInventory {
        kind: container.kind,
        members_complete: container.framing.is_none(),
        objects,
        diagnostics: container.framing.into_iter().collect(),
    })
}
