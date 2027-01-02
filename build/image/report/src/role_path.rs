//! What an image has of the path of its role's frames (`oer_build_image_path::record`).

use oer_build_image_path::record::{Placed, Record};

/// The text report.
pub(crate) fn render(path: &Record) -> String {
    let share = path.share();
    let mut out = format!(
        "the path of the image's role: {} functions run for its frames, and {}.{} % of the octets that run have a place\n\
         by their name {}, several of one name {}, inlined in another {}, strict and in the SRAM without this {}, not shown {}\n",
        path.functions,
        share / 10,
        share % 10,
        path.by_name,
        path.of_several,
        path.held,
        path.strict,
        path.missing.len(),
    );
    for case in &path.cases {
        push_line!(
            out,
            "  {}.{} % of \"{}\"",
            case.share() / 10,
            case.share() % 10,
            case.case
        );
    }
    for of in &path.left_out {
        let instead = of.instead.as_deref().map_or_else(
            || "nothing stands in its place".to_owned(),
            |case| format!("in its place stands \"{case}\""),
        );
        push_line!(
            out,
            "the image has no room for \"{}\": {}; {instead}",
            of.case,
            of.why
        );
    }
    push_line!(
        out,
        "\nin the SRAM: {} functions, {} octets",
        path.sram.len(),
        path.sram_octets()
    );
    listed(&mut out, &path.sram);
    push_line!(
        out,
        "\nbehind it in the order in which they run: {} functions, {} octets",
        path.in_order,
        path.in_order_octets
    );
    push_line!(out, "\nnot shown by the image, by the octets that run:");
    listed(&mut out, &path.missing);
    out
}

fn listed(out: &mut String, functions: &[Placed]) {
    for placed in functions {
        push_line!(out, "  {:>6} {}", placed.octets, placed.function);
    }
    if functions.is_empty() {
        push_line!(out, "  none");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_build_image_path::form::LeftOut;
    use oer_build_image_path::record::OfCase;

    #[test]
    fn the_report_says_what_has_no_place_and_what_had_no_room() {
        let placed = |function: &str, octets| Placed {
            function: function.into(),
            octets,
        };
        let text = render(&Record {
            functions: 9,
            by_name: 5,
            of_several: 1,
            held: 1,
            strict: 1,
            ran: 3_000,
            placed: 2_900,
            cases: vec![OfCase {
                case: "a stream".into(),
                ran: 1_000,
                placed: 604,
            }],
            sram: vec![placed("a::hot", 100), placed("a::warm", 28)],
            in_order: 4,
            in_order_octets: 2_000,
            missing: vec![placed("a::gone", 100)],
            left_out: vec![LeftOut {
                case: "32 datagrams".into(),
                why: "there is room for 4".into(),
                instead: Some("4 datagrams".into()),
            }],
        });
        for line in [
            "9 functions run for its frames, and 96.6 %",
            "  60.4 % of \"a stream\"",
            "no room for \"32 datagrams\": there is room for 4; in its place stands \"4 datagrams\"",
            "in the SRAM: 2 functions, 128 octets",
            "     100 a::gone",
        ] {
            assert!(text.contains(line), "{line}: {text}");
        }
    }
}
