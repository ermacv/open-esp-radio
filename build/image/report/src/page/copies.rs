//! The copies of the image, whole: each site of [`REPORT_BYTES`] octets and more.

use super::{escape, grouped, named};
use crate::copies::{Copies, CopySite, REPORT_BYTES, Repeated};

/// A copy above this many octets is marked though the limit admits it.
const LARGE_BYTES: u32 = 256;

/// The sites of a size to be told, the largest first; one of a size that the analysis does not
/// know has none to be told by.
fn told(copies: &Copies) -> Vec<(u32, &CopySite)> {
    let mut sites: Vec<_> = copies
        .sites
        .iter()
        .filter_map(|site| Some((site.bytes.filter(|bytes| *bytes >= REPORT_BYTES)?, site)))
        .collect();
    sites.sort_by(|a, b| (b.0, &a.1.caller.name, a.1.site).cmp(&(a.0, &b.1.caller.name, b.1.site)));
    sites
}

/// Where the loop or the hot function of a site lies: the site's own, or so many calls up.
fn above(calls: u32) -> String {
    match calls {
        0 => "its own".to_owned(),
        1 => "1 call up".to_owned(),
        calls => format!("{calls} calls up"),
    }
}

/// A line's place from the folder of its package: what the page has room for.
fn from_package(line: &str) -> &str {
    let Some((package, _)) = line.rsplit_once("/src/") else {
        return line;
    };
    let folder = package.rfind('/').map_or(0, |at| at.saturating_add(1));
    line.get(folder..).unwrap_or(line)
}

/// Whether the path that a site lies on repeats.
fn repeats(repeated: &Repeated) -> String {
    match repeated {
        Repeated::No => String::new(),
        Repeated::Yes {
            function, calls, ..
        } => format!(
            "<span title=\"{}\">{}</span>",
            escape(&function.name),
            above(*calls)
        ),
        Repeated::Unknown { function, .. } => format!(
            "<span title=\"a jump of {} is not followed\">not known</span>",
            escape(&function.name)
        ),
    }
}

fn rows(out: &mut String, sites: &[(u32, &CopySite)], limit: u32) {
    out.push_str("<table><thead><tr><th class=\"n\">octets</th><th>in</th><th>from the roots</th><th>line</th><th>loop</th><th>hot</th></tr></thead><tbody>");
    for (bytes, site) in sites {
        let state = match *bytes {
            bytes if bytes > limit => "bad",
            bytes if bytes > LARGE_BYTES => "warn",
            _ => "",
        };
        out.push_str(&format!(
            "<tr><td class=\"n {state}\">{}</td><td class=\"long\">{}</td><td>{}</td><td class=\"long\" title=\"{}\"><code>{}</code></td><td class=\"whole\">{}</td><td class=\"whole\">{}</td></tr>",
            grouped(u64::from(*bytes)),
            named(&site.caller.name, 64),
            if site.roots.is_empty() {
                "none that was analysed".to_owned()
            } else {
                escape(&site.roots.join(", "))
            },
            escape(&site.source.join(" <- ")),
            escape(site.source.first().map_or("not known", |line| from_package(line))),
            repeats(&site.repeated),
            match &site.hot {
                None => String::new(),
                Some(hot) => above(hot.calls),
            },
        ));
    }
    out.push_str("</tbody></table>");
}

/// Every site of a size to be told: those above [`LARGE_BYTES`] in sight, the others folded.
pub(super) fn table(out: &mut String, copies: &Copies) {
    let told = told(copies);
    let unknown = copies.sites.iter().filter(|site| site.bytes.is_none());
    let (large, small) = told.split_at(told.partition_point(|(bytes, _)| *bytes > LARGE_BYTES));
    out.push_str(&format!(
        "<h3>Copies of {REPORT_BYTES} octets and more</h3><div class=\"meta\">{} of {} calls of a copy. {} are above {LARGE_BYTES} octets, {} of these above the {} that a function a root reaches may copy (<code>max_copy_bytes</code>). The analysis does not know the size of {}. A value that the compiler moves in place, by loads and stores, is no call and not here. The line is where it was written, from the folder of its package, its whole path and the lines that were inlined round it in its hover. Loop and hot say how far up the nearest loop and the nearest hot function are.</div>",
        told.len(),
        copies.sites.len(),
        large.len(),
        told.iter().filter(|(bytes, _)| *bytes > copies.limit).count(),
        copies.limit,
        unknown.count(),
    ));
    if !large.is_empty() {
        rows(out, large, copies.limit);
    }
    if !small.is_empty() {
        out.push_str(&format!(
            "<details><summary>{} of {REPORT_BYTES} to {LARGE_BYTES} octets</summary>",
            small.len()
        ));
        rows(out, small, copies.limit);
        out.push_str("</details>");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::copies::{Code, Function, Hot};

    fn site(bytes: Option<u32>, caller: &str) -> CopySite {
        CopySite {
            site: 0x5000_0010,
            returns: None,
            entry: "memcpy".into(),
            caller: Code {
                name: caller.into(),
                address: 0x5000_0000,
                size: 64,
            },
            bytes,
            source: vec!["a.rs:7".into(), "b.rs:9".into()],
            roots: vec!["T6".into()],
            repeated: Repeated::No,
            hot: None,
        }
    }

    fn page(sites: Vec<CopySite>) -> String {
        let mut out = String::new();
        table(
            &mut out,
            &Copies {
                entries: Vec::new(),
                roots: None,
                limit: 512,
                sites,
                paths: Vec::new(),
            },
        );
        out
    }

    /// Every site of 128 octets has its row, the largest first and those above 256 in sight; the
    /// one above the limit is marked by itself.
    #[test]
    fn every_copy_that_is_told_has_its_row_and_the_large_ones_their_mark() {
        let page = page(vec![
            site(Some(128), "least"),
            site(Some(127), "small"),
            site(Some(513), "refused"),
            site(Some(512), "admitted"),
            site(Some(256), "quiet"),
            site(None, "unknown"),
        ]);
        let places: Vec<_> = [
            "<td class=\"n bad\">513</td>",
            "<td class=\"n warn\">512</td>",
            "<details><summary>2 of 128 to 256 octets</summary>",
            "<td class=\"n \">256</td>",
            "<td class=\"n \">128</td>",
        ]
        .iter()
        .map(|row| page.find(row).unwrap_or_else(|| panic!("{row}\n{page}")))
        .collect();
        assert!(places.is_sorted(), "{places:?}");
        assert!(!page.contains(">127<"));
        assert!(page.contains(
            "4 of 6 calls of a copy. 2 are above 256 octets, 1 of these above the 512 that"
        ));
        assert!(page.contains("does not know the size of 1."));
        assert!(
            page.contains(
                "<td class=\"long\" title=\"a.rs:7 &lt;- b.rs:9\"><code>a.rs:7</code></td>"
            )
        );
    }

    #[test]
    fn a_line_is_told_from_the_folder_of_its_package() {
        assert_eq!(
            from_package("soc/espressif/family/radio/book/src/data/slots.rs:70"),
            "book/src/data/slots.rs:70"
        );
        assert_eq!(from_package("book/src/lib.rs:7"), "book/src/lib.rs:7");
        assert_eq!(from_package("a.rs:7"), "a.rs:7");
    }

    #[test]
    fn a_copy_says_whether_its_path_repeats_and_lies_in_hot_code() {
        let function = Function {
            name: "a::pump".into(),
            address: 0,
        };
        let mut above = site(Some(300), "a");
        above.repeated = Repeated::Yes {
            function: function.clone(),
            head: 0,
            calls: 2,
        };
        above.hot = Some(Hot {
            function: function.clone(),
            calls: 1,
        });
        let mut own = site(Some(299), "b");
        own.repeated = Repeated::Unknown { function, calls: 0 };
        let page = page(vec![above, own]);
        assert!(page.contains(
            "<td class=\"whole\"><span title=\"a::pump\">2 calls up</span></td><td class=\"whole\">1 call up</td>"
        ), "{page}");
        assert!(page.contains(
            "a jump of a::pump is not followed\">not known</span></td><td class=\"whole\"></td>"
        ));
    }
}
