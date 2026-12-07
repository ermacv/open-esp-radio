use oer_tools_analysis_blobray_domain::{ArgumentValue, UnknownCause};

#[test]
fn argument_values_keep_their_exact_spelling() {
    let values = [
        ArgumentValue::Constant { value: 0x67 },
        ArgumentValue::Constant { value: 1 },
        ArgumentValue::EntryArgument { index: 0 },
        ArgumentValue::Alternatives {
            values: vec![
                ArgumentValue::Constant { value: 4 },
                ArgumentValue::Constant { value: 5 },
            ],
        },
        ArgumentValue::Symbol {
            name: b"dev_param".to_vec(),
            addend: 0xef,
        },
        ArgumentValue::Unknown {
            cause: UnknownCause::NoValue,
        },
        ArgumentValue::Unknown {
            cause: UnknownCause::Load,
        },
        ArgumentValue::Unknown {
            cause: UnknownCause::CallResult { callsite: 0x24 },
        },
        ArgumentValue::Unknown {
            cause: UnknownCause::Arithmetic,
        },
    ];
    assert_eq!(
        values.iter().map(super::human).collect::<Vec<_>>(),
        [
            "0x67",
            "0x1",
            "arg0",
            "one-of{0x4 | 0x5}",
            "dev_param+0xef",
            "?",
            "?load",
            "?result@0x24",
            "?arithmetic"
        ]
    );
}
