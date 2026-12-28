//! Why a port did not open, in words that say what to do.

use std::{io, os::unix::fs::MetadataExt as _, path::Path};

/// What the computer says about a port that did not open.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Found {
    /// A process that has it open, as far as this user may see: its number and its name.
    held_by: Option<(u32, String)>,
    /// The group that the port belongs to.
    group: Option<String>,
}

/// `error`, by which `port` did not open, with who holds it or who may open it.
pub(crate) fn why(port: &Path, error: &io::Error) -> String {
    let found = Found {
        held_by: holder(port),
        group: group(port),
    };
    told(port, error, &found)
}

fn told(port: &Path, error: &io::Error, found: &Found) -> String {
    let name = port.display();
    if let Some((process, program)) = &found.held_by {
        return format!("{name} is open in `{program}` (process {process}); end it first");
    }
    if error.kind() == io::ErrorKind::PermissionDenied {
        let group = found.group.as_deref().unwrap_or("its group");
        return format!(
            "this user may not open {name}, which belongs to the group `{group}`: `sudo usermod -aG {group} \
             $USER`, then log in again"
        );
    }
    format!("{name} did not open: {error}; if another program has it, this user may not see which")
}

/// The process that has `port` open. Those of other users are not seen.
fn holder(port: &Path) -> Option<(u32, String)> {
    let port = std::fs::canonicalize(port).ok()?;
    let own = std::process::id();
    for process in std::fs::read_dir("/proc").ok()?.flatten() {
        let Some(number) = process
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
        else {
            continue;
        };
        let Ok(open) = std::fs::read_dir(process.path().join("fd")) else {
            continue;
        };
        let has = open
            .flatten()
            .any(|file| std::fs::read_link(file.path()).is_ok_and(|file| file == port));
        if has && number != own {
            let name = std::fs::read_to_string(process.path().join("comm")).unwrap_or_default();
            return Some((number, name.trim().to_owned()));
        }
    }
    None
}

/// The name of the group of `port`, or its number.
fn group(port: &Path) -> Option<String> {
    let number = std::fs::metadata(port).ok()?.gid();
    let groups = std::fs::read_to_string("/etc/group").unwrap_or_default();
    Some(group_named(&groups, number).unwrap_or_else(|| number.to_string()))
}

/// The group `number` in the text of `/etc/group`: `name:password:number:members`.
fn group_named(groups: &str, number: u32) -> Option<String> {
    groups.lines().find_map(|line| {
        let mut fields = line.split(':');
        let (name, its) = (fields.next()?, fields.nth(1)?);
        (its.parse() == Ok(number)).then(|| name.to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told_of(kind: io::ErrorKind, found: &Found) -> String {
        told(Path::new("/dev/ttyACM0"), &kind.into(), found)
    }

    #[test]
    fn a_taken_port_names_its_program_and_a_forbidden_one_its_group() {
        let held = Found {
            held_by: Some((12, "minicom".to_owned())),
            group: Some("uucp".to_owned()),
        };
        for kind in [io::ErrorKind::Other, io::ErrorKind::PermissionDenied] {
            assert!(told_of(kind, &held).contains("`minicom` (process 12)"));
        }
        let forbidden = Found {
            held_by: None,
            ..held
        };
        let told = told_of(io::ErrorKind::PermissionDenied, &forbidden);
        assert!(told.contains("usermod -aG uucp"), "{told}");
        assert!(!told_of(io::ErrorKind::Other, &forbidden).contains("usermod"));
    }

    #[test]
    fn a_group_is_found_by_its_number() {
        let groups = "root:x:0:\nuucp:x:986:me,you\nbroken\ndialout:x:20:";
        assert_eq!(group_named(groups, 986).as_deref(), Some("uucp"));
        assert_eq!(group_named(groups, 20).as_deref(), Some("dialout"));
        assert_eq!(group_named(groups, 5), None);
    }
}
