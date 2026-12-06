//! The heap's limit of a tool: the soft `RLIMIT_DATA` of the calling
//! process, lowered first in `main` ([`limit`]) and lifted again by the
//! stub before it starts a program ([`lift`]), so a build or a linker the
//! tool starts runs without it.
//!
//! At the limit an allocation fails, and Rust's allocation error handler
//! prints "memory allocation of N bytes failed" and aborts the process.
//!
//! SOURCE: getrlimit(2), `RLIMIT_DATA`: since Linux 4.7 the limit counts the
//! private writable mappings of the process (the heap, `mmap`'d anonymous
//! memory), and an unprivileged process may raise its soft limit up to its
//! hard limit. A child created by fork inherits both limits, and execve
//! keeps them.

use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};

/// The data limit of a tool that analyses binaries in its own process
/// (Blobray, the vendor and register checks, the image checks, a HIL
/// scenario that builds and checks its images): 4 GiB.
/// The heaviest measured peak is `copies` at 160 MB, against which the
/// limit leaves 25 times; the PHY library's `register-accesses` peaks at
/// 16 MB. No option changes it.
pub const TOOL_DATA_BYTES: u64 = 4 << 30;

/// Lower this process's soft `RLIMIT_DATA` to `bytes`, or keep it where it
/// is already lower; the hard limit is not changed, so the stub can lift
/// the soft limit again for a program it starts.
///
/// # Errors
///
/// The operating system's error of reading or setting the limit.
pub fn limit(bytes: u64) -> std::io::Result<()> {
    setrlimit(Resource::Data, lowered(getrlimit(Resource::Data), bytes))?;
    Ok(())
}

/// Lift this process's soft `RLIMIT_DATA` to its hard limit: the stub's
/// last step before it starts a program, which inherits it.
pub(crate) fn lift() -> std::io::Result<()> {
    setrlimit(Resource::Data, lifted(getrlimit(Resource::Data)))?;
    Ok(())
}

/// `current` with its soft limit at most `bytes`, never above the hard
/// limit; `None` is no limit.
fn lowered(current: Rlimit, bytes: u64) -> Rlimit {
    let soft = [current.current, current.maximum, Some(bytes)]
        .into_iter()
        .flatten()
        .min();
    Rlimit {
        current: soft,
        maximum: current.maximum,
    }
}

/// `current` with its soft limit at its hard limit.
fn lifted(current: Rlimit) -> Rlimit {
    Rlimit {
        current: current.maximum,
        maximum: current.maximum,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rlimit(current: Option<u64>, maximum: Option<u64>) -> Rlimit {
        Rlimit { current, maximum }
    }

    #[test]
    fn the_soft_limit_is_lowered_and_the_hard_one_is_kept() {
        let soft = lowered(rlimit(None, None), TOOL_DATA_BYTES);
        assert_eq!(soft.current, Some(TOOL_DATA_BYTES));
        assert_eq!(soft.maximum, None);
        let soft = lowered_of(Some(1 << 40), Some(1 << 41));
        assert_eq!(soft.current, Some(TOOL_DATA_BYTES));
        assert_eq!(soft.maximum, Some(1 << 41));
    }

    fn lowered_of(current: Option<u64>, maximum: Option<u64>) -> Rlimit {
        lowered(rlimit(current, maximum), TOOL_DATA_BYTES)
    }

    #[test]
    fn a_lower_soft_or_hard_limit_is_never_raised() {
        assert_eq!(lowered_of(Some(1 << 20), None).current, Some(1 << 20));
        let under_hard = lowered_of(None, Some(1 << 30));
        assert_eq!(under_hard.current, Some(1 << 30));
        assert_eq!(under_hard.maximum, Some(1 << 30));
    }

    #[test]
    fn a_child_gets_the_hard_limit_back() {
        let child = lifted(rlimit(Some(TOOL_DATA_BYTES), None));
        assert_eq!(child.current, None);
        assert_eq!(child.maximum, None);
        let child = lifted(rlimit(Some(TOOL_DATA_BYTES), Some(1 << 41)));
        assert_eq!(child.current, Some(1 << 41));
    }
}
