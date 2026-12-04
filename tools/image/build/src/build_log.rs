//! The log of an image build: each step's standard error, kept beside the
//! bundle so a failure's cause survives the caller's terminal.

use std::{
    error::Error,
    path::{Path, PathBuf},
};

use oer_tools_os_durable::{Creation, FileSystem};
use oer_tools_os_process::{Parent, Program, Stream};

use crate::Result;

/// The log of one image build: every step's standard error, as the terminal
/// also shows it, so a failure's cause survives the caller's terminal.
pub struct BuildLog<'a> {
    /// The parent of the steps it runs.
    parent: Parent,
    /// The file system the log is a file of.
    fs: &'a dyn FileSystem,
    path: PathBuf,
}

/// A build step that failed, with the line that says why when one does, and
/// the build log holding its whole output.
#[derive(Debug)]
pub struct BuildStepFailed {
    pub step: String,
    pub cause: String,
    pub log: PathBuf,
}

impl std::fmt::Display for BuildStepFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} failed: {}", self.step, self.cause)
    }
}

impl Error for BuildStepFailed {}

impl<'a> BuildLog<'a> {
    /// Start an empty log at `path` in `fs`: a new file, or the one already
    /// there emptied.
    pub fn create(parent: Parent, fs: &'a dyn FileSystem, path: &Path) -> Result<Self> {
        let named = |error: std::io::Error| format!("{}: {error}", path.display());
        match fs.open_append(path, Creation::New) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                fs.open_append(path, Creation::Existing)
                    .map_err(named)?
                    .set_len(0)
                    .map_err(named)?;
            }
            Err(error) => return Err(named(error).into()),
        }
        Ok(Self {
            parent,
            fs,
            path: path.to_owned(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn append(&self, text: &str) -> Result<()> {
        self.fs
            .open_append(&self.path, Creation::Existing)?
            .write_all(text.as_bytes())?;
        Ok(())
    }

    /// Run `command` as the step `description`, copying its standard error
    /// to the terminal and the log.
    pub fn run(&self, command: &mut Program, description: &str) -> Result<()> {
        use std::io::BufRead as _;
        eprintln!("==> {description}");
        self.append(&format!("==> {description}\n"))?;
        command.stderr(Stream::piped());
        let mut child = oer_tools_os_process::owned::Child::spawn(self.parent, command)?;
        let stderr = child
            .take_stderr()
            .ok_or("the build step has no standard error")?;
        let mut file = self.fs.open_append(&self.path, Creation::Existing).ok();
        let copier = std::thread::spawn(move || -> Vec<String> {
            let mut lines = Vec::new();
            for line in std::io::BufReader::new(stderr)
                .lines()
                .map_while(std::io::Result::ok)
            {
                eprintln!("{line}");
                if let Some(file) = file.as_mut() {
                    let _ = file.write_all(format!("{line}\n").as_bytes());
                }
                lines.push(line);
            }
            lines
        });
        let status = child.wait_until(oer_tools_os_process::deadline::Deadline::after(
            std::time::Instant::now(),
            std::time::Duration::from_secs(30 * 60),
        ))?;
        let lines = copier.join().unwrap_or_default();
        if !status.success() {
            return Err(BuildStepFailed {
                step: description.to_owned(),
                cause: decisive_line(&lines).unwrap_or_else(|| format!("exit {status}")),
                log: self.path.clone(),
            }
            .into());
        }
        Ok(())
    }

    /// Record an in-process step's failure in the log and name the log.
    pub fn failed(
        &self,
        step: &str,
        error: Box<dyn Error + Send + Sync>,
    ) -> Box<dyn Error + Send + Sync> {
        let _ = self.append(&format!("==> {step}\n{error}\n"));
        BuildStepFailed {
            step: step.to_owned(),
            cause: error.to_string(),
            log: self.path.clone(),
        }
        .into()
    }
}

/// The line of a failed step's standard error that says why: an espflash
/// error id, else the last `error` line, else the last non-empty line.
pub fn decisive_line(lines: &[String]) -> Option<String> {
    let trimmed = || {
        lines
            .iter()
            .rev()
            .map(|line| line.trim())
            .filter(|line| !line.is_empty())
    };
    trimmed()
        .find(|line| line.contains("espflash::"))
        .or_else(|| {
            trimmed().find(|line| {
                let lower = line.to_ascii_lowercase();
                lower.starts_with("error") || lower.contains(" error:") || lower.contains("× ")
            })
        })
        .or_else(|| trimmed().next())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_starts_empty_over_an_earlier_one_and_names_a_failed_step() {
        use oer_tools_os_durable::Memory;
        let fs = Memory::new();
        let path = Path::new("/out/build.log");
        fs.put(path, b"the last build's log").unwrap();
        let log = BuildLog::create(Parent::test_owner(), &fs, path).unwrap();
        assert_eq!(fs.read(path).unwrap(), b"");
        let error = log.failed("encode", "no room".into());
        assert_eq!(error.to_string(), "encode failed: no room");
        assert_eq!(fs.read(path).unwrap(), b"==> encode\nno room\n");
        let fresh = Path::new("/out/fresh.log");
        BuildLog::create(Parent::test_owner(), &fs, fresh).unwrap();
        assert_eq!(fs.read(fresh).unwrap(), b"");
        assert!(
            BuildLog::create(Parent::test_owner(), &fs, Path::new("/absent/build.log")).is_err()
        );
        // A directory under the log's name is refused, and the refusal
        // names it.
        fs.put(Path::new("/out/held.log/kept"), b"k").unwrap();
        let Err(error) = BuildLog::create(Parent::test_owner(), &fs, Path::new("/out/held.log"))
        else {
            panic!("a directory is no log");
        };
        assert!(error.to_string().starts_with("/out/held.log: "), "{error}");
        assert_eq!(fs.read(Path::new("/out/held.log/kept")).unwrap(), b"k");
    }

    #[test]
    fn the_decisive_line_prefers_the_espflash_error_id() {
        let lines = [
            "   Compiling x",
            "Error: espflash::image_too_big",
            "  × Image size 4210448B exceeds partition size 4194304B",
            "",
        ]
        .map(String::from);
        assert_eq!(
            decisive_line(&lines).as_deref(),
            Some("Error: espflash::image_too_big")
        );
        let cargo = ["warning: x", "error: could not compile `y`", "  note"].map(String::from);
        assert_eq!(
            decisive_line(&cargo).as_deref(),
            Some("error: could not compile `y`")
        );
        assert_eq!(decisive_line(&["tail".into()]).as_deref(), Some("tail"));
        assert_eq!(decisive_line(&[]), None);
    }
}
