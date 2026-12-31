//! A table of a page. Each cell bears its column's name, so that a narrow screen shows a row as a
//! block of names and values, and no table is wider than the page.

use super::escape;

/// What a column holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Column {
    /// Words, broken between them.
    Text,
    /// A figure, at the right and never broken.
    Number,
    /// A name or a path, broken anywhere.
    Name,
    /// A word or two, never broken.
    Short,
}

impl Column {
    const fn class(self) -> &'static str {
        match self {
            Self::Text => "",
            Self::Number => "n",
            Self::Name => "long",
            Self::Short => "whole",
        }
    }
}

/// A cell: its HTML, and its state (`good`, `warn`, `bad`, or none).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cell {
    html: String,
    state: &'static str,
    /// How many columns it takes.
    columns: usize,
}

impl Cell {
    /// The cell of `html`.
    pub fn of(html: impl Into<String>) -> Self {
        Self {
            html: html.into(),
            state: "",
            columns: 1,
        }
    }

    /// The same in the colour of `state`.
    #[must_use]
    pub fn state(self, state: &'static str) -> Self {
        Self { state, ..self }
    }

    /// The same over `columns` columns.
    #[must_use]
    pub fn over(self, columns: usize) -> Self {
        Self { columns, ..self }
    }
}

impl<T: Into<String>> From<T> for Cell {
    fn from(html: T) -> Self {
        Self::of(html)
    }
}

/// ` class="…"` of the words that are there, or nothing.
fn classes(words: [&str; 2]) -> String {
    let words: Vec<_> = words.into_iter().filter(|word| !word.is_empty()).collect();
    if words.is_empty() {
        String::new()
    } else {
        format!(" class=\"{}\"", words.join(" "))
    }
}

/// A table by its columns' names.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Table {
    heads: Vec<(String, Column)>,
    rows: String,
}

impl Table {
    /// The empty table of `heads`, plain text each.
    pub fn new<'h>(heads: impl IntoIterator<Item = (&'h str, Column)>) -> Self {
        Self {
            heads: heads
                .into_iter()
                .map(|(head, column)| (escape(head), column))
                .collect(),
            rows: String::new(),
        }
    }

    /// A row of `cells`, one a column.
    pub fn row<const N: usize>(&mut self, cells: [Cell; N]) {
        self.row_in("", cells);
    }

    /// A row of `cells` in the colour of `state`.
    pub fn row_in(&mut self, state: &str, cells: impl IntoIterator<Item = Cell>) {
        self.rows.push_str(&format!("<tr{}>", classes([state, ""])));
        for (cell, (head, column)) in cells.into_iter().zip(&self.heads) {
            let (label, over) = match cell.columns {
                1 if head.is_empty() => (String::new(), String::new()),
                1 => (format!(" data-head=\"{head}\""), String::new()),
                columns => (String::new(), format!(" colspan=\"{columns}\"")),
            };
            self.rows.push_str(&format!(
                "<td{}{label}{over}>{}</td>",
                classes([column.class(), cell.state]),
                cell.html
            ));
        }
        self.rows.push_str("</tr>");
    }

    /// The table as HTML.
    pub fn html(&self) -> String {
        let mut out = String::from("<table class=\"rows\"><thead><tr>");
        for (head, column) in &self.heads {
            out.push_str(&format!("<th{}>{head}</th>", classes([column.class(), ""])));
        }
        out.push_str("</tr></thead><tbody>");
        out.push_str(&self.rows);
        out.push_str("</tbody></table>");
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_bears_its_columns_name_and_a_spanning_one_none() {
        let mut table = Table::new([
            ("a <b>", Column::Name),
            ("octets", Column::Number),
            ("", Column::Text),
        ]);
        table.row(["x".into(), Cell::of("4").state("bad"), "".into()]);
        table.row_in("warn", ["y".into(), Cell::of("gone").over(2)]);
        assert_eq!(
            table.html(),
            "<table class=\"rows\"><thead><tr><th class=\"long\">a &lt;b&gt;</th><th class=\"n\">octets</th><th></th></tr></thead><tbody>\
             <tr><td class=\"long\" data-head=\"a &lt;b&gt;\">x</td><td class=\"n bad\" data-head=\"octets\">4</td><td></td></tr>\
             <tr class=\"warn\"><td class=\"long\" data-head=\"a &lt;b&gt;\">y</td><td class=\"n\" colspan=\"2\">gone</td></tr></tbody></table>"
        );
    }
}
