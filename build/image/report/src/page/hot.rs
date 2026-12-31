//! The hot code of the image: each marked function, what they take of the SRAM and what they
//! reach outside it.

use super::{escape, grouped, named};
use crate::hot::{HotReach, Place};

/// The marked functions, and those outside the SRAM that they reach.
pub(super) fn table(out: &mut String, reach: &HotReach) {
    out.push_str("<h3>Hot code</h3>");
    if reach.hot_functions.is_empty() {
        out.push_str(
            "<div class=\"meta\">No function of the image is marked <code>#[hot]</code>.</div>",
        );
        return;
    }
    let taken = reach
        .taken()
        .filter(|hot| hot.place == Place::Sram)
        .fold(0_u64, |sum, hot| sum.saturating_add(hot.size.into()));
    let left = reach
        .hot_functions
        .len()
        .saturating_sub(reach.taken().count());
    out.push_str(&format!(
        "<div class=\"meta\">{} functions are marked <code>#[hot]</code>. Those of the levels that the image takes have {} octets of the SRAM; {left} are of other levels and lie with the ordinary code.</div><table><thead><tr><th>function</th><th class=\"n\">octets</th><th>lies in</th><th>section</th></tr></thead><tbody>",
        reach.hot_functions.len(),
        grouped(taken),
    ));
    for hot in &reach.hot_functions {
        out.push_str(&format!(
            "<tr><td>{}</td><td class=\"n\">{}</td><td class=\"{}\">{}</td><td>{}</td></tr>",
            named(&hot.function, 80),
            grouped(hot.size.into()),
            match (&hot.section, hot.place) {
                (Some(_), Place::Sram) => "good",
                (Some(_), _) => "warn",
                (None, _) => "",
            },
            hot.place.name(),
            hot.section.as_deref().map_or_else(
                || "a level that the image does not take".to_owned(),
                |section| format!("<code>{}</code>", escape(section)),
            ),
        ));
    }
    out.push_str("</tbody></table>");
    if reach.hot_code.is_empty() {
        return;
    }
    out.push_str("<h3>What the hot code reaches outside the SRAM</h3><table><thead><tr><th>function</th><th>lies in</th><th>by</th></tr></thead><tbody>");
    for reached in &reach.hot_code {
        out.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td title=\"{}\">{}</td></tr>",
            named(&reached.function, 64),
            reached.place.name(),
            escape(&reached.chain.join(" -> ")),
            escape(&super::short(
                reached.chain.first().map_or("", String::as_str),
                48
            )),
        ));
    }
    out.push_str("</tbody></table>");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hot::{CachedData, HotFunction, Reached};

    fn reach(hot_functions: Vec<HotFunction>, hot_code: Vec<Reached>) -> HotReach {
        let none = || CachedData {
            functions: Vec::new(),
        };
        HotReach {
            interrupt_code: Vec::new(),
            interrupt_data: none(),
            hot_functions,
            hot_code,
            hot_data: none(),
            uncached: Vec::new(),
            by_image: Vec::new(),
            unreached_sram: Vec::new(),
        }
    }

    #[test]
    fn each_marked_function_has_its_place_and_they_are_summed_in_the_sram() {
        let hot = |function: &str, size, place, section: Option<&str>| HotFunction {
            function: function.into(),
            size,
            place,
            section: section.map(Into::into),
        };
        let mut page = String::new();
        table(
            &mut page,
            &reach(
                vec![
                    hot("a::walk", 1_000, Place::Sram, Some(".hot.1.text")),
                    hot("a::turn", 200, Place::Sram, Some(".hot.2.text")),
                    hot("a::seldom", 90, Place::Psram, None),
                ],
                vec![Reached {
                    place: Place::Psram,
                    function: "a::cold".into(),
                    chain: vec!["a::walk".into(), "a::cold".into()],
                }],
            ),
        );
        assert!(page.contains("3 functions are marked"), "{page}");
        assert!(page.contains("have 1\u{202f}200 octets of the SRAM; 1 are of other levels"));
        assert!(page.contains("<td class=\"good\">SRAM</td><td><code>.hot.1.text</code></td>"));
        assert!(
            page.contains("<td class=\"\">PSRAM</td><td>a level that the image does not take</td>")
        );
        assert!(page.contains("<td title=\"a::walk -&gt; a::cold\">a::walk</td>"));
    }

    #[test]
    fn an_image_without_a_mark_says_so() {
        let mut page = String::new();
        table(&mut page, &reach(Vec::new(), Vec::new()));
        assert!(page.contains("No function of the image is marked"));
        assert!(!page.contains("<table>"));
    }
}
