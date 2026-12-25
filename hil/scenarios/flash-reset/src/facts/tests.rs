use oer_build_registers_model::synthetic;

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

/// The board's own line (HW_S31_FLASH_RESET_WORDS_20261221), and each word of it that would
/// tell of another end.
#[test]
fn only_a_load_s_access_fault_at_the_address_read_is_the_expected_end() {
    const LINE: &str = "device: OPEN_RADIO_HIL runtime=EXCEPTION boot=previous hart=0 \
         mcause=38000005 mepc=50016624 mtval=40008000 ra=50017fd4 mscratch=50021280";
    let ended = |lines: &[&str]| {
        let lines = lines
            .iter()
            .map(|&line| line.to_owned())
            .collect::<Vec<_>>();
        ended_by_the_load(&lines, 0x4000_8000)
    };
    assert_eq!(ended(&["device: text: OER_BOOT", LINE]), Ok(()));
    for other in [
        LINE.replace("38000005", "38000007"),
        LINE.replace("38000005", "b8000005"),
        LINE.replace("40008000", "40000000"),
        LINE.replace("EXCEPTION", "PANIC"),
        LINE.replace("mcause=38000005 ", ""),
    ] {
        assert!(ended(&[&other]).is_err(), "{other}");
    }
    assert!(ended(&[]).is_err(), "an end without a word");
    assert!(ended(&[LINE, LINE]).is_err(), "two ends");
}
