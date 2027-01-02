//! What calls for attention, which a page begins with.

use super::copies::from_package;
use super::{escape, hint, named};
use crate::attention::{Kind, Row, State};

/// So many rows of a kind are in sight, the others folded.
const IN_SIGHT: usize = 4;

fn item(row: &Row) -> String {
    let state = match row.state {
        State::Bad => " class=\"bad\"",
        State::Warn => " class=\"warn\"",
        State::Told => "",
    };
    let function = row.function.as_deref().map(|name| named(name, 64));
    let line = row
        .source
        .first()
        .map(|first| hint(from_package(first), &row.source.join(" <- ")));
    let place: Vec<_> = function.into_iter().chain(line).collect();
    let place = if place.is_empty() {
        String::new()
    } else {
        format!("<small>{}</small>", place.join(" · "))
    };
    format!(
        "<li{state}><a href=\"#{}\">{}</a>{place}</li>",
        escape(&row.section),
        escape(&row.says)
    )
}

fn list(rows: &[Row]) -> String {
    format!(
        "<ul class=\"calls\">{}</ul>",
        rows.iter().map(item).collect::<String>()
    )
}

/// The rows of `kinds`, each kind's first in sight; of one without a row, that it has none.
pub fn calls(kinds: &[Kind]) -> String {
    let mut out = String::from("<h2>What calls for attention</h2>");
    for kind in kinds {
        out.push_str(&format!("<h3>{}</h3>", escape(kind.title)));
        let (first, rest) = kind.rows.split_at(kind.rows.len().min(IN_SIGHT));
        if first.is_empty() {
            out.push_str(&format!("<div class=\"meta\">{}</div>", escape(kind.none)));
            continue;
        }
        out.push_str(&list(first));
        if !rest.is_empty() {
            out.push_str(&format!(
                "<details><summary>{} more</summary>{}</details>",
                rest.len(),
                list(rest)
            ));
        }
    }
    out
}
