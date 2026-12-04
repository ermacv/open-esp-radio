//! The one way repository tools run Git: `git -C <directory> <arguments>`,
//! supervised as an owned process, with Git's own error output in the error.

use std::{ffi::OsStr, path::Path};

use oer_tools_os_process::{Parent, Program, Result};

/// `git -C directory`, for a caller that adds its arguments, environment or
/// standard input itself and runs it through this crate.
pub fn command(directory: &Path) -> Program {
    let mut command = Program::new("git");
    command.arg("-C").arg(directory);
    command
}

/// Standard output of `git -C directory arguments…`; a failure carries Git's
/// standard error.
pub fn output<I, S>(parent: Parent, directory: &Path, arguments: I) -> Result<Vec<u8>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut command = command(directory);
    command.args(arguments);
    oer_tools_os_process::capture(parent, &mut command)
        .map(|output| output.stdout)
        .map_err(|error| format!("git -C {}: {error}", directory.display()).into())
}

/// [`output`] as UTF-8 text without surrounding white space.
pub fn text<I, S>(parent: Parent, directory: &Path, arguments: I) -> Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    Ok(String::from_utf8(output(parent, directory, arguments)?)?
        .trim()
        .to_owned())
}

/// The non-empty lines of [`output`].
pub fn lines<I, S>(parent: Parent, directory: &Path, arguments: I) -> Result<Vec<String>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    Ok(String::from_utf8(output(parent, directory, arguments)?)?
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect())
}

/// Run `git -C directory arguments…` with its output on the terminal,
/// failing unless it succeeds.
pub fn run<I, S>(parent: Parent, directory: &Path, arguments: I) -> Result<()>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut command = command(directory);
    command.args(arguments);
    oer_tools_os_process::run(parent, &mut command)
}

/// The commit `revision` names in the repository at `directory`.
pub fn commit(parent: Parent, directory: &Path, revision: &str) -> Result<String> {
    text(
        parent,
        directory,
        [
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{revision}^{{commit}}"),
        ],
    )
    .map_err(|_| format!("{revision} names no commit").into())
}

/// A detached worktree of a repository at one revision: the one way the
/// tools check another revision out beside a checkout (image comparisons,
/// A/B arms, bisection steps).
#[derive(Debug)]
pub struct Worktree {
    /// The parent of the Git processes that move and remove it.
    parent: Parent,
    repository: std::path::PathBuf,
    path: std::path::PathBuf,
}

impl Worktree {
    /// Check `revision` of the repository at `repository` out, detached, at
    /// `path`: in the worktree already there, discarding its changes and
    /// untracked files, or in a new one.
    pub fn detached(
        parent: Parent,
        repository: &Path,
        path: &Path,
        revision: &str,
    ) -> Result<Self> {
        let worktree = Self {
            parent,
            repository: repository.to_owned(),
            path: path.to_owned(),
        };
        worktree.checkout(revision)?;
        Ok(worktree)
    }

    /// Move the worktree to `revision`, discarding its changes and untracked
    /// files.
    pub fn checkout(&self, revision: &str) -> Result<()> {
        if self.path.join(".git").exists() {
            run(
                self.parent,
                &self.path,
                ["checkout", "--quiet", "--detach", "--force", revision],
            )?;
            run(self.parent, &self.path, ["clean", "-fdq"])
        } else {
            // A worktree whose directory is gone stays registered until
            // pruned, and its path cannot be added again before.
            run(self.parent, &self.repository, ["worktree", "prune"])?;
            let mut add = command(&self.repository);
            add.args(["worktree", "add", "--detach", "--force"])
                .arg(&self.path)
                .arg(revision);
            oer_tools_os_process::run(self.parent, &mut add)
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Remove the worktree and its directory.
    pub fn remove(self) -> Result<()> {
        let mut remove = command(&self.repository);
        remove
            .args(["worktree", "remove", "--force"])
            .arg(&self.path);
        oer_tools_os_process::run(self.parent, &mut remove)
    }
}
