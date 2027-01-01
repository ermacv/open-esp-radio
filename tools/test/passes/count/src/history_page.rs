//! The page of the history: a line for each case, and what moved it.

use std::collections::BTreeMap;

use oer_build_image_report::attention::{Kind, Row, State};
use oer_build_image_report::page::{self, Cell, Column, Table, Value, escape};

use crate::history::{
    CREPT, Cost, DAY, Found, History, MOVED, Merge, Outcome, Point, crept, found,
};

/// So many days are drawn.
const DAYS: u64 = 90;
/// So many cases are named of one find.
const NAMED: usize = 3;

/// The day of `time`, in seconds of Unix, as `2027-01-01` in universal time.
///
/// SOURCE: the count of days of the proleptic Gregorian calendar by eras of 400 years, which ISO 8601 uses.
pub(crate) fn day(time: u64) -> String {
    let days = (time / DAY).saturating_add(719_468);
    let (era, of_era) = (days / 146_097, days % 146_097);
    let year = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    // A year of this count begins with March.
    let month = (5 * of_year + 2) / 153;
    let of_month = of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year + 400 * era + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{of_month:02}")
}

fn short(revision: &str) -> &str {
    revision.get(..9).unwrap_or(revision)
}

/// A merge as it is named: its revision and its subject.
fn named(merge: &Merge) -> String {
    format!("{} {}", short(&merge.revision), merge.subject)
}

fn percent(thousandths: i128) -> String {
    let sign = if thousandths < 0 { '-' } else { '+' };
    let of = thousandths.abs();
    format!("{sign}{}.{} %", of / 10, of % 10)
}

/// The command that sets `behind` beside `before`, with the tree of the calls of `case`.
fn command(before: &Merge, behind: &Merge, case: &str) -> String {
    format!(
        "git worktree add --detach target/against {} && git switch --detach {} && cargo passes --against target/against --case \"{case}\"",
        short(&before.revision),
        short(&behind.revision),
    )
}

/// What the last point is, and how many merges lie behind it. Nothing that failed is hidden: a history that no run adds to says
/// from when it is.
fn stands(history: &History, newest: Option<&Merge>) -> String {
    let Some(last) = history.counted().next_back() else {
        return "**No revision has been counted yet.**".to_owned();
    };
    let behind = newest.map_or(0, |newest| newest.number.saturating_sub(last.merge.number));
    let behind = match behind {
        0 => "the newest of main as this page was made".to_owned(),
        1 => "one merge before the newest as this page was made".to_owned(),
        behind => format!("{behind} merges before the newest as this page was made"),
    };
    format!(
        "The last point is of {}: {}, {behind}.",
        day(last.merge.time),
        named(&last.merge)
    )
}

/// A find as a row: who, or between whom, and by how much.
fn row(found: &Found<'_>) -> [Cell; 4] {
    let (before, behind) = (&found.before.merge, &found.behind.merge);
    let who = if found.is_one() {
        escape(&named(behind))
    } else {
        let merges = behind.number.saturating_sub(before.number);
        format!(
            "one of {merges} merges or several, behind {} up to {}",
            escape(&named(before)),
            escape(&named(behind))
        )
    };
    let more = found.moved.len().saturating_sub(NAMED);
    let mut cases: Vec<_> = found
        .moved
        .iter()
        .take(NAMED)
        .map(|moved| {
            format!(
                "{}: {} to {}, {}",
                escape(moved.case),
                moved.from,
                moved.to,
                percent(moved.thousandths())
            )
        })
        .collect();
    if more != 0 {
        cases.push(format!("and {more} more"));
    }
    let case = found.moved.first().map_or("", |moved| moved.case);
    // A point of a way is asked for by its way.
    let case = case.split(": ").next().unwrap_or(case);
    let dearer = found
        .moved
        .first()
        .is_some_and(|moved| moved.to > moved.from);
    [
        Cell::of(day(behind.time)),
        Cell::of(who).state(if dearer { "warn" } else { "good" }),
        Cell::of(cases.join("<br>")),
        Cell::of(format!(
            "<code>{}</code>",
            escape(&command(before, behind, case))
        )),
    ]
}

/// The line of `case` over the points since `since`, and its last cost beside its first there.
fn line(
    history: &History,
    found: &[Found<'_>],
    case: &str,
    (since, until): (u64, u64),
) -> Option<(String, Cost, Cost)> {
    let with = |point: &Point| point.cases()?.get(case).cloned();
    let points = history.counted().filter(|point| point.merge.time >= since);
    let points: Vec<_> = points
        .filter_map(|point| Some((point, with(point)?)))
        .collect();
    let mut counting = None;
    let values: Vec<_> = points
        .iter()
        .map(|(point, cost)| {
            let merge = &point.merge;
            let moved = found
                .iter()
                .find(|found| found.behind.merge.number == merge.number)
                .and_then(|found| found.moved.iter().find(|moved| moved.case == case));
            let before = counting.replace(cost.counting);
            Value {
                at: merge.time,
                value: cost.instructions,
                title: format!(
                    "{} {}: {}",
                    day(merge.time),
                    named(merge),
                    cost.instructions
                ),
                class: match moved {
                    Some(moved) if moved.to > moved.from => "bad",
                    Some(_) => "good",
                    None => "",
                },
                anew: before.is_some_and(|before| before != cost.counting),
            }
        })
        .collect();
    let (_, last) = points.last()?;
    let first = points
        .iter()
        .find(|(_, cost)| cost.counting == last.counting)?;
    Some((
        page::line(&values, (since, until)),
        first.1.clone(),
        last.clone(),
    ))
}

/// The page, as `newest` is the newest merge of `main`.
pub(crate) fn page(history: &History, newest: Option<&Merge>) -> String {
    let found = found(history);
    let crept = crept(history);
    let mut body = String::new();
    let rows = crept.iter().map(|(moved, since)| {
        let says = format!(
            "{}: {} since {}, and no one merge has a hundredth of it",
            moved.case,
            percent(moved.thousandths()),
            day(since.merge.time)
        );
        Row::new(State::Warn, says, "")
    });
    let missing: Vec<_> = history
        .points()
        .filter_map(|point| match &point.outcome {
            Outcome::Counted { .. } => None,
            Outcome::Missing(why) => Some((&point.merge, why)),
        })
        .collect();
    let kinds = [Kind {
        title: "What creeps",
        none: "No case is dearer than thirty days before by 3 % without a merge to its name.",
        rows: rows.collect(),
    }];
    body.push_str(&page::calls(&kinds));
    body.push_str(&format!("<p>{}</p>", said(&stands(history, newest))));

    body.push_str("<h2>What moved</h2>");
    body.push_str(&format!(
        "<p>A case that costs otherwise by {} % or more behind a merge, by the frame. Once a day the newest of main is counted, and where a \
         case moved, the merges between are halved until the one is found. <b>Two merges that undo each other between two \
         days are not seen</b>, and neither is one that moves a case by less.</p>",
        MOVED / 10
    ));
    if found.is_empty() {
        body.push_str("<p>Nothing.</p>");
    } else {
        let mut table = Table::new([
            ("day", Column::Number),
            ("the merge", Column::Name),
            ("what it moved", Column::Name),
            ("the two beside each other", Column::Name),
        ]);
        for found in &found {
            table.row(row(found));
        }
        body.push_str(&table.html());
    }

    let until = history
        .points()
        .next_back()
        .map_or(0, |point| point.merge.time);
    let first = history.points().next().map_or(0, |point| point.merge.time);
    let since = until.saturating_sub(DAYS * DAY).max(first);
    let mut programs: BTreeMap<String, Vec<(String, [Cell; 4])>> = BTreeMap::new();
    let last = history.counted().next_back();
    for (case, cost) in last.and_then(Point::cases).into_iter().flatten() {
        let Some((line, from, to)) = line(history, &found, case, (since, until)) else {
            continue;
        };
        let more = i128::from(to.instructions).saturating_sub(i128::from(from.instructions));
        let part = more
            .saturating_mul(1_000)
            .checked_div(i128::from(from.instructions));
        let change = match (more, part) {
            (0, _) | (_, None) => String::new(),
            (_, Some(part)) => percent(part),
        };
        let cells = [
            Cell::of(escape(case)),
            Cell::of(line),
            Cell::of(to.instructions.to_string()),
            Cell::of(change).state(match more {
                0 => "",
                1.. => "warn",
                _ => "good",
            }),
        ];
        programs
            .entry(cost.program.clone())
            .or_default()
            .push((case.clone(), cells));
    }
    body.push_str(&format!(
        "<h2>The cases</h2><p>Instructions a frame of each, from {} to {}; a mark's words are over it. A large mark is a merge, or some, that \
         moved the case. Where a line begins anew the case is counted in another way from there on.</p>",
        day(since),
        day(until)
    ));
    for (program, cases) in programs {
        let (grows, alone): (Vec<_>, Vec<_>) =
            cases.into_iter().partition(|(case, _)| case.contains(": "));
        let table = |cases: Vec<(String, [Cell; 4])>| {
            let mut table = Table::new([
                ("case", Column::Name),
                ("line", Column::Name),
                ("now", Column::Number),
                ("change", Column::Number),
            ]);
            for (_, cells) in cases {
                table.row(cells);
            }
            table.html()
        };
        body.push_str(&format!("<h3>{}</h3>{}", escape(&program), table(alone)));
        if !grows.is_empty() {
            body.push_str(&format!(
                "<details><summary>the points of its ways that grow</summary>{}</details>",
                table(grows)
            ));
        }
    }

    body.push_str("<h2>Revisions without a count</h2>");
    if missing.is_empty() {
        body.push_str("<p>None of those that were asked for.</p>");
    } else {
        let mut table = Table::new([
            ("day", Column::Number),
            ("revision", Column::Name),
            ("why", Column::Name),
        ]);
        for (merge, why) in missing.into_iter().rev() {
            table.row([
                Cell::of(day(merge.time)),
                Cell::of(escape(&named(merge))),
                Cell::of(escape(why)),
            ]);
        }
        body.push_str(&table.html());
    }
    let (_, days) = CREPT;
    page::document(
        "What the cases cost by the day",
        "What the cases of the passes cost by the day",
        &escape(&format!(
            "{} points; what creeps is of {days} days, the lines of {DAYS}",
            history.counted().count()
        )),
        &body,
    )
}

/// `text` as HTML, what stands between two double stars in bold.
fn said(text: &str) -> String {
    let mut out = String::new();
    for (at, part) in text.split("**").enumerate() {
        let part = escape(part);
        out.push_str(&if at % 2 == 1 {
            format!("<b>{part}</b>")
        } else {
            part
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::tests::{merge, missing, point};

    #[test]
    fn a_time_has_its_day() {
        for (time, says) in [
            (0, "1970-01-01"),
            (951_782_400, "2000-02-29"),
            (1_798_761_599, "2026-12-31"),
            (1_798_761_600, "2027-01-01"),
            (1_835_395_200, "2028-02-29"),
        ] {
            assert_eq!(day(time), says);
        }
    }

    /// A merge that moved a case is named with the command for the two, one that could not be counted with why, and the page says
    /// how old its last point is.
    #[test]
    fn the_page_names_the_merge_the_gap_and_its_own_age() {
        let mut history = History::default();
        history.add(point(4, 1, &[("sent 1", 100), ("way: 2 clients", 5)]));
        history.add(point(5, 1, &[("sent 1", 150), ("way: 2 clients", 5)]));
        history.add(missing(6, "it <does> not build"));
        let page = page(&history, Some(&merge(9)));
        for part in [
            "sent 1: 100 to 150, +50.0 %",
            "000000005 feat: the merge 5 (#5)",
            "git worktree add --detach target/against 000000004 &amp;&amp; git switch --detach 000000005 &amp;&amp; cargo passes \
             --against target/against --case &quot;sent 1&quot;",
            "it &lt;does&gt; not build",
            "4 merges before the newest as this page was made",
            "Two merges that undo each other between two days are not seen",
            "<summary>the points of its ways that grow</summary>",
        ] {
            assert!(page.contains(part), "{part}\n{page}");
        }
        assert!(!page.contains("<script"));
        let none = super::page(&History::default(), None);
        assert!(
            none.contains("<b>No revision has been counted yet.</b>"),
            "{none}"
        );
    }
}
