use super::*;

#[test]
fn the_report_prints_each_list_and_none_for_an_empty_one() {
    let reached = |function: &str| Reached {
        place: Place::Flash,
        function: function.into(),
        chain: vec!["root".into(), function.into()],
    };
    let mut reach = HotReach {
        interrupt_code: vec![("hart0-P1".into(), reached("cold"))],
        interrupt_data: CachedData {
            functions: vec![("reader".into(), 3), ("other".into(), 1)],
        },
        hot_functions: vec![
            HotFunction {
                function: "walks".into(),
                size: 96,
                place: Place::Sram,
                section: Some(".hot.1.text".into()),
            },
            HotFunction {
                function: "seldom".into(),
                size: 240,
                place: Place::Psram,
                section: None,
            },
        ],
        hot_code: Vec::new(),
        hot_data: CachedData {
            functions: Vec::new(),
        },
        uncached: vec![UncachedRoot {
            function: "walk".into(),
            code: vec![("step".into(), 100), ("walk".into(), 20)],
            tables: vec![UncachedTable {
                section: ".rodata.switch.table".into(),
                bytes: 16,
            }],
            indirect: vec!["step".into()],
        }],
        by_image: vec![
            ByImage {
                section: "text".into(),
                holds: Held::Code(vec![("handler".into(), 90), ("leaf".into(), 10)]),
            },
            ByImage {
                section: "rodata".into(),
                holds: Held::Data(CachedData {
                    functions: vec![("handler".into(), 2)],
                }),
            },
        ],
        unreached_sram: vec![Unreached {
            function: "idle".into(),
            size: 48,
            isr: true,
        }],
    };
    let text = reach.render();
    assert!(text.contains(
        "\ninterrupt code outside SRAM, as the interrupt check found it:\n  hart0-P1: flash XIP cold: root -> cold\n\
         interrupt code's data in cached memory, by relocation: 4 addresses from 2 functions\n      3 reader\n      1 other\n"
    ), "{text}");
    assert!(text.contains(
        "\nhot code: 1 functions in the hot sections, 96 bytes of the SRAM; 1 marked at a level that the image does not take:\n      96 SRAM .hot.1.text walks\n     240 PSRAM not taken seldom\n\
         functions they reach outside SRAM (where it lies, function: chain from a hot root):\n  none\n\
         hot code's data in cached memory, by relocation: 0 addresses from 0 functions\n"
    ), "{text}");
    assert!(text.ends_with(
        "\nfunctions in SRAM that no interrupt root, no marked and no hot function reaches: 1\n      48 idle (.isr.text)\n"
    ), "{text}");
    assert!(
        text.contains(
            "(one reached by two is counted by both):\n  walk: 120 bytes of code in 2 functions, \
             16 bytes of tables in 1 sections\n       100 step\n        20 walk\n        16 \
             .rodata.switch.table\n    not followed: an indirect call of step\n"
        ),
        "{text}"
    );
    assert!(
        text.contains(
            "moves them there by themselves):\n  .text: 100 bytes of strict code in 2 functions\n    \
             \u{20}   90 handler\n        10 leaf\n  .rodata: 2 addresses that strict code names, \
             from 1 functions\n         2 handler\n"
        ),
        "{text}"
    );
    reach.uncached.clear();
    reach.by_image.clear();
    reach.interrupt_code.clear();
    reach.hot_code = vec![reached("far")];
    let text = reach.render();
    assert!(text.contains("found it:\n  none\n"), "{text}");
    assert!(text.contains("counted by both):\n  none\n"), "{text}");
    // An image that says nothing of its sections has no such part.
    assert!(!text.contains("by the image's word"), "{text}");
    assert!(
        text.contains("hot root):\n  flash XIP far: root -> far\n"),
        "{text}"
    );
}
