use super::*;

#[test]
fn the_placement_prints_what_the_contract_names() {
    let mut placement = Placement {
        profile: "staged".into(),
        image: Some(Span {
            start: 0x4800_0000,
            end: 0x4801_0000,
        }),
        text: None,
        ranges: vec![NamedSpan {
            start_name: "_stack_bottom".into(),
            end_name: "_stack_top".into(),
            span: Span {
                start: 0x4080_0000,
                end: 0x4080_2000,
            },
        }],
        interrupt_handlers: Some(vec!["sram".into(), "rom".into()]),
    };
    assert_eq!(
        placement.render(),
        "profile=staged\nimage=0x48000000..0x48010000\n\
         _stack_bottom.._stack_top=0x40800000..0x40802000\ninterrupt-handlers=sram,rom\nresult=PASS\n"
    );
    placement.image = None;
    placement.ranges.clear();
    placement.interrupt_handlers = None;
    placement.text = Some(Span { start: 1, end: 2 });
    assert_eq!(
        placement.render(),
        "profile=staged\ntext=0x00000001..0x00000002\nresult=PASS\n"
    );
}

#[test]
fn the_loader_prints_its_mapped_segments() {
    assert_eq!(
        BootstrapLoader { mapped_segments: 2 }.render(),
        "bootstrap loader mapped-segments=2 expected=2\nresult=PASS\n"
    );
}

#[test]
fn the_bootstrap_placement_prints_its_bytes_in_sram() {
    assert_eq!(
        BootstrapPlacement {
            code_bytes: 100,
            constant_bytes: 20,
        }
        .render(),
        "bootstrap cache-off placement: code=100 constants=20 bytes in SRAM\nresult=PASS\n"
    );
}
