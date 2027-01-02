//! The pinned compiler and its linker on the fixture of
//! `tests-fixtures/dwarf-aranges`. The fixture's files, compiled in, and
//! the fixed part every entry script ends with (`oer-build-link-script`)
//! are held in memory (memfds the programs read
//! by their `/proc/<pid>/fd` paths, each source mapped back to its name in
//! the debug information). The programs start at the checkout's root and
//! write only their output, into a directory of this process's build under
//! `CARGO_TARGET_TMPDIR`; a later program reads an earlier one's output
//! there (a crate through `--extern`).
use oer_analysis_elf::{
    Executable,
    dwarf::{Symbolizer, load},
};
use oer_build_repository_toolchain::{Tool, program};
use std::{process::Command, sync::Arc};

#[expect(dead_code, reason = "this test uses the parts it needs")]
mod build;

use build::{Build, OnFailure, held};

fn run(command: &mut Command) {
    let output = command.output().expect("run the pinned compiler or linker");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn staged_links_keep_cu_ranges_without_the_malformed_lto_accelerator() {
    let files = [
        (
            "main.rs",
            include_str!("../tests-fixtures/dwarf-aranges/main.rs"),
        ),
        (
            "shared.rs",
            include_str!("../tests-fixtures/dwarf-aranges/shared.rs"),
        ),
        (
            "leaf.rs",
            include_str!("../tests-fixtures/dwarf-aranges/leaf.rs"),
        ),
        (
            "link.x",
            include_str!("../tests-fixtures/dwarf-aranges/link.x"),
        ),
    ]
    .map(|(name, text)| (name, held(name, text.as_bytes())));
    let file = |name: &str| {
        &files
            .iter()
            .find(|(file, _)| *file == name)
            .expect("a fixture file")
            .1
            .1
    };
    // An entry script of nothing but the fixed part.
    let fixed = oer_build_link_script::render(&oer_build_link_script::Script {
        header: "the fixed part".into(),
        kind: oer_build_link_script::Kind::Entry,
        items: Vec::new(),
    })
    .expect("the fixed part");
    let dwarf_x = held("fixed.x", fixed.as_bytes());
    let build = Build::new("dwarf-aranges", OnFailure::Remove);
    for target in [
        "riscv32imafc-unknown-none-elf",
        "riscv32imac-unknown-none-elf",
    ] {
        let directory = build.case(target);
        let directory = directory.as_path();
        let output = |name: &str| directory.join(name).into_os_string().into_string().unwrap();
        let compiler = || {
            let mut compiler = Command::new(
                program(oer_host_os_process::Parent::test_owner(), Tool::Rustc)
                    .expect("pinned rustc"),
            );
            // The compiler's own temporaries stay in its build directory.
            compiler
                .current_dir(build::root())
                .env("TMPDIR", directory)
                .args([
                    "--edition=2024",
                    "--target",
                    target,
                    "-Copt-level=3",
                    "-Cdebuginfo=2",
                    "-Cpanic=abort",
                    "-Ccodegen-units=1",
                ])
                .arg(format!("-Ldependency={}", output("")));
            for name in ["main.rs", "shared.rs", "leaf.rs"] {
                compiler.arg(format!("--remap-path-prefix={}={name}", file(name)));
            }
            compiler
        };
        run(compiler().args([
            "--crate-type=rlib",
            "--crate-name=leaf",
            "-Cembed-bitcode=yes",
            file("leaf.rs"),
            "-o",
            &output("libleaf.rlib"),
        ]));
        run(compiler().args([
            "--crate-type=rlib",
            "--crate-name=shared",
            "-Cembed-bitcode=yes",
            &format!("--extern=leaf={}", output("libleaf.rlib")),
            file("shared.rs"),
            "-o",
            &output("libshared.rlib"),
        ]));
        let link = |name: &str, staged: bool| {
            let mut compiler = compiler();
            compiler.args([
                "--crate-type=bin",
                "--crate-name=fixture",
                &format!("--extern=shared={}", output("libshared.rlib")),
                "-Clto=fat",
                "-Clink-arg=--emit-relocs",
            ]);
            if staged {
                compiler.arg(format!("-Clink-arg=-T{}", dwarf_x.1));
            }
            compiler.arg(format!("-Clink-arg=-T{}", file("link.x")));
            run(compiler.args([file("main.rs"), "-o", &output(name)]));
            std::fs::read(directory.join(name)).expect("linked fixture")
        };
        let before = link("before.elf", false);
        let after = link("after.elf", true);
        let original = Executable::read(&before).expect("original ELF");
        let fixed = Executable::read(&after).expect("staged ELF");

        let dwarf = load(original.contents()).expect("original DWARF");
        let mut headers = dwarf.debug_aranges.headers();
        let mut overflow = false;
        while let Some(header) = headers.next().expect("aranges header") {
            let mut entries = header.entries();
            while let Some(entry) = entries.next().transpose() {
                overflow |= entry.is_err();
            }
        }
        assert!(overflow, "the pinned LTO must reproduce the backward span");
        assert!(fixed.section_by_name(".debug_aranges").is_none());
        assert!(fixed.section_by_name(".rela.debug_aranges").is_none());
        let allocated = |elf: &Executable<'_>| {
            elf.sections()
                .filter(|section| section.allocated)
                .map(|section| {
                    (
                        section.name.to_owned(),
                        section.address,
                        section.size,
                        section.data.to_vec(),
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(allocated(&original), allocated(&fixed));
        let original = Symbolizer::new(&before).expect("original symbolizer");
        let copied = Symbolizer::new(&after).expect("staged symbolizer");
        let shared = Symbolizer::shared(Arc::from(&after[..])).expect("shared symbolizer");
        let leaf = fixed.symbol("leaf").expect("leaf symbol");
        let frames = copied
            .frames(
                oer_portable_values_address_space::Address::of_field("leaf", leaf.address).unwrap(),
            )
            .expect("leaf frames");
        assert!(frames.iter().any(|frame| {
            frame
                .file
                .as_deref()
                .is_some_and(|file| file.ends_with("leaf.rs"))
                && frame.line == Some(5)
        }));
        let code = oer_analysis_elf::dwarf::code(&load(fixed.contents()).unwrap()).unwrap();
        let mut deepest = 0;
        for function in
            oer_analysis_riscv_program::code::functions(&fixed).expect("fixture functions")
        {
            for address in
                (function.address.get()..function.address.get() + function.size.get()).step_by(2)
            {
                let frames = copied
                    .frames(oer_portable_values_address_space::Address::new(address))
                    .expect("staged frames");
                // The one walk of all code names at each address what the question of that address does.
                let mut asked: Vec<_> = frames
                    .iter()
                    .filter_map(|frame| frame.function.as_deref())
                    .collect();
                let mut walked: Vec<_> = code
                    .iter()
                    .filter(|code| (code.begins..code.ends).contains(&u64::from(address)))
                    .map(|code| code.function.as_str())
                    .collect();
                asked.sort_unstable();
                walked.sort_unstable();
                assert_eq!(asked, walked, "{address:#x}");
                deepest = deepest.max(walked.len());
                assert_eq!(
                    frames,
                    original
                        .frames(oer_portable_values_address_space::Address::new(address))
                        .expect("original frames")
                );
                assert_eq!(
                    frames,
                    shared
                        .frames(oer_portable_values_address_space::Address::new(address))
                        .expect("shared frames")
                );
            }
        }
        assert!(deepest > 1, "the fixture has inlined functions");
    }
}
