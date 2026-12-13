//! Every comparison's outcome in one table: its exit code and its counts
//! (access blocks, write blocks, time's partings), as rows a later run
//! reads back (`table.tsv`) and as the Markdown a job's summary shows,
//! each comparison whose outcome changed since a base run marked.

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
}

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
fn fields(ran: Ran) -> [String; 4] {
    match ran {
        Ran::Judged { code, counts } => [
            code.to_string(),
            counts.access_blocks.to_string(),
            counts.write_blocks.to_string(),
            counts.time_partings.to_string(),
        ],
        Ran::Failed => [
            "2".to_owned(),
            "-".to_owned(),
            "-".to_owned(),
            "-".to_owned(),
        ],
    }
}

/// The rows as `table.tsv` holds them: a line each, the comparison, its
/// exit code, its access blocks, its write blocks and its time's
/// partings, separated by tabs.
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
        ["2", "-", "-", "-"] => Ran::Failed,
        [code, access_blocks, write_blocks, time_partings] => Ran::Judged {
            code: code.parse().ok()?,
            counts: Counts {
                access_blocks: access_blocks.parse().ok()?,
                write_blocks: write_blocks.parse().ok()?,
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
    let labels = ["exit", "access blocks", "write blocks", "time partings"];
    let changed: Vec<String> = labels
        .iter()
        .zip(fields(before).iter().zip(fields(ran).iter()))
        .filter(|(_, (was, is))| was != is)
        .map(|(label, (was, is))| format!("{label} {was} → {is}"))
        .collect();
    format!("**{}**", changed.join(", "))
}

/// The rows as a Markdown table, each marked by what changed since `base`
/// where one is given.
pub fn markdown(rows: &[Row], base: Option<&Base>) -> String {
    let mut out = String::from(
        "| comparison | exit | access blocks | write blocks | time partings | since the base |\n\
         |---|---:|---:|---:|---:|---|\n",
    );
    for one in rows {
        let [code, access_blocks, write_blocks, time_partings] = fields(one.ran);
        let since = match base {
            None => "no base".to_owned(),
            Some(Base::Unreadable(_)) => "base unread".to_owned(),
            Some(Base::Rows(rows)) => change(rows.get(&one.name), one.ran),
        };
        out.push_str(&format!(
            "| {} | {code} | {access_blocks} | {write_blocks} | {time_partings} | {since} |\n",
            one.name
        ));
    }
    if let Some(Base::Rows(before)) = base {
        for name in before.keys() {
            if !rows.iter().any(|one| &one.name == name) {
                out.push_str(&format!("| {name} | | | | | **gone** |\n"));
            }
        }
    }
    if let Some(Base::Unreadable(why)) = base {
        out.push_str(&format!("\nThe base's rows could not be read: {why}.\n"));
    }
    out
}

#[cfg(test)]
mod tests;
