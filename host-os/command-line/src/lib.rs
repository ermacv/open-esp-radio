//! The machine-readable command tree of a command line, which every
//! repository tool prints for `__command-tree`: the commands and flags that
//! exist. [`command_tree`] walks a clap parser. And a time as a person types one ([`duration`]).

#![forbid(unsafe_code)]

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// One command of a tree: its path from the root, its subcommands and the
/// long flags it accepts.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CommandNode {
    pub path: Vec<String>,
    pub subcommands: Vec<String>,
    pub flags: Vec<String>,
    /// The command passes its trailing arguments, flags included, to another
    /// program, so they are not its own.
    #[serde(default)]
    pub forwards: bool,
}

/// The only argument with which a tool prints its command tree instead of
/// running.
pub const REQUEST: &str = "__command-tree";

/// Whether this process was started with [`REQUEST`] alone.
pub fn requested() -> bool {
    let mut arguments = std::env::args_os().skip(1);
    arguments.next().is_some_and(|argument| argument == REQUEST) && arguments.next().is_none()
}

/// The tree as the JSON array the documentation check reads.
///
/// # Errors
///
/// The serializer's own refusal.
pub fn json(nodes: &[CommandNode]) -> serde_json::Result<String> {
    serde_json::to_string_pretty(nodes)
}

/// Every command of `command` below `prefix`, depth first. Hidden commands
/// and arguments are left out.
pub fn command_tree(command: &clap::Command, prefix: &[String]) -> Vec<CommandNode> {
    let mut nodes = Vec::new();
    walk(command, prefix.to_vec(), &mut nodes);
    nodes
}

fn walk(command: &clap::Command, path: Vec<String>, nodes: &mut Vec<CommandNode>) {
    let visible = command
        .get_subcommands()
        .filter(|subcommand| !subcommand.is_hide_set())
        .collect::<Vec<_>>();
    nodes.push(CommandNode {
        path: path.clone(),
        subcommands: visible
            .iter()
            .map(|subcommand| subcommand.get_name().to_owned())
            .collect(),
        flags: command
            .get_arguments()
            .filter(|argument| !argument.is_hide_set())
            .flat_map(|argument| {
                argument
                    .get_long()
                    .into_iter()
                    .chain(argument.get_visible_aliases().unwrap_or_default())
                    .map(|long| format!("--{long}"))
            })
            .collect(),
        forwards: command.get_positionals().any(|argument| {
            argument.is_trailing_var_arg_set() && argument.is_allow_hyphen_values_set()
        }),
    });
    for subcommand in visible {
        let mut child = path.clone();
        child.push(subcommand.get_name().to_owned());
        walk(subcommand, child, nodes);
    }
}

/// The units of a duration as a person writes one, the longest first.
const UNITS: [(char, u64); 4] = [('d', 86_400), ('h', 3600), ('m', 60), ('s', 1)];

/// The duration a person wrote, each number with its unit: `90s`, `15m`,
/// `1h30m`, `7d`. A number without one is refused: it would be minutes to
/// one reader and seconds to another.
///
/// # Errors
/// It is no such text, or no time, or more than 64 bits of seconds hold.
pub fn duration(text: &str) -> Result<Duration, String> {
    let refused = || format!("`{text}` is no duration; write e.g. 90s, 15m, 1h30m or 7d");
    let mut total = 0_u64;
    let mut rest = text.trim();
    while !rest.is_empty() {
        let digits = rest
            .find(|character: char| !character.is_ascii_digit())
            .ok_or_else(refused)?;
        let (number, tail) = rest.split_at_checked(digits).ok_or_else(refused)?;
        let mut tail = tail.chars();
        let unit = tail.next().ok_or_else(refused)?;
        let (_, seconds) = UNITS
            .into_iter()
            .find(|(known, _)| *known == unit)
            .ok_or_else(refused)?;
        total = number
            .parse::<u64>()
            .ok()
            .and_then(|number| number.checked_mul(seconds))
            .and_then(|span| total.checked_add(span))
            .ok_or_else(refused)?;
        rest = tail.as_str();
    }
    if total == 0 {
        return Err(refused());
    }
    Ok(Duration::from_secs(total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tree_names_every_visible_command_and_long_flag() {
        let command = clap::Command::new("root")
            .arg(
                clap::Arg::new("json")
                    .long("json")
                    .visible_alias("machine")
                    .action(clap::ArgAction::SetTrue),
            )
            .subcommand(
                clap::Command::new("list")
                    .arg(clap::Arg::new("since").long("since"))
                    .arg(clap::Arg::new("secret").long("secret").hide(true)),
            )
            .subcommand(clap::Command::new("__hidden").hide(true))
            .subcommand(
                clap::Command::new("forward").arg(
                    clap::Arg::new("args")
                        .num_args(0..)
                        .trailing_var_arg(true)
                        .allow_hyphen_values(true),
                ),
            );
        let tree = command_tree(&command, &[String::from("hil")]);
        assert_eq!(tree.len(), 3);
        assert_eq!(tree[0].path, ["hil"]);
        assert_eq!(tree[0].subcommands, ["list", "forward"]);
        assert!(tree[0].flags.contains(&String::from("--json")));
        assert!(tree[0].flags.contains(&String::from("--machine")));
        assert_eq!(tree[1].path, ["hil", "list"]);
        assert_eq!(tree[1].flags, ["--since"]);
        assert!(!tree[1].forwards);
        assert!(tree[2].forwards);
    }

    #[test]
    fn a_duration_is_read_with_its_units_and_never_without() {
        for (text, seconds) in [
            ("90s", 90),
            ("15m", 900),
            ("1h30m", 5400),
            (" 7d ", 604_800),
        ] {
            assert_eq!(super::duration(text), Ok(Duration::from_secs(seconds)));
        }
        for text in [
            "",
            "20",
            "m",
            "10x",
            "0s",
            "5m3",
            "-5s",
            "18446744073709551615m",
            "99999999999999999999s",
            "18446744073709551615s1s",
            "5\u{447}",
        ] {
            assert!(super::duration(text).is_err(), "{text}");
        }
    }
}
