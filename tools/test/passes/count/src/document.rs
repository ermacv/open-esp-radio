//! What the report says, apart from its dress: paragraphs, tables and parts that fold. It is written
//! as Markdown, which a run of CI shows, and as a page beside those of the images.

use oer_build_image_report::page::escape;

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
        Block::Folds(title, blocks) => format!(
            "<details><summary>{title}</summary>\n\n{}\n</details>\n",
            markdown(blocks)
        ),
    });
    written.collect::<Vec<_>>().join("\n")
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

/// `blocks` as HTML, for the body of a page.
pub(crate) fn html(blocks: &[Block]) -> String {
    let mut out = String::new();
    for block in blocks {
        match block {
            Block::Says(text) => out.push_str(&format!("<p>{}</p>", inline(text))),
            Block::Folds(title, blocks) => out.push_str(&format!(
                "<details><summary>{}</summary>{}</details>",
                inline(title),
                html(blocks)
            )),
            Block::Table(table) => {
                out.push_str("<table><thead><tr>");
                for (head, column) in &table.heads {
                    let class = match column {
                        Column::Text => "",
                        Column::Number | Column::Difference => " class=\"n\"",
                    };
                    out.push_str(&format!("<th{class}>{}</th>", inline(head)));
                }
                out.push_str("</tr></thead><tbody>");
                for cells in &table.rows {
                    out.push_str("<tr>");
                    for (cell, (_, column)) in cells.iter().zip(&table.heads) {
                        let class = match (column, cell.chars().next()) {
                            (Column::Text, _) => "",
                            (Column::Difference, Some('+')) => " class=\"n warn\"",
                            (Column::Difference, Some('-')) => " class=\"n good\"",
                            (Column::Number | Column::Difference, _) => " class=\"n\"",
                        };
                        out.push_str(&format!("<td{class}>{}</td>", inline(cell)));
                    }
                    out.push_str("</tr>");
                }
                out.push_str("</tbody></table>");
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
            "<tr><td><code>x</code></td><td class=\"n\">4</td><td class=\"n warn\">+1 (+33 %)</td></tr>",
            "<td class=\"n good\">-1 (-20 %)</td>",
            "<details><summary>more</summary><p>b</p></details>",
        ] {
            assert!(page.contains(part), "{part}\n{page}");
        }
    }
}
