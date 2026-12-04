use super::*;

fn environment(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
    let pairs: Vec<(String, String)> = pairs
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    move |name| {
        pairs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into())
    }
}

fn no_sysroot(_: &OsStr) -> Result<PathBuf> {
    Err("no sysroot in this test".into())
}

#[test]
fn a_non_empty_override_names_the_program() {
    for tool in Tool::ALL {
        let program = program_in(
            tool,
            environment(&[(tool.variable(), "/opt/x")]),
            no_sysroot,
            |_| false,
        );
        assert_eq!(program.unwrap(), OsString::from("/opt/x"));
    }
}

#[test]
fn without_an_override_path_tools_are_their_names() {
    let env = environment(&[("CARGO", "")]);
    for tool in [Tool::Cargo, Tool::Rustc] {
        assert_eq!(
            program_in(tool, &env, no_sysroot, |_| false).unwrap(),
            OsString::from(tool.name())
        );
    }
}

#[test]
fn llvm_tools_come_from_the_sysroot_of_the_selected_rustc() {
    let directory = Path::new("/sysroot/lib/rustlib/host/bin");
    let nm = directory.join(format!("llvm-nm{}", std::env::consts::EXE_SUFFIX));
    let is_file = |path: &Path| path == nm;
    let seen = std::cell::RefCell::new(None);
    let program = program_in(
        Tool::LlvmNm,
        environment(&[("LLVM_NM", ""), ("RUSTC", "/pinned/rustc")]),
        |rustc| {
            *seen.borrow_mut() = Some(rustc.to_owned());
            Ok(directory.to_owned())
        },
        is_file,
    )
    .unwrap();
    assert_eq!(program, nm.clone().into_os_string());
    assert_eq!(seen.into_inner(), Some(OsString::from("/pinned/rustc")));
    // A missing component is an error naming the override, not PATH's tool.
    let error = program_in(
        Tool::LlvmObjdump,
        environment(&[]),
        |_| Ok(directory.to_owned()),
        is_file,
    )
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("llvm-tools") && error.contains("LLVM_OBJDUMP"),
        "{error}"
    );
}

#[test]
fn every_recorded_tool_is_listed_once_with_llvm_objdump() {
    let names: Vec<_> = Tool::ALL.into_iter().map(Tool::name).collect();
    assert_eq!(
        names,
        ["rustc", "cargo", "llvm-objcopy", "llvm-nm", "llvm-objdump"]
    );
}

#[test]
fn the_host_triple_is_the_host_line_of_rustc_verbose_version() {
    let verbose = "rustc 1.95.0\nbinary: rustc\nhost: x86_64-unknown-linux-gnu\nrelease: 1.95.0\n";
    assert_eq!(super::host_of(verbose).unwrap(), "x86_64-unknown-linux-gnu");
    assert!(super::host_of("rustc 1.95.0\n").is_err());
}

#[test]
fn the_sysroot_is_asked_of_rustc_at_the_checkout_root() {
    let root = Path::new("/checkout");
    let asked = std::cell::RefCell::new(Vec::new());
    let bin = sysroot_bin_at(root, |directory, arguments| {
        asked.borrow_mut().push(directory.to_owned());
        Ok(match arguments {
            ["--print", "sysroot"] => "/pinned/sysroot\n".to_owned(),
            ["-vV"] => "rustc 1.0\nhost: x86_64-unknown-linux-gnu\n".to_owned(),
            _ => return Err("an unexpected question".into()),
        })
    })
    .unwrap();
    assert_eq!(
        bin,
        Path::new("/pinned/sysroot/lib/rustlib/x86_64-unknown-linux-gnu/bin")
    );
    // Both questions are asked where the pin lies, never in the caller's
    // directory.
    assert_eq!(asked.into_inner(), [root, root]);
}

#[test]
fn the_host_target_is_asked_of_rustc_at_the_checkout_root() {
    let root = Path::new("/checkout");
    let asked = std::cell::RefCell::new(Vec::new());
    let host = host_target_at(root, |directory, arguments| {
        asked.borrow_mut().push(directory.to_owned());
        match arguments {
            ["-vV"] => Ok("rustc 1.0\nhost: riscv64gc-unknown-linux-gnu\n".to_owned()),
            _ => Err("an unexpected question".into()),
        }
    })
    .unwrap();
    assert_eq!(host, "riscv64gc-unknown-linux-gnu");
    assert_eq!(asked.into_inner(), [root]);
}

#[test]
fn every_version_is_asked_at_the_checkout_root_and_a_missing_tool_has_none() {
    let root = Path::new("/checkout");
    let asked = std::cell::RefCell::new(Vec::new());
    let versions = versions_at(
        root,
        |tool| match tool {
            Tool::LlvmNm => Err("no llvm-tools in this test".into()),
            _ => Ok(OsString::from(format!("/bin/{}", tool.name()))),
        },
        |program, directory, arguments| {
            asked.borrow_mut().push((
                program.to_owned(),
                directory.to_owned(),
                arguments.join(" "),
            ));
            (program != "/bin/llvm-objcopy").then(|| format!("{} 1.0", program.display()))
        },
    );
    let expected = Tool::ALL
        .into_iter()
        .map(|tool| match tool {
            Tool::LlvmNm => ToolVersion {
                tool,
                program: "llvm-nm".to_owned(),
                version: None,
            },
            Tool::LlvmObjcopy => ToolVersion {
                tool,
                program: "/bin/llvm-objcopy".to_owned(),
                version: None,
            },
            _ => ToolVersion {
                tool,
                program: format!("/bin/{}", tool.name()),
                version: Some(format!("/bin/{} 1.0", tool.name())),
            },
        })
        .collect::<Vec<_>>();
    assert_eq!(versions, expected);
    // Every tool found is asked where the pin lies, with its own arguments.
    let asked = asked.into_inner();
    assert_eq!(asked.len(), Tool::ALL.len() - 1);
    for (program, directory, arguments) in asked {
        assert_eq!(directory, root, "{}", program.display());
        let tool = Tool::ALL
            .into_iter()
            .find(|tool| program == format!("/bin/{}", tool.name()).as_str())
            .unwrap();
        assert_eq!(arguments, tool.version_arguments().join(" "));
    }
}
