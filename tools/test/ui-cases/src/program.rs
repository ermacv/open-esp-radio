//! Programs over a repository's own libraries that must not build. The
//! cargo running the test builds the libraries once, locked and offline,
//! into a directory of the test process's own; the pinned rustc reads each
//! program on its standard input and checks it through code generation, so
//! an error of post-monomorphization constant evaluation (E0080) is
//! reported too. Nothing but the compilers' output is written, only in that
//! directory, and the libraries' drop removes it.
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// Libraries a program links: each crate's rlib and the directories of
/// their dependencies, for the host. They live in a directory of this
/// process's own, which their drop removes.
pub struct Libraries {
    root: PathBuf,
    directory: PathBuf,
    host: String,
    externs: BTreeMap<String, PathBuf>,
    dependencies: BTreeSet<PathBuf>,
}

impl Libraries {
    /// The libraries of `packages`, each `(package, features)`, built for
    /// the host by the cargo running this test, over the workspace at
    /// `root` as it is locked and without the network, into
    /// `<temporary>/<name>-<pid>`: this process's own directory, emptied
    /// first, which the libraries' drop removes.
    ///
    /// # Panics
    /// When the toolchain does not name its host or the build fails.
    pub fn build(root: &Path, temporary: &Path, name: &str, packages: &[(&str, &[&str])]) -> Self {
        let directory = temporary.join(format!("{name}-{}", std::process::id()));
        // A directory of this name is left by an ended process whose
        // process number this one has now.
        if let Err(error) = std::fs::remove_dir_all(&directory) {
            assert_eq!(
                error.kind(),
                std::io::ErrorKind::NotFound,
                "empty {}: {error}",
                directory.display()
            );
        }
        let version = Command::new("rustc")
            .current_dir(root)
            .arg("-vV")
            .output()
            .expect("the pinned rustc runs");
        assert!(version.status.success(), "rustc -vV");
        let host = String::from_utf8_lossy(&version.stdout)
            .lines()
            .find_map(|line| line.strip_prefix("host: "))
            .expect("rustc names its host")
            .to_owned();
        let build = directory.join("libraries");
        // The linker driver that links build scripts and proc macros writes
        // its temporaries below `TMPDIR`: they stay in this build.
        let temporaries = build.join("tmp");
        std::fs::create_dir_all(&temporaries).expect("the build's temporary directory");
        let mut cargo = Command::new(env!("CARGO"));
        cargo
            .current_dir(root)
            .env("TMPDIR", &temporaries)
            .args([
                "build",
                "--locked",
                "--offline",
                "--lib",
                "--message-format=json",
                "--target",
            ])
            .arg(&host)
            .arg("--target-dir")
            .arg(&build)
            // A configured build-dir otherwise escapes this build.
            .arg("--config")
            .arg(format!("build.build-dir={}", toml_string(&build)));
        for (package, features) in packages {
            cargo.args(["-p", package]);
            for feature in *features {
                cargo.args(["--features", &format!("{package}/{feature}")]);
            }
        }
        let built = cargo.output().expect("the cargo running this test runs");
        // Held from here, so a refused build removes its directory too.
        let mut libraries = Self {
            root: root.to_owned(),
            directory,
            host,
            externs: BTreeMap::new(),
            dependencies: BTreeSet::new(),
        };
        assert!(
            built.status.success(),
            "the libraries: {}",
            String::from_utf8_lossy(&built.stderr)
        );
        (libraries.externs, libraries.dependencies) = artifacts(&built.stdout, &libraries.host);
        assert!(
            !libraries.externs.is_empty(),
            "cargo names the libraries it built"
        );
        libraries
    }

    /// rustc's errors on `source`, a program over these libraries that must
    /// not build. rustc reads it on its standard input and writes what it
    /// writes into the directory of the case `case`, a name of one
    /// component, which is emptied first.
    ///
    /// # Panics
    /// When the program builds.
    pub fn refused(&self, case: &str, source: &str) -> String {
        let out = self.directory.join("cases").join(case);
        if let Err(error) = std::fs::remove_dir_all(&out) {
            assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
        }
        std::fs::create_dir_all(&out).expect("the program's build directory");
        let mut rustc = Command::new("rustc");
        rustc
            .current_dir(&self.root)
            .args([
                "--edition=2024",
                "--crate-type=bin",
                "--crate-name=program",
                "--emit=obj",
                "--target",
                &self.host,
            ])
            .arg("--out-dir")
            .arg(&out)
            .arg("-")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (name, artifact) in &self.externs {
            rustc
                .arg("--extern")
                .arg(format!("{name}={}", artifact.display()));
        }
        for dependency in &self.dependencies {
            rustc
                .arg("-L")
                .arg(format!("dependency={}", dependency.display()));
        }
        let mut child = rustc.spawn().expect("the pinned rustc runs");
        let mut stdin = child.stdin.take().expect("rustc's standard input");
        let source = source.to_owned();
        // rustc reads its whole source before it writes a diagnostic; the
        // writer runs beside the reader so neither pipe can fill first.
        let writer = std::thread::spawn(move || stdin.write_all(source.as_bytes()));
        let output = child.wait_with_output().expect("rustc ends");
        writer
            .join()
            .expect("the source writer ends")
            .expect("rustc reads the source");
        assert!(!output.status.success(), "the program builds");
        String::from_utf8(output.stderr).expect("rustc writes text")
    }
}

impl Drop for Libraries {
    /// Remove this process's directory, the libraries and every case's
    /// output. A refused removal fails the test, unless it already fails.
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.directory)
            && error.kind() != std::io::ErrorKind::NotFound
            && !std::thread::panicking()
        {
            panic!("remove {}: {error}", self.directory.display());
        }
    }
}

/// `path` as a TOML basic string: quoted, with `"`, `\` and control
/// characters escaped.
///
/// # Panics
/// When `path` is not UTF-8, which TOML cannot name.
fn toml_string(path: &Path) -> String {
    let text = path.to_str().expect("a build directory TOML can name");
    let mut quoted = String::with_capacity(text.len().saturating_add(2));
    quoted.push('"');
    for character in text.chars() {
        match character {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            control if control.is_control() => {
                quoted.push_str(&format!("\\u{:04X}", u32::from(control)));
            }
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    quoted
}

/// The host rlib of every library cargo reports in `stdout` (its JSON
/// messages), by crate name, and the directories of every artifact, proc
/// macros included.
fn artifacts(stdout: &[u8], host: &str) -> (BTreeMap<String, PathBuf>, BTreeSet<PathBuf>) {
    let mut externs = BTreeMap::new();
    let mut dependencies = BTreeSet::new();
    for line in stdout.split(|byte| *byte == b'\n') {
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(line) else {
            continue;
        };
        if value.get("reason").and_then(serde_json::Value::as_str) != Some("compiler-artifact") {
            continue;
        }
        let Some(name) = value
            .get("target")
            .and_then(|target| target.get("name"))
            .and_then(serde_json::Value::as_str)
        else {
            continue;
        };
        let files = value
            .get("filenames")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_str)
            .map(Path::new);
        for path in files {
            if let Some(directory) = path.parent() {
                dependencies.insert(directory.to_owned());
            }
            if path
                .extension()
                .is_some_and(|extension| extension == "rlib")
                && path.components().any(|part| part.as_os_str() == host)
            {
                externs.insert(name.replace('-', "_"), path.to_owned());
            }
        }
    }
    (externs, dependencies)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_directory_is_a_toml_basic_string() {
        assert_eq!(toml_string(Path::new("/a b/c")), r#""/a b/c""#);
        assert_eq!(
            toml_string(Path::new("/q\"u\\o\tt")),
            r#""/q\"u\\o\u0009t""#
        );
    }

    #[test]
    fn the_host_rlibs_are_the_externs_and_every_directory_is_searched() {
        let stdout = br#"{"reason":"compiler-artifact","target":{"name":"oer-portable-mmio"},"filenames":["/b/x86_64-unknown-linux-gnu/debug/deps/liboer_portable_mmio-1.rlib","/b/x86_64-unknown-linux-gnu/debug/deps/liboer_portable_mmio-1.rmeta"]}
{"reason":"compiler-artifact","target":{"name":"bytemuck_derive"},"filenames":["/b/debug/deps/libbytemuck_derive-2.so"]}
{"reason":"build-script-executed","target":{"name":"other"}}
not json
{"reason":"build-finished","success":true}
"#;
        let (externs, dependencies) = artifacts(stdout, "x86_64-unknown-linux-gnu");
        assert_eq!(
            externs,
            BTreeMap::from([(
                "oer_portable_mmio".to_owned(),
                PathBuf::from("/b/x86_64-unknown-linux-gnu/debug/deps/liboer_portable_mmio-1.rlib")
            )])
        );
        assert_eq!(
            dependencies,
            BTreeSet::from([
                PathBuf::from("/b/debug/deps"),
                PathBuf::from("/b/x86_64-unknown-linux-gnu/debug/deps"),
            ])
        );
    }
}
