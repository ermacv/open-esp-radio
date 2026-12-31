use super::*;

/// A record of a build of a probe that is gone, its long lists cut
/// to their first entries.
fn record() -> Report {
    Report::from_bytes(include_bytes!("record.json")).unwrap()
}

fn analyzed(report: &mut Report) -> &mut Analyzed {
    &mut report.analysis
}

#[test]
fn the_page_holds_its_sections_in_their_order() {
    let page = render(&record());
    let headings = [
        "<h2>What calls for attention</h2>",
        "<h2 id=\"gates\">",
        "<h2 id=\"memory\">",
        "<h2 id=\"stacks\">",
        "<h2 id=\"interrupts\">",
        "<h2 id=\"stretches\">",
        "<h2 id=\"placement\">",
        "<h2 id=\"copies\">",
        "<h2 id=\"panics\">",
        "<h2 id=\"steps\">",
    ];
    let places: Vec<usize> = headings
        .iter()
        .map(|heading| page.find(heading).unwrap_or_else(|| panic!("{heading}")))
        .collect();
    assert!(places.is_sorted(), "{places:?}");
    assert!(page.starts_with("<!DOCTYPE html>"));
    assert!(page.ends_with("</html>\n"));
}

/// Each row of what calls for attention leads to a place that the page has.
#[test]
fn every_link_within_the_page_has_its_place() {
    let page = render(&with_futures(record()));
    let links: Vec<_> = page
        .split("href=\"#")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .collect();
    assert!(links.len() > 3, "{links:?}");
    for link in links {
        assert!(page.contains(&format!("id=\"{link}\"")), "{link}");
    }
}

/// A narrow screen has no head over a cell: every cell of a table with heads says its column's.
#[test]
fn every_cell_says_its_column_s_name() {
    let page = render(&with_futures(record()));
    assert_eq!(page.matches("<table>").count(), 0);
    for table in page.split("<table class=\"rows\">").skip(1) {
        let table = table.split("</table>").next().unwrap_or_default();
        for cell in table.split("<td").skip(1) {
            let tag = cell.split('>').next().unwrap_or_default();
            assert!(
                tag.contains("data-head") || tag.contains("colspan"),
                "{tag}"
            );
        }
    }
}

#[test]
fn the_page_loads_nothing_and_runs_nothing() {
    let page = render(&record());
    for outside in [
        "<script", "<link", "src=", "http:", "https:", "url(", "@import",
    ] {
        assert!(!page.contains(outside), "{outside}");
    }
    assert!(page.contains("prefers-color-scheme:dark"));
}

#[test]
fn every_mark_has_its_value_in_its_hover() {
    let page = render(&record());
    let marks = page.matches("<rect class=\"mark").count();
    assert!(marks > 20, "{marks}");
    let hovered = page
        .split("<rect class=\"mark")
        .skip(1)
        .filter(|rest| {
            rest.split_once("</rect>")
                .is_some_and(|(mark, _)| mark.contains("<title>"))
        })
        .count();
    assert_eq!(hovered, marks);
}

#[test]
fn a_record_s_text_is_escaped() {
    let mut report = record();
    analyzed(&mut report).gates.push(crate::Gate {
        elf: CheckedElf::Runtime,
        check: "<b>&\"quoted\"".into(),
        verdict: Verdict::ReportOnly(Finding::Failed("a <script> in a finding".into())),
    });
    let page = render(&report);
    assert!(page.contains("&lt;b&gt;&amp;&quot;quoted&quot;"));
    assert!(page.contains("a &lt;script&gt; in a finding"));
    assert!(!page.contains("<script"));
}

#[test]
fn each_gate_shows_its_verdict() {
    let mut report = record();
    let gates = &mut analyzed(&mut report).gates;
    gates.clear();
    for (check, verdict) in [
        ("held", Verdict::Passed(Pass::Holds)),
        (
            "absent",
            Verdict::Passed(Pass::NotApplicable("no table".into())),
        ),
        (
            "stopped",
            Verdict::Refused(Finding::Failed("too deep".into())),
        ),
        (
            "told",
            Verdict::ReportOnly(Finding::MissingContract("no facts".into())),
        ),
    ] {
        gates.push(crate::Gate {
            elf: CheckedElf::Runtime,
            check: check.into(),
            verdict,
        });
    }
    let page = render(&report);
    for row in [
        "data-head=\"check\">held</td><td class=\"good\" data-head=\"verdict\"><b>passed</b>",
        "data-head=\"check\">absent</td><td data-head=\"verdict\"><b>not applicable</b></td><td data-head=\"why\"><small>no table</small>",
        "data-head=\"check\">stopped</td><td class=\"bad\" data-head=\"verdict\"><b>refused</b></td><td data-head=\"why\"><small>too deep</small>",
        "data-head=\"check\">told</td><td class=\"warn\" data-head=\"verdict\"><b>report only</b></td><td data-head=\"why\"><small>missing contract: no facts</small>",
    ] {
        assert!(page.contains(row), "{row}");
    }
    // A narrow screen folds those that hold into one line, and has no cell without a word.
    assert!(page.contains(
        "<tr class=\"held\"><td data-head=\"ELF\">runtime</td><td data-head=\"check\">held</td>"
    ));
    assert_eq!(page.matches("<tr class=\"held\">").count(), 1);
    assert!(
        page.contains(
            "<summary class=\"good\">1 of 4 checks passed</summary>runtime held</details>"
        )
    );
    assert!(page.contains("<b>passed</b></td><td data-head=\"why\"></td>"));
    assert!(page.contains("2 of 4</div><div class=\"l\">gates passed (1 refused, 1 report only)"));
}

#[test]
fn a_guard_smaller_than_its_entry_and_frame_is_noted() {
    let mut report = record();
    let stack = analyzed(&mut report)
        .parts
        .iter_mut()
        .find_map(|part| match part {
            Part::InterruptStack { stack } => Some(stack),
            _ => None,
        })
        .unwrap();
    stack.guards = vec![
        Guard::Measured {
            core: 0,
            guard: 4096,
            exception: Depth::Bound(2080),
            largest: Some((6528, "a::deep::frame".into())),
            unknown: Vec::new(),
        },
        Guard::Measured {
            core: 1,
            guard: 8192,
            exception: Depth::Bound(2080),
            largest: Some((128, "a::shallow::frame".into())),
            unknown: Vec::new(),
        },
    ];
    let page = render(&report);
    assert!(page.contains("Hart 0's guard is 4\u{202f}096 bytes; the exception entry and the largest frame are 8\u{202f}608 bytes (4\u{202f}512 more)"));
    assert!(!page.contains("Hart 1's guard"));
    assert!(page.contains("<td class=\"n\" data-head=\"spare\">5\u{202f}984</td>"));
}

#[test]
fn a_name_is_short_for_the_eye_and_whole_in_its_hint() {
    let name =
        "oer_soc_espressif_family_platform_executor::task::poll_task::<oer_hil_probes_x::A<u8>, B>";
    assert_eq!(
        short(name, 80),
        "family_platform_executor::task::poll_task::<…>"
    );
    assert_eq!(short("abcdef", 4), "abc…");
    // Of a long path the end stays.
    assert_eq!(
        short("oer_a::machine::Link<P>::begins", 16),
        "…Link<…>::begins"
    );
    let html = named(name, 80);
    assert!(html.ends_with(&format!("<span>{}</span></span>", escape(name))));
    // A touch focuses it as the keyboard does; a name that is whole already has none.
    assert!(html.starts_with("<span class=\"hint\" tabindex=\"0\">"));
    assert_eq!(named("a::b", 80), "a::b");
}

#[test]
fn figures_are_grouped_and_bars_scale_to_the_most() {
    assert_eq!(grouped(0), "0");
    assert_eq!(grouped(999), "999");
    assert_eq!(grouped(1000), "1\u{202f}000");
    assert_eq!(grouped(1_234_567), "1\u{202f}234\u{202f}567");
    assert_eq!(length(0, 10), 0);
    assert_eq!(length(1, 10_000), 1);
    assert_eq!(length(5, 10), WIDTH / 2);
    assert_eq!(length(10, 0), 0);
    assert_eq!(kib(1536), "1.5 KB");
}

/// `report` with a futures part: a future above the own limit in its holder, one that a
/// copy in a poll reads as carried, a large one at the limit, and one value returned by
/// value.
fn with_futures(mut report: Report) -> Report {
    use crate::futures::{Future, Futures, Kind, Member, Reading, Value, Wait};
    let future = |name: &str, bytes: u64, holder: Option<&str>| Future {
        name: name.to_owned(),
        kind: Kind::AsyncFn,
        bytes,
        holder: holder.map(str::to_owned),
        child: 0,
        waits: vec![Wait {
            number: 3,
            source: Some("image.rs:2372".to_owned()),
            own: 2700,
            unseen: 0,
            members: vec![Member {
                name: "up".to_owned(),
                ty: "Readings".to_owned(),
                bytes: 2692,
            }],
        }],
    };
    analyzed(&mut report).parts.push(Part::Futures {
        futures: Futures {
            own_limit: 512,
            futures: vec![
                future("image::registered", 9160, Some("image::worker")),
                future("image::carried", 2008, Some("image::registered")),
                Future {
                    waits: Vec::new(),
                    ..future("image::window", 4000, Some("image::registered"))
                },
            ],
            values: vec![
                Value {
                    site: 1,
                    bytes: 2692,
                    poll: "image::registered".to_owned(),
                    frame: "radio::poll_apart".to_owned(),
                    source: vec!["pair.rs:310".to_owned(), "image.rs:2347".to_owned()],
                    reading: Reading::Returned {
                        function: "pair::up".to_owned(),
                        ty: "Readings".to_owned(),
                    },
                },
                Value {
                    site: 2,
                    bytes: 2008,
                    poll: "image::registered".to_owned(),
                    frame: "radio::poll_apart".to_owned(),
                    source: Vec::new(),
                    reading: Reading::Future {
                        futures: vec!["image::carried".to_owned()],
                    },
                },
            ],
        },
    });
    report
}

#[test]
fn the_large_futures_and_the_values_copied_in_a_poll_have_their_section() {
    let page = render(&with_futures(record()));
    let section = page
        .split("<h2 id=\"futures\">Futures and values by value</h2>")
        .nth(1)
        .and_then(|rest| rest.split("<h2").next())
        .expect("the section");
    assert!(section.contains("3 futures in the image"), "{section}");
    // The two above the own limit are rows, the window is not, however large as a whole;
    // the two values are rows of their own table.
    let rows = |head: &str| section.matches(&format!("data-head=\"{head}\">")).count();
    assert_eq!(rows("of its own"), 2, "{section}");
    assert_eq!(rows("read as"), 2, "{section}");
    assert!(!section.contains("image::window"), "{section}");
    // The one a copy reads as carried is marked; the other is not.
    assert!(
        section.contains(
            "<tr class=\"warn\"><td class=\"long\" data-head=\"future\">image::carried</td>"
        ),
        "{section}"
    );
    assert!(
        section.contains("in image::worker&#39;s state"),
        "{section}"
    );
    assert!(
        section.contains("returned by value by pair::up: Readings"),
        "{section}"
    );
    // Without the part, no section.
    assert!(!render(&record()).contains("Futures and values by value"));
}

/// A method says whose it is, by its type alone, whatever arguments the type has.
#[test]
fn a_method_is_named_by_its_type() {
    for (name, eye) in [
        ("<oer_a::Book<P, 4>>::take", "a::Book<…>::take"),
        (
            "<oer_a::Book<P> as oer_b::Port<Q>>::lend::<3>",
            "a::Book<…>::lend::<…>",
        ),
        ("<oer_a::Fold<fn(u8) -> u8>>::run", "a::Fold<…>::run"),
        ("oer_a::turn::<oer_b::Port>", "a::turn::<…>"),
        ("<[u8]>::copy", "[u8]::copy"),
        ("<unclosed", "<…"),
    ] {
        assert_eq!(short(name, 64), eye, "{name}");
    }
}
