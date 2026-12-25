//! Programs over a repository's own libraries that must not build. The
//! cargo running the test builds the libraries once, locked and offline,
//! into a directory of the test process's own; the pinned rustc reads each
//! program on its standard input and checks it through code generation, so
//! an error of post-monomorphization constant evaluation (E0080) is
//! reported too. Nothing but the compilers' output is written, only in that
//! directory, and the libraries' drop removes it.
use crate::{
    BuildIn,
    artifacts::{Artifacts, host},
};
use std::{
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
    libraries: Artifacts,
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
        let host = host(root);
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
            .build_in(&build);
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
            libraries: Artifacts::default(),
        };
        assert!(
            built.status.success(),
            "the libraries: {}",
            String::from_utf8_lossy(&built.stderr)
        );
        libraries.libraries = Artifacts::read(&built.stdout, &libraries.host, "rlib");
        assert!(
            !libraries.libraries.is_empty(),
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
        self.libraries.give(&mut rustc);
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
