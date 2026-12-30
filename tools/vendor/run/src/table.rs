//! Every comparison's outcome in one table: its exit code and its counts
//! (access blocks, write blocks, state parts, time's partings); and every pair's in a
//! second: its exit code, its cases, how many part, and its stated
//! differences counted, so that the list of pairs and what each lets
//! through is seen. As rows a later run reads back (`table.tsv`, a pair's
//! row named `pair:<name>`) and as the Markdown a job's summary shows,
//! each row whose outcome changed since a base run marked.

use std::collections::BTreeMap;

use crate::report::Counts;

/// How a comparison ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ran {
    /// It ran: its exit code and its counts.
    Judged { code: u8, counts: Counts },
    /// The tool could not run it (its report says why): exit code 2, no
    /// counts.
    Failed,
    /// A pair ran: its exit code, its cases, how many part, and its stated
    /// differences.
    Paired {
        code: u8,
        cases: usize,
        parted: usize,
        differences: usize,
    },
}

/// The prefix of a pair's row's name.
pub const PAIR: &str = "pair:";

/// One comparison's row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Row {
    pub name: String,
    pub ran: Ran,
}

/// The rows a base run wrote, by comparison, or why they could not be
/// read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Base {
    Rows(BTreeMap<String, Ran>),
    Unreadable(String),
}

/// A row's fields: its exit code and its counts, `-` where it has none.
fn fields(ran: Ran) -> Vec<String> {
    match ran {
        Ran::Judged { code, counts } => vec![
            code.to_string(),
            counts.access_blocks.to_string(),
            counts.write_blocks.to_string(),
            counts.state_parts.to_string(),
            counts.time_partings.to_string(),
        ],
        Ran::Paired {
            code,
            cases,
            parted,
            differences,
        } => vec![
            code.to_string(),
            cases.to_string(),
            parted.to_string(),
            differences.to_string(),
        ],
        Ran::Failed => vec![
            "2".to_owned(),
            "-".to_owned(),
            "-".to_owned(),
            "-".to_owned(),
            "-".to_owned(),
        ],
    }
}

/// The rows as `table.tsv` holds them: a line each, the comparison, its
/// exit code, its access blocks, its write blocks, its state parts and its
/// time's partings (a pair: its exit code, cases, parted and stated
/// differences), separated by tabs.
pub fn rows(rows: &[Row]) -> String {
    rows.iter()
        .map(|row| format!("{}\t{}\n", row.name, fields(row.ran).join("\t")))
        .collect()
}

/// One line of `table.tsv` read back.
fn row(line: &str) -> Option<(String, Ran)> {
    let mut fields = line.split('\t');
    let name = fields.next()?.to_owned();
    let values: Vec<&str> = fields.collect();
    let ran = match values.as_slice() {
        ["2", "-", "-", "-", "-"] => Ran::Failed,
        [code, cases, parted, differences] if name.starts_with(PAIR) => Ran::Paired {
            code: code.parse().ok()?,
            cases: cases.parse().ok()?,
            parted: parted.parse().ok()?,
            differences: differences.parse().ok()?,
        },
        [
            code,
            access_blocks,
            write_blocks,
            state_parts,
            time_partings,
        ] => Ran::Judged {
            code: code.parse().ok()?,
            counts: Counts {
                access_blocks: access_blocks.parse().ok()?,
                write_blocks: write_blocks.parse().ok()?,
                state_parts: state_parts.parse().ok()?,
                time_partings: time_partings.parse().ok()?,
            },
        },
        _ => return None,
    };
    Some((name, ran))
}

impl Base {
    /// The base's rows read from the text of its `table.tsv`; a line that
    /// is no row makes it unreadable, naming the line.
    pub fn of(text: &str) -> Self {
        let mut rows = BTreeMap::new();
        for (number, line) in text.lines().enumerate() {
            match row(line) {
                Some((name, ran)) => {
                    rows.insert(name, ran);
                }
                None => {
                    return Self::Unreadable(format!(
                        "line {} is no row: {line:?}",
                        number.saturating_add(1)
                    ));
                }
            }
        }
        Self::Rows(rows)
    }
}

/// What changed in `ran` since `before`: empty where nothing did.
fn change(before: Option<&Ran>, ran: Ran) -> String {
    let Some(&before) = before else {
        return "new".to_owned();
    };
    if before == ran {
        return String::new();
    }
    let labels: &[&str] = match ran {
        Ran::Paired { .. } => &["exit", "cases", "parted", "stated differences"],
        Ran::Judged { .. } | Ran::Failed => &[
            "exit",
            "access blocks",
            "write blocks",
            "state parts",
            "time partings",
        ],
    };
    let changed: Vec<String> = labels
        .iter()
        .zip(fields(before).iter().zip(fields(ran).iter()))
        .filter(|(_, (was, is))| was != is)
        .map(|(label, (was, is))| format!("{label} {was} → {is}"))
        .collect();
    format!("**{}**", changed.join(", "))
}

/// One Markdown table of the `rows` whose names `pairs` selects (a
/// pair's or a comparison's), under `header`, each marked by what changed
/// since `base`.
fn table(out: &mut String, header: &str, rows: &[Row], base: Option<&Base>, pairs: bool) {
    let selected = |name: &str| name.starts_with(PAIR) == pairs;
    out.push_str(header);
    for one in rows.iter().filter(|one| selected(&one.name)) {
        let cells = fields(one.ran).join(" | ");
        let since = match base {
            None => "no base".to_owned(),
            Some(Base::Unreadable(_)) => "base unread".to_owned(),
            Some(Base::Rows(rows)) => change(rows.get(&one.name), one.ran),
        };
        out.push_str(&format!(
            "| {} | {cells} | {since} |\n",
            one.name.strip_prefix(PAIR).unwrap_or(&one.name)
        ));
    }
    if let Some(Base::Rows(before)) = base {
        for (name, was) in before.iter().filter(|(name, _)| selected(name)) {
            if !rows.iter().any(|one| &one.name == name) {
                out.push_str(&format!(
                    "| {} |{} **gone** |\n",
                    name.strip_prefix(PAIR).unwrap_or(name),
                    " |".repeat(fields(*was).len())
                ));
            }
        }
    }
}

/// The rows as two Markdown tables, the comparisons' and the pairs', each
/// row marked by what changed since `base` where one is given.
pub fn markdown(rows: &[Row], base: Option<&Base>) -> String {
    let mut out = String::new();
    table(
        &mut out,
        "| comparison | exit | access blocks | write blocks | state parts | time partings | since the base |\n\
         |---|---:|---:|---:|---:|---:|---|\n",
        rows,
        base,
        false,
    );
    let any_pair = rows.iter().any(|one| one.name.starts_with(PAIR))
        || matches!(base, Some(Base::Rows(before)) if before.keys().any(|name| name.starts_with(PAIR)));
    if any_pair {
        table(
            &mut out,
            "\n| pair | exit | cases | parted | stated differences | since the base |\n\
             |---|---:|---:|---:|---:|---|\n",
            rows,
            base,
            true,
        );
    }
    if let Some(Base::Unreadable(why)) = base {
        out.push_str(&format!("\nThe base's rows could not be read: {why}.\n"));
    }
    out
}

/// The pairs that begin from other words than zeros and ones, each by its name with the reason, as a Markdown table of
/// their own; nothing where there is none.
pub fn own_starts<'n>(pairs: impl Iterator<Item = (&'n str, &'static str)>) -> String {
    let rows: String = pairs
        .map(|(name, why)| format!("| {name} | {why} |\n"))
        .collect();
    if rows.is_empty() {
        return rows;
    }
    format!("\n| pair with a start of its own | why not zeros and ones |\n|---|---|\n{rows}")
}

#[cfg(test)]
mod tests;
