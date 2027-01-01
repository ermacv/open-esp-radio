//! What a case is called now that had another name: the history and another revision are read by it, so the line of a case goes on.
//!
//! The names lie in a file beside the words (`tools/test/passes/renamed.toml`): a case by its whole name, and a way that grows by
//! its own with the names of its axes, for all its points at once.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde::Deserialize;

use crate::count::Case;

/// The names that were, each with the one that is.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct Renamed {
    cases: BTreeMap<String, String>,
    ways: BTreeMap<String, String>,
    /// What the axes of those ways count, one and several.
    axes: BTreeMap<String, String>,
}

/// It is written here and read at once, so one that does not read is as if it had no names, which a test refuses.
static RENAMED: LazyLock<Renamed> =
    LazyLock::new(|| toml::from_str(include_str!("../../renamed.toml")).unwrap_or_default());

impl Renamed {
    /// What the case `name` is called now.
    fn now(&self, name: &str) -> String {
        if let Some(is) = self.cases.get(name) {
            return is.clone();
        }
        let of_a_way = name.split_once(": ");
        let Some((way, at)) = of_a_way.and_then(|(way, at)| Some((self.ways.get(way)?, at))) else {
            return name.to_owned();
        };
        let words = at.split(' ').map(|word| {
            let (bare, comma) = word
                .strip_suffix(',')
                .map_or((word, ""), |bare| (bare, ","));
            let is = self.axes.get(bare).map_or(bare, String::as_str);
            format!("{is}{comma}")
        });
        format!("{way}: {}", words.collect::<Vec<_>>().join(" "))
    }
}

/// What the case `name` is called now.
pub(crate) fn now(name: &str) -> String {
    RENAMED.now(name)
}

/// `cases` of another revision, by the names that they have now.
pub(crate) fn cases(cases: &mut [Case]) {
    for case in cases {
        case.name = now(&case.name);
        let Some(point) = &mut case.point else {
            continue;
        };
        if let Some(way) = RENAMED.ways.get(&point.way) {
            point.way.clone_from(way);
            for (axis, _) in &mut point.at {
                if let Some(is) = RENAMED.axes.get(axis) {
                    axis.clone_from(is);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The file of the tree reads, and no name that is gives way to another again.
    #[test]
    fn the_names_of_the_tree_are_read_and_end() {
        let renamed: Renamed = toml::from_str(include_str!("../../renamed.toml")).unwrap();
        assert!(!renamed.cases.is_empty() && !renamed.ways.is_empty());
        for is in renamed.cases.values() {
            assert_eq!(&renamed.now(is), is);
        }
        for is in renamed.ways.values() {
            assert!(!renamed.ways.contains_key(is), "{is}");
        }
    }

    #[test]
    fn a_case_is_found_by_its_name_or_by_its_way() {
        let renamed: Renamed = toml::from_str(
            "[cases]\n\"station sent 32\" = \"station, sent: 32 datagrams\"\n[ways]\n\"station sent\" = \"station, sent\"\n[axes]\nframe = \"datagram\"\nframes = \"datagrams\"\n",
        )
        .unwrap();
        for (was, is) in [
            ("station sent 32", "station, sent: 32 datagrams"),
            ("station sent: 1 frame", "station, sent: 1 datagram"),
            (
                "station sent: 2 clients, 4 frames",
                "station, sent: 2 clients, 4 datagrams",
            ),
            ("port sent: 4 frames", "port sent: 4 frames"),
            ("port sent 4", "port sent 4"),
        ] {
            assert_eq!(renamed.now(was), is);
        }
    }
}
