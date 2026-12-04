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

/// A control that fails with `code` at its `at`-th checkpoint inside the
/// container and object parse (the phases `Members`, `ReadCaptured` and
/// `Elf`), and counts those checkpoints.
struct Fault {
    code: ErrorCode,
    at: u64,
    seen: u64,
    position: RunPosition,
}
impl RunControl for Fault {
    fn checkpoint(&mut self, _: u64) -> Result<()> {
        if !matches!(
            self.position.phase,
            RunPhase::Members | RunPhase::ReadCaptured | RunPhase::Elf
        ) {
            return Ok(());
        }
        self.seen += 1;
        if self.seen == self.at {
            return Err(Error::new(self.code, "injected fault"));
        }
        Ok(())
    }
    fn position(&self) -> RunPosition {
        self.position
    }
    fn set_position(&mut self, position: RunPosition) {
        self.position = position;
    }
}

/// The analysis with `code` injected at the `at`-th parse checkpoint: its
/// result and the gaps it reported.
fn analyze(code: ErrorCode, at: u64) -> Run {
    let memory = WorkingMemory::new(64 << 20).unwrap();
    let mut control = Fault {
        code,
        at,
        seen: 0,
        position: RunPosition::default(),
    };
    let mut gaps = 0;
    let result = analyze_library(
        &[archive()],
        Assumptions::default(),
        &oer_tools_analysis_riscv_lift::RiscvDecoder,
        &memory,
        &mut control,
        &mut |outcome, _| {
            if matches!(outcome, LibraryOutcome::Gap { .. }) {
                gaps += 1;
            }
            Ok(())
        },
    )
    .map(|_| ());
    Run(result, gaps, control.seen)
}

/// A run's result, its gaps and its parse checkpoints.
struct Run(Result<()>, u64, u64);

#[test]
fn a_tool_fault_inside_the_member_parse_is_never_an_input_gap() {
    let Run(result, gaps, parse) = analyze(ErrorCode::Invariant, 0);
    result.expect("no fault injected");
    assert_eq!(gaps, 0);
    assert!(parse > 2, "the parse has checkpoints to fail at");
    let mut converted = 0;
    for at in 1..=parse {
        let Run(result, gaps, _) = analyze(ErrorCode::Invariant, at);
        assert_eq!(
            result.map_err(|error| error.code),
            Err(ErrorCode::Invariant),
            "a tool fault at parse checkpoint {at} fails the operation"
        );
        assert_eq!(gaps, 0, "no gap for a tool fault at checkpoint {at}");
        // The same place failing as the input does is a gap of that input
        // wherever the container's framing turns it into one.
        let Run(result, gaps, _) = analyze(ErrorCode::Integrity, at);
        if result.is_ok() && gaps > 0 {
            converted += 1;
        }
    }
    assert!(
        converted > 0,
        "some parse checkpoint reports an input fault as a gap"
    );
}
