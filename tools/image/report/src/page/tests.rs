use super::*;

/// A record of an `esp32s31-rx-ring` build of this line, its long lists cut
/// to their first entries.
fn record() -> Report {
    Report::from_bytes(include_bytes!("record.json")).unwrap()
}

fn analyzed(report: &mut Report) -> &mut Analyzed {
    match &mut report.analysis {
        Analysis::Analyzed(analyzed) => analyzed,
        Analysis::NotAnalyzed { .. } => panic!("the record is analysed"),
    }
}

#[test]
fn the_page_holds_its_sections_in_their_order() {
    let page = render(&record());
    let headings = [
        "<h2>Gates</h2>",
        "<h2>Memory</h2>",
        "<h2>Stacks</h2>",
        "<h2>Harts, levels, interrupts</h2>",
        "<h2>Longest stretch from entry to return</h2>",
        "<h2>Placement</h2>",
        "<h2>Copies and indirect calls</h2>",
        "<h2>Panic sites</h2>",
        "<h2>The build's steps</h2>",
    ];
    let places: Vec<usize> = headings
        .iter()
        .map(|heading| page.find(heading).unwrap_or_else(|| panic!("{heading}")))
        .collect();
    assert!(places.is_sorted(), "{places:?}");
    assert!(page.starts_with("<!DOCTYPE html>"));
    assert!(page.ends_with("</html>\n"));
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
        "<td>held</td><td class=\"good\"><b>passed</b>",
        "<td>absent</td><td class=\"\"><b>not applicable</b></td><td><small>no table</small>",
        "<td>stopped</td><td class=\"bad\"><b>refused</b></td><td><small>too deep</small>",
        "<td>told</td><td class=\"warn\"><b>report only</b></td><td><small>missing contract: no facts</small>",
    ] {
        assert!(page.contains(row), "{row}");
    }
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
    assert!(page.contains("<td class=\"n \">5\u{202f}984</td>"));
}

#[test]
fn a_record_not_analysed_shows_why_and_its_memory() {
    let mut report = record();
    report.analysis = Analysis::NotAnalyzed {
        reason: "refreshed in another tree".into(),
    };
    report.steps.clear();
    let page = render(&report);
    assert!(page.contains("<b>Not analysed.</b> refreshed in another tree"));
    assert!(page.contains("<h2>Memory</h2>"));
    assert!(!page.contains("<h2>Gates</h2>"));
    assert!(!page.contains("<h2>The build's steps</h2>"));
}

#[test]
fn a_name_is_short_for_the_eye_and_whole_in_its_hover() {
    let name = "oer_chips_family_platform_executor::task::poll_task::<oer_hil_probes_x::A<u8>, B>";
    assert_eq!(
        short(name, 80),
        "family_platform_executor::task::poll_task::<…>"
    );
    assert_eq!(short("abcdef", 4), "abc…");
    let html = named(name, 80);
    assert!(html.contains(&format!("title=\"{}\"", escape(name))));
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
