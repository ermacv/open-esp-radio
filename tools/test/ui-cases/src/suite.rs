//! The cases of one directory of one crate, for one target.
use crate::{
    artifacts::{Artifacts, field, host, messages},
    build_in::BuildIn as _,
    markers::{Reported, markers, unlike},
};
use serde_json::Value;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

/// What the rejected twin of a case is compiled with.
const CFG: &str = "ui_reject";

/// A twin of a case.
#[derive(Clone, Copy)]
enum Twin {
    /// The case as it is written.
    Written,
    /// The case with [`CFG`].
    Rejected,
}

impl Twin {
    const fn name(self) -> &'static str {
        match self {
            Self::Written => "written",
            Self::Rejected => "rejected",
        }
    }
}

/// The cases and the compiler with what they may name.
pub(crate) struct Suite {
    /// The crate's directory: rustc names a case below it.
    directory: PathBuf,
    /// The directory of the cases below it.
    cases: &'static str,
    /// Where the compiler of each twin writes.
    scratch: PathBuf,
    target: String,
    libraries: Artifacts,
}

impl Suite {
    /// The cases of `tests/ui`, over what the crate's test `ui` may name: the crate with
    /// `features` and its development dependencies.
    pub(crate) fn host(directory: &Path, temporary: &Path, features: &[(&str, bool)]) -> Self {
        let mut cargo = cargo();
        cargo.args(["--offline", "--test", "ui"]);
        for (feature, _) in features.iter().filter(|(_, enabled)| *enabled) {
            cargo.args(["--features", feature]);
        }
        Self::over(cargo, directory, temporary, "tests/ui", host(directory))
    }

    /// The cases of `tests/chip-ui` for `target`, over `packages`.
    pub(crate) fn chip(
        directory: &Path,
        temporary: &Path,
        target: &str,
        packages: &[(&str, Option<&str>)],
    ) -> Self {
        let mut cargo = cargo();
        cargo.arg("--lib");
        for (package, feature) in packages {
            cargo.args(["-p", package]);
            if let Some(feature) = feature {
                cargo.args(["--features", &format!("{package}/{feature}")]);
            }
        }
        Self::over(
            cargo,
            directory,
            temporary,
            "tests/chip-ui",
            target.to_owned(),
        )
    }

    /// The suite of `cases` over the libraries that `cargo` builds for `target`.
    fn over(
        mut cargo: Command,
        directory: &Path,
        temporary: &Path,
        cases: &'static str,
        target: String,
    ) -> Self {
        let package = env::var("CARGO_PKG_NAME").expect("cargo sets CARGO_PKG_NAME for tests");
        let all = temporary.join("ui-cases");
        cargo
            .current_dir(directory)
            .args(["--locked", "--message-format=json", "--target", &target])
            .build_in(&all.join("build"));
        let built = cargo.output().expect("the cargo running this test runs");
        assert!(
            built.status.success(),
            "the libraries of {package}'s {cases}: {}",
            String::from_utf8_lossy(&built.stderr)
        );
        let libraries = Artifacts::read(&built.stdout, &target, "rmeta");
        assert!(
            !libraries.is_empty(),
            "cargo names the libraries that it built"
        );
        Self {
            directory: directory.to_owned(),
            cases,
            scratch: all.join(package).join(cases),
            target,
            libraries,
        }
    }

    /// Check every case, a few at a time.
    pub(crate) fn run(&self) {
        for twin in [Twin::Written, Twin::Rejected] {
            fs::create_dir_all(self.scratch.join(twin.name()))
                .expect("create the directory of a twin");
        }
        let cases = case_paths(&self.directory.join(self.cases));
        let next = AtomicUsize::new(0);
        let failures: Vec<String> = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..jobs().min(cases.len()))
                .map(|_| {
                    scope.spawn(|| {
                        let mut failures = Vec::new();
                        // ORDERING: the index alone is shared, and the cases are only read.
                        while let Some(case) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
                            failures.extend(self.check(case));
                        }
                        failures
                    })
                })
                .collect();
            workers
                .into_iter()
                .flat_map(|worker| worker.join().expect("a worker ends"))
                .collect()
        });
        assert!(failures.is_empty(), "\n{}", failures.join("\n"));
    }

    /// What is wrong with the case at `path`.
    fn check(&self, path: &Path) -> Vec<String> {
        let name = path
            .file_name()
            .expect("a case has a name")
            .to_string_lossy()
            .into_owned();
        let source = fs::read_to_string(path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        let mut failures: Vec<String> = self
            .errors(&name, Twin::Written)
            .into_iter()
            .map(|error| format!("as written it does not compile:\n{}", error.text))
            .collect();
        match markers(&source) {
            Ok(expected) => {
                let reported = self.errors(&name, Twin::Rejected);
                if reported.is_empty() {
                    failures.push(format!("with `{CFG}` it compiles"));
                } else {
                    failures.extend(unlike(&expected, &reported));
                }
            }
            Err(error) => failures.push(error),
        }
        failures
            .into_iter()
            .map(|failure| format!("{}/{name}: {failure}", self.cases))
            .collect()
    }

    /// The errors of one twin of the case `name`.
    fn errors(&self, name: &str, twin: Twin) -> Vec<Reported> {
        let case = format!("{}/{name}", self.cases);
        let mut rustc = Command::new("rustc");
        rustc.current_dir(&self.directory).args([
            "--edition=2024",
            "--crate-type=lib",
            "--emit=metadata",
            "--error-format=json",
            "-Awarnings",
            "--target",
            &self.target,
        ]);
        if let Twin::Rejected = twin {
            rustc.args(["--cfg", CFG]);
        }
        rustc
            .arg("--out-dir")
            .arg(self.scratch.join(twin.name()))
            .arg(&case);
        self.libraries.give(&mut rustc);
        let output = rustc.output().expect("the pinned rustc runs");
        let errors: Vec<Reported> = messages(&output.stderr)
            .filter_map(|message| reported(&message, &case))
            .collect();
        assert!(
            output.status.success() == errors.is_empty(),
            "{case}: rustc's exit and its errors do not agree: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        errors
    }
}

/// cargo as it runs this test, to check libraries.
fn cargo() -> Command {
    let mut cargo = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    cargo.arg("check");
    cargo
}

/// How many cases are checked at a time: as many as cargo was given jobs.
fn jobs() -> usize {
    env::var("CARGO_BUILD_JOBS")
        .ok()
        .and_then(|jobs| jobs.parse().ok())
        .filter(|jobs| *jobs > 0)
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, usize::from))
}

/// The error of `message`, a diagnostic of rustc's on `case`; none for a warning, a note and
/// rustc's count of what it said.
fn reported(message: &Value, case: &str) -> Option<Reported> {
    let text = field(message, "message").as_str()?;
    if field(message, "level") != "error" || text.starts_with("aborting due to") {
        return None;
    }
    // A lint's code is its name, which rustc's text does not show.
    let header = match field(field(message, "code"), "code").as_str() {
        Some(code) if code.starts_with('E') => format!("error[{code}]: {text}"),
        _ => format!("error: {text}"),
    };
    let rendered = field(message, "rendered").as_str();
    Some(Reported {
        text: rendered.unwrap_or(&header).to_owned(),
        line: line_in(message, case),
        header,
    })
}

/// The line of `case` that the primary span of `diagnostic` lies in, or that of the macro call in
/// `case` that the span came from.
fn line_in(diagnostic: &Value, case: &str) -> Option<usize> {
    let mut span = field(diagnostic, "spans")
        .as_array()?
        .iter()
        .find(|span| field(span, "is_primary") == true)?;
    while field(span, "file_name") != case {
        span = field(span, "expansion").get("span")?;
    }
    field(span, "line_start").as_u64()?.try_into().ok()
}

/// The `*.rs` files of `directory`, sorted: each is a case.
fn case_paths(directory: &Path) -> Vec<PathBuf> {
    let unread = |error: std::io::Error| -> ! { panic!("read {}: {error}", directory.display()) };
    let mut paths: Vec<PathBuf> = fs::read_dir(directory)
        .unwrap_or_else(|error| unread(error))
        .map(|entry| entry.unwrap_or_else(|error| unread(error)).path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "rs"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "{} holds no cases", directory.display());
    paths
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn span(file: &str, line: usize) -> Value {
        json!({ "is_primary": true, "file_name": file, "line_start": line })
    }

    #[test]
    fn an_error_is_read_with_its_line_in_the_case() {
        let case = "tests/ui/c.rs";
        let read = |spans: Value, code: Value| {
            reported(
                &json!({
                    "message": "mismatched types", "level": "error", "code": code, "spans": spans,
                    "rendered": "in full",
                }),
                case,
            )
            .unwrap()
        };
        let coded = json!({ "code": "E0308" });
        let error = read(json!([span(case, 7)]), coded.clone());
        assert_eq!(
            error,
            Reported {
                header: "error[E0308]: mismatched types".into(),
                line: Some(7),
                text: "in full".into(),
            }
        );
        assert_eq!(
            read(json!([span("src/lib.rs", 3)]), coded.clone()).line,
            None
        );
        // Out of a macro of a library, called in the case.
        let mut called = span("src/lib.rs", 3);
        called["expansion"] = json!({ "span": span(case, 12) });
        assert_eq!(read(json!([called]), coded).line, Some(12));
        // An error without a code, and a lint's.
        for code in [Value::Null, json!({ "code": "unused_must_use" })] {
            assert_eq!(read(json!([]), code).header, "error: mismatched types");
        }
    }

    #[test]
    fn a_warning_and_the_count_of_the_errors_are_none() {
        for (level, message) in [
            ("warning", "unused variable: `a`"),
            ("error", "aborting due to 3 previous errors"),
            ("failure-note", "For more information about this error"),
        ] {
            let message = json!({ "message": message, "level": level, "spans": [] });
            assert_eq!(reported(&message, "tests/ui/c.rs"), None);
        }
    }
}
