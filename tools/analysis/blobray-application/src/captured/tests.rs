use super::*;
use crate::library::{Assumptions, LibraryOutcome, analyze_library};

/// A GNU archive of two members, each defining one function that returns.
fn archive() -> Executable {
    let member = |name: &[u8]| {
        let mut object = object::write::Object::new(
            object::BinaryFormat::Elf,
            object::Architecture::Riscv32,
            object::Endianness::Little,
        );
        let text = object.add_section(Vec::new(), b".text".to_vec(), object::SectionKind::Text);
        object.append_section_data(text, &0x0000_8067_u32.to_le_bytes(), 4);
        object.add_symbol(object::write::Symbol {
            name: name.to_vec(),
            value: 0,
            size: 4,
            kind: object::SymbolKind::Text,
            scope: object::SymbolScope::Linkage,
            weak: false,
            section: object::write::SymbolSection::Section(text),
            flags: object::SymbolFlags::None,
        });
        object.write().unwrap()
    };
    let mut bytes = b"!<arch>\n".to_vec();
    for (name, payload) in [("a.o/", member(b"a")), ("b.o/", member(b"b"))] {
        bytes.extend_from_slice(
            format!(
                "{name:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
                0,
                0,
                0,
                644,
                payload.len()
            )
            .as_bytes(),
        );
        bytes.extend_from_slice(&payload);
        if payload.len() % 2 == 1 {
            bytes.push(b'\n');
        }
    }
    Executable::new(bytes)
}

/// The analysis within a work limit of `limit`: its result, the gaps it
/// reported and the work it spent.
fn analyze(limit: u64) -> Run {
    let mut control = Work::new(limit);
    let mut gaps = 0;
    let result = analyze_library(
        &[archive()],
        Assumptions {
            undeclared: crate::sets::read_as_every(),
            ..Assumptions::default()
        },
        &crate::sets::Riscv,
        &mut control,
        &mut |outcome, _| {
            if matches!(outcome, LibraryOutcome::Gap { .. }) {
                gaps += 1;
            }
            Ok(())
        },
    )
    .map(|_| ());
    Run(result, gaps, control.spent())
}

/// A run's result, its gaps and the work it spent.
struct Run(Result<()>, u64, u64);

#[test]
fn a_cut_inside_the_member_parse_is_never_an_input_gap() {
    let Run(result, gaps, spent) = analyze(u64::MAX);
    result.expect("within its work");
    assert_eq!(gaps, 0);
    for limit in 0..spent {
        let Run(result, gaps, _) = analyze(limit);
        assert_eq!(
            result.map_err(|error| error.code),
            Err(ErrorCode::ResourceLimited),
            "a cut at {limit} units fails the operation"
        );
        assert_eq!(gaps, 0, "no gap for a cut at {limit} units");
    }
}
