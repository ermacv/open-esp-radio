//! A tree that opens level by level: who called whom, or whatever else lies in another. It needs no script, as the page has
//! none: a branch is a `details`.

use super::{escape, grouped};

/// One branch.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Branch {
    pub name: String,
    /// What the name stands for, in full: it shows over it.
    pub full: String,
    /// The class of its colour.
    pub class: &'static str,
    /// Its value with that of all under it, and that of its own.
    pub whole: u64,
    pub own: u64,
    /// What else is said of it.
    pub says: String,
    /// Its value in what it is compared with.
    pub before: Option<u64>,
    pub under: Vec<Self>,
}

/// `branches` beside `most`, the value of a bar that goes from end to end; `unit` is what a value counts.
pub fn tree(branches: &[Branch], most: u64, unit: &str) -> String {
    let is_beside = branches.iter().any(|branch| branch.before.is_some());
    let class = if is_beside { "tree beside" } else { "tree" };
    let mut out = format!("<div class=\"{class}\">");
    for branch in branches {
        one(&mut out, branch, most, unit);
    }
    out.push_str("</div>");
    out
}

fn one(out: &mut String, branch: &Branch, most: u64, unit: &str) {
    let row = row(branch, most, unit);
    if branch.under.is_empty() {
        out.push_str(&format!("<div class=\"leaf\">{row}</div>"));
        return;
    }
    out.push_str(&format!("<details><summary>{row}</summary>"));
    for under in &branch.under {
        one(out, under, most, unit);
    }
    out.push_str("</details>");
}

/// The bar is two strips and no drawing: a page may have some thousand rows, each of them as short as it can be said.
fn row(branch: &Branch, most: u64, unit: &str) -> String {
    let part = |value: u64| {
        let thousandths = value.saturating_mul(1_000).checked_div(most).unwrap_or(0);
        let thousandths = thousandths.min(1_000);
        format!("{}.{}%", thousandths / 10, thousandths % 10)
    };
    let under = branch.whole.saturating_sub(branch.own);
    let mut out = format!(
        "<span class=\"row\"><span title=\"{}: {} {unit}, {} of its own\">{}</span><i>",
        escape(&branch.full),
        grouped(branch.whole),
        grouped(branch.own),
        escape(&branch.name),
    );
    for (value, class) in [(branch.own, ""), (under, " under")] {
        if value != 0 {
            out.push_str(&format!(
                "<u class=\"{}{class}\" style=\"width:{}\"></u>",
                branch.class,
                part(value)
            ));
        }
    }
    out.push_str(&format!(
        "</i><span class=\"n\">{}</span><small>{}</small>",
        grouped(branch.whole),
        escape(&branch.says)
    ));
    if let Some(before) = branch.before {
        let more = i128::from(branch.whole).saturating_sub(i128::from(before));
        let (class, text) = match more {
            0 => ("n", String::new()),
            1.. => ("n warn", format!("{more:+}")),
            _ => ("n good", format!("{more:+}")),
        };
        out.push_str(&format!("<span class=\"{class}\">{text}</span>"));
    }
    out.push_str("</span>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A branch with others opens, one without does not; its strips are its own part and that of all under it, and what it is
    /// compared with shows as a difference.
    #[test]
    fn a_branch_opens_on_what_is_under_it() {
        let leaf = Branch {
            name: "b".to_owned(),
            full: "a::<b>".to_owned(),
            class: "s2",
            whole: 250,
            own: 250,
            says: "2 calls".to_owned(),
            before: Some(300),
            under: Vec::new(),
        };
        let root = Branch {
            name: "a".to_owned(),
            full: "a".to_owned(),
            class: "s1",
            whole: 1_000,
            own: 750,
            before: Some(1_000),
            under: vec![leaf],
            ..Branch::default()
        };
        let page = tree(&[root], 1_000, "instructions");
        for part in [
            "<div class=\"tree beside\"><details><summary><span class=\"row\">",
            "<u class=\"s1\" style=\"width:75.0%\"></u><u class=\"s1 under\" style=\"width:25.0%\"></u>",
            "<div class=\"leaf\"><span class=\"row\"><span title=\"a::&lt;b&gt;: 250 instructions, 250 of its own\">b</span>",
            "<small>2 calls</small><span class=\"n good\">-50</span>",
        ] {
            assert!(page.contains(part), "{part}\n{page}");
        }
        assert!(!page.contains("<script"));
        assert_eq!(
            page.matches("<details>").count(),
            page.matches("</details>").count()
        );
    }
}
