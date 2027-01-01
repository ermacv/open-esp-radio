//! What the report says, apart from its dress: paragraphs, tables and parts that fold. It is written
//! as Markdown, which a run of CI shows, and as a page beside those of the images.

use oer_build_image_report::page::{self, Cell, escape};

/// What a column holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Column {
    Text,
    Number,
    /// How much more or less a number is than before.
    Difference,
}

/// A table: its heads, and rows of as many cells.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Table {
    pub(crate) heads: Vec<(String, Column)>,
    pub(crate) rows: Vec<Vec<String>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Block {
    /// A paragraph; code stands between backquotes, in a cell too.
    Says(String),
    Table(Table),
    /// Branches of a tree, beside the value of a bar that goes from end to end.
    Tree(Vec<page::Branch>, u64),
    /// Blocks behind their title.
    Folds(String, Vec<Self>),
}

/// `cells` as a row of Markdown.
fn row(cells: impl IntoIterator<Item = String>) -> String {
    let mut text = String::from("|");
    for cell in cells {
        match cell.as_str() {
            "" => text.push(' '),
            cell => text.push_str(&format!(" {cell} ")),
        }
        text.push('|');
    }
    text.push('\n');
    text
}

/// `blocks` as Markdown.
pub(crate) fn markdown(blocks: &[Block]) -> String {
    let written = blocks.iter().map(|block| match block {
        Block::Says(text) => format!("{text}\n"),
        Block::Table(table) => {
            let mut text = row(table.heads.iter().map(|(head, _)| head.clone()));
            text.push('|');
            for (_, column) in &table.heads {
                text.push_str(match column {
                    Column::Text => "---|",
                    Column::Number | Column::Difference => "---:|",
                });
            }
            text.push('\n');
            for cells in &table.rows {
                text.push_str(&row(cells.iter().cloned()));
            }
            text
        }
        Block::Tree(branches, _) => {
            let mut text = String::new();
            listed(&mut text, branches, 0);
            text
        }
        Block::Folds(title, blocks) => format!(
            "<details><summary>{title}</summary>\n\n{}\n</details>\n",
            markdown(blocks)
        ),
    });
    written.collect::<Vec<_>>().join("\n")
}

/// `branches` as a list in `text`, so deep in it.
fn listed(text: &mut String, branches: &[page::Branch], deep: usize) {
    for branch in branches {
        let own = match branch.own {
            own if own == branch.whole => String::new(),
            own => format!(", {own} of its own"),
        };
        let before = match branch.before {
            Some(before) if before != branch.whole => format!(" (before {before})"),
            _ => String::new(),
        };
        let says = match branch.says.as_str() {
            "" => String::new(),
            says => format!(", {says}"),
        };
        text.push_str(&format!(
            "{}- {} `{}`{own}{says}{before}\n",
            "  ".repeat(deep),
            branch.whole,
            branch.full
        ));
        listed(text, &branch.under, deep.saturating_add(1));
    }
}

/// `text` as HTML, what stands between backquotes as code.
fn inline(text: &str) -> String {
    let mut out = String::new();
    for (at, part) in text.split('`').enumerate() {
        if at % 2 == 1 {
            out.push_str(&format!("<code>{}</code>", escape(part)));
        } else {
            out.push_str(&escape(part));
        }
    }
    out
}

/// The place of the page that a part of `title` folds at.
pub(crate) fn anchor(title: &str) -> String {
    title
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// `blocks` as HTML, for the body of a page.
pub(crate) fn html(blocks: &[Block]) -> String {
    let mut out = String::new();
    for block in blocks {
        match block {
            Block::Says(text) => out.push_str(&format!("<p>{}</p>", inline(text))),
            Block::Tree(branches, most) => {
                out.push_str(&page::tree(branches, *most, "instructions a frame"));
            }
            Block::Folds(title, blocks) => out.push_str(&format!(
                "<details id=\"{}\"><summary>{}</summary>{}</details>",
                anchor(title),
                inline(title),
                html(blocks)
            )),
            Block::Table(table) => {
                let mut dressed = page::Table::new(table.heads.iter().map(|(head, column)| {
                    let column = match column {
                        Column::Text => page::Column::Name,
                        Column::Number | Column::Difference => page::Column::Number,
                    };
                    // A narrow screen has no head above the cell to tell it by.
                    let head = if head.is_empty() { "change" } else { head };
                    (head, column)
                }));
                for cells in &table.rows {
                    let cells = cells.iter().zip(&table.heads).map(|(cell, (_, column))| {
                        let state = match (column, cell.chars().next()) {
                            (Column::Difference, Some('+')) => "warn",
                            (Column::Difference, Some('-')) => "good",
                            _ => "",
                        };
                        Cell::of(inline(cell)).state(state)
                    });
                    dressed.row_in("", cells);
                }
                out.push_str(&dressed.html());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocks() -> Vec<Block> {
        vec![
            Block::Says("What `a<b>` costs.".into()),
            Block::Table(Table {
                heads: vec![
                    ("case".into(), Column::Text),
                    ("now".into(), Column::Number),
                    (String::new(), Column::Difference),
                ],
                rows: vec![
                    vec!["`x`".into(), "4".into(), "+1 (+33 %)".into()],
                    vec!["y".into(), "4".into(), "-1 (-20 %)".into()],
                    vec!["z".into(), "4".into(), String::new()],
                ],
            }),
            Block::Folds("more".into(), vec![Block::Says("b".into())]),
        ]
    }

    #[test]
    fn the_same_blocks_are_a_text_and_a_page() {
        assert_eq!(
            markdown(&blocks()),
            "What `a<b>` costs.\n\n| case | now | |\n|---|---:|---:|\n| `x` | 4 | +1 (+33 %) |\n\
             | y | 4 | -1 (-20 %) |\n| z | 4 | |\n\n<details><summary>more</summary>\n\nb\n\n</details>\n"
        );
        let page = html(&blocks());
        for part in [
            "<p>What <code>a&lt;b&gt;</code> costs.</p>",
            "<tr><td class=\"long\" data-head=\"case\"><code>x</code></td><td class=\"n\" data-head=\"now\">4</td><td class=\"n warn\" data-head=\"change\">+1 (+33 %)</td></tr>",
            "<td class=\"n good\" data-head=\"change\">-1 (-20 %)</td>",
            "<details id=\"more\"><summary>more</summary><p>b</p></details>",
        ] {
            assert!(page.contains(part), "{part}\n{page}");
        }
    }
}
