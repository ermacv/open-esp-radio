//! A field's named values rendered as its dictionary, and the field typed
//! with it: what the text says and what it refuses.

use std::collections::BTreeMap;

use oer_portable_bounded::{Index, Length};

use super::{push_field, render_dictionary};
use crate::chip_model::Value;

fn value(name: &str, code: u32, sources: &[&str]) -> Value {
    Value {
        name: name.to_owned(),
        value: code,
        sources: sources.iter().map(|source| (*source).to_owned()).collect(),
        description: None,
    }
}

fn dictionary(values: &[Value]) -> Result<String, super::Error> {
    let mut output = String::new();
    render_dictionary(
        &mut output,
        ("BBPLL.RATE.RATE", "RATE"),
        values,
        &["SRC_FIELD".to_owned()],
        ("Rate", 2),
    )?;
    Ok(output)
}

#[test]
fn a_field_s_values_are_an_enum_whose_codes_are_built_in_const_blocks() {
    let output = dictionary(&[value("HIGH", 0, &[]), value("LOW", 2, &["SRC_VALUE"])])
        .expect("the values render");
    assert!(output.contains("pub enum Rate {"), "{output}");
    assert!(
        output.contains("/// Code 0. SOURCE: SRC_FIELD.\nHigh,"),
        "{output}"
    );
    assert!(
        output.contains("/// Code 2. SOURCE: SRC_VALUE.\nLow,"),
        "{output}"
    );
    assert!(
        output.contains(
            "impl oer_chips_family_registers_byte_registers::Dictionary for Rate {\nconst WIDTH: u8 = 2;"
        ),
        "{output}"
    );
    assert!(
        output.contains(
            "Self::Low => const {\nmatch oer_chips_family_registers_byte_registers::Code::new(2)"
        ),
        "{output}"
    );
    // No second form: no code stands beside the enum as a bare byte.
    assert!(
        !output
            .lines()
            .any(|line| line.starts_with("pub const ") && !line.starts_with("pub const fn ")),
        "{output}"
    );
}

#[test]
fn two_values_of_one_variant_are_refused() {
    let error = dictionary(&[value("HIGH", 0, &[]), value("high", 1, &[])])
        .expect_err("the variant is named twice");
    assert_eq!(error.entity, "BBPLL.RATE.RATE");
    assert!(error.reason.contains("`High`"), "{error}");
}

#[test]
fn a_value_that_names_no_variant_is_refused() {
    let error = dictionary(&[value("2X", 0, &[])]).expect_err("a digit starts it");
    assert!(error.reason.contains("`2X`"), "{error}");
}

#[test]
fn a_field_with_a_dictionary_is_typed_with_it_and_one_without_is_not() {
    let place = (
        Index::<32>::new(2).expect("an index"),
        Length::<32>::new(2).expect("a length"),
    );
    let mut output = String::new();
    let mut seen = BTreeMap::new();
    push_field(
        &mut output,
        &mut seen,
        "BBPLL.RATE.RATE",
        "RATE",
        "SOURCE: SRC_FIELD.",
        ("Address::new(0x66, 0x4)", place),
        Some("Rate"),
    )
    .expect("the field renders");
    push_field(
        &mut output,
        &mut seen,
        "BBPLL.RATE.OTHER",
        "OTHER",
        "SOURCE: SRC_FIELD.",
        ("Address::new(0x66, 0x4)", place),
        None,
    )
    .expect("the field renders");
    assert!(
        output.contains(
            "pub const RATE: Field<Rate> = match <Field>::new(Address::new(0x66, 0x4), 3, 2)"
        ),
        "{output}"
    );
    assert!(
        output.contains("Some(field) => match field.typed() {"),
        "{output}"
    );
    assert!(
        output
            .contains("pub const OTHER: Field = match <Field>::new(Address::new(0x66, 0x4), 3, 2)"),
        "{output}"
    );
}
