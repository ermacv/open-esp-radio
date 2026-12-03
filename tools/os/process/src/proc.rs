//! Linux process identities: `/proc` start time distinguishes recycled
//! PIDs.

/// The fields of `/proc/<pid>/stat` after the command name (field 2), which
/// is enclosed in parentheses and may itself contain spaces or parentheses.
/// The first returned field is field 3 (state).
fn stat_fields(pid: u32) -> Option<Vec<String>> {
    fields_after_command(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

fn fields_after_command(stat: &str) -> Option<Vec<String>> {
    let (_, fields) = stat.rsplit_once(')')?;
    Some(fields.split_whitespace().map(str::to_owned).collect())
}

/// Field `number` (1-based, as `proc(5)` numbers them, from 3) of a stat line.
fn field(fields: &[String], number: usize) -> Option<u64> {
    fields.get(number.checked_sub(3)?)?.parse().ok()
}

/// When the live process `pid` started, in clock ticks since boot (field 22).
pub fn start_ticks(pid: u32) -> Option<u64> {
    field(&stat_fields(pid)?, 22)
}

/// Whether a stat line's process runs in process group `group`: it is in
/// the group (field 5) and has not exited (state, field 3, is neither a
/// zombie nor dead).
fn runs_in_group(fields: &[String], group: u64) -> bool {
    let running = fields
        .first()
        .is_some_and(|state| state != "Z" && state != "X");
    running && field(fields, 5) == Some(group)
}

/// Whether a process other than `leader` runs in `leader`'s process group.
/// A process that left between the listing and its read is not one.
pub(crate) fn group_has_others(leader: u32) -> std::io::Result<bool> {
    for entry in std::fs::read_dir("/proc")? {
        let Some(pid) = entry?
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        if pid != leader
            && stat_fields(pid).is_some_and(|fields| runs_in_group(&fields, u64::from(leader)))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether process `pid` runs: it exists and has not exited.
#[cfg(test)]
pub(crate) fn runs(pid: u32) -> bool {
    stat_fields(pid).is_some_and(|fields| {
        fields
            .first()
            .is_some_and(|state| state != "Z" && state != "X")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_skip_command_names_with_spaces_and_parentheses() {
        let stat = "42 (a (b) c) S 7 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 777 19";
        let fields = fields_after_command(stat).unwrap();
        assert_eq!(field(&fields, 4), Some(7));
        assert_eq!(field(&fields, 22), Some(777));
        assert_eq!(
            field(&fields_after_command("42 (x) S 1").unwrap(), 22),
            None
        );
    }

    #[test]
    fn a_member_runs_in_its_group_until_it_exits() {
        let member = fields_after_command("43 (m) S 42 42 42 0").unwrap();
        assert!(runs_in_group(&member, 42));
        assert!(!runs_in_group(&member, 7), "another group");
        let zombie = fields_after_command("43 (m) Z 42 42 42 0").unwrap();
        assert!(!runs_in_group(&zombie, 42));
        let dead = fields_after_command("43 (m) X 42 42 42 0").unwrap();
        assert!(!runs_in_group(&dead, 42));
    }
}
