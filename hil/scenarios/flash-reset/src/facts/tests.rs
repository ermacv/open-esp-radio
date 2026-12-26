use oer_build_registers_model::synthetic;
use oer_hil_host_harness::SaidLine;

use super::*;

const fn word(reader: &'static str, index: Option<u8>) -> WordName {
    WordName { reader, index }
}

/// The registers of the synthetic chip's radio: `RAD_CONFIG` resets to 0x80000, of
/// `RAD_COMMAND` bit 24 is set, `RAD_SLOT%s` has four elements and `RAD_ENABLE` no reset.
fn radio() -> Vec<Register> {
    let none: [(&str, &str, &str); 0] = [];
    let (model, _) = synthetic::edited(&none)
        .and_then(|fs| synthetic::load(&fs))
        .expect("the synthetic chip loads");
    registers(&model, "RADIO0").expect("the radio is there")
}

#[test]
fn the_facts_registers_carry_their_readers_names() {
    let radio = radio();
    let slots = radio
        .iter()
        .filter(|register| register.name == "slot")
        .map(|register| register.index)
        .collect::<Vec<_>>();
    assert_eq!(slots, [0, 1, 2, 3]);
    let config = radio.iter().find(|register| register.name == "config");
    assert_eq!(
        config.and_then(|register| register.reset),
        Some(Reset {
            value: 0x0008_0000,
            known: u32::MAX
        })
    );
}

#[test]
fn an_instance_that_is_not_there_is_named() {
    let none: [(&str, &str, &str); 0] = [];
    let (model, _) = synthetic::edited(&none)
        .and_then(|fs| synthetic::load(&fs))
        .expect("the synthetic chip loads");
    assert!(registers(&model, "SPI9").is_err_and(|error| error.contains("SPI9")));
}

#[test]
fn a_word_is_compared_in_the_bits_the_facts_tell() {
    let register = |name: &str, index, reset| Register {
        name: name.to_owned(),
        index,
        reset,
        fields: Vec::new(),
    };
    let told = |value| Some(Reset { value, known: 0xff });
    let facts = [
        register("ctrl", 0, told(0x12)),
        register("w", 0, told(0x12)),
        register("w", 1, told(0x34)),
        register("opaque", 0, None),
    ];
    let names = [
        word("read_ctrl", None),
        word("read_w", Some(0)),
        word("read_w", Some(1)),
        word("read_opaque", None),
        word("read_gone", None),
    ];
    let mut compared = Compared::default();
    // Bit 8 of the first word is none that the facts tell.
    compared.words(&facts, &names, &[0x112, 0x13, 0x34, 7, 0]);
    assert_eq!(compared.equal, 2);
    assert_eq!(compared.untold, ["OPAQUE"]);
    let [first, gone] = compared.differ.as_slice() else {
        panic!("{compared:?}");
    };
    assert!(first.starts_with("W[0] 0x00000013"), "{first}");
    assert!(gone.starts_with("GONE"), "{gone}");

    let mut short = Compared::default();
    short.words(&facts, &names, &[0x12]);
    assert_eq!(short.equal, 1);
    assert_eq!(short.differ, ["1 words read of 5"]);
}

#[test]
fn a_word_read_by_its_fields_is_compared_field_by_field() {
    let radio = radio();
    let config = radio
        .iter()
        .find(|register| register.name == "config")
        .expect("the register is there");
    let lanes = config
        .fields
        .iter()
        .map(|field| {
            let value = (0x0008_0000_u32 >> field.low) & field.mask;
            (field.name.as_str(), value)
        })
        .collect::<Vec<_>>();
    let mut compared = Compared::default();
    compared.fields(&radio, "config", &lanes);
    assert_eq!((compared.equal, compared.differ.len()), (lanes.len(), 0));

    let mut other = lanes.clone();
    for (_, value) in &mut other {
        *value ^= 1;
    }
    other.push(("NONE", 0));
    let mut compared = Compared::default();
    compared.fields(&radio, "config", &other);
    assert_eq!((compared.equal, compared.differ.len()), (0, other.len()));
}

/// What the board said by itself (HW_S31_FLASH_RESET_WORDS_20261221), and each value of it that
/// would tell of another end.
#[test]
fn only_a_load_s_access_fault_at_the_address_read_is_the_expected_end() {
    let line = |format: &str, values: &[u64]| LineShown {
        shown: String::new(),
        said: Some(SaidLine {
            format: format.to_owned(),
            values: values.iter().copied().map(SaidValue::Number).collect(),
        }),
    };
    let format = format!("{EXCEPTION}ra={{}}");
    let exception = |cause, at| line(&format, &[7, 0, cause, 0x5001_6624, at, 0x5001_7fd4]);
    let ended = |lines: &[LineShown]| ended_by_the_load(lines, 0x4000_8000);
    let fault = exception(0x3800_0005, 0x4000_8000);
    let text = LineShown {
        shown: "OER_BOOT".to_owned(),
        said: None,
    };
    assert_eq!(ended(&[text, fault.clone()]), Ok(()));
    for other in [
        exception(0x3800_0007, 0x4000_8000),
        exception(0xb800_0005, 0x4000_8000),
        exception(0x3800_0005, 0x4000_0000),
        line(
            "start {} ended by a panic",
            &[7, 0, 0x3800_0005, 0, 0x4000_8000],
        ),
        line(&format, &[7, 0, 0x3800_0005]),
    ] {
        assert!(ended(std::slice::from_ref(&other)).is_err(), "{other:?}");
    }
    assert!(ended(&[]).is_err(), "an end without a word");
    assert!(ended(&[fault.clone(), fault]).is_err(), "two ends");
}
