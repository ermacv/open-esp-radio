use super::*;
use crate::tests::at;
use object::write::Object;
use object::{Architecture, BinaryFormat, Endianness, SectionKind};
use oer_analysis_riscv_model::Callee;

/// Tiny DWARF4 fixtures. Attribute values are already encoded in their
/// declared forms; the production reader still parses every section/DIE.
struct Fixture {
    info: Vec<u8>,
    abbrev: Vec<u8>,
    codes: u64,
    loc: Vec<u8>,
    ranges: Vec<u8>,
}
fn uleb(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        out.push(byte | if value == 0 { 0 } else { 0x80 });
        if value == 0 {
            break;
        }
    }
}
type Attr = (gimli::DwAt, gimli::DwForm, Vec<u8>);
fn number(name: gimli::DwAt, form: gimli::DwForm, value: u32) -> Attr {
    (name, form, value.to_le_bytes().to_vec())
}
fn reference_attr(name: gimli::DwAt, value: usize) -> Attr {
    number(name, gimli::DW_FORM_ref4, value as u32)
}
fn string(name: gimli::DwAt, value: &str) -> Attr {
    let mut bytes = value.as_bytes().to_vec();
    bytes.push(0);
    (name, gimli::DW_FORM_string, bytes)
}
fn flag(name: gimli::DwAt, value: bool) -> Attr {
    (name, gimli::DW_FORM_flag, vec![u8::from(value)])
}
fn range(start: u32, end: u32) -> [Attr; 2] {
    [
        number(gimli::DW_AT_low_pc, gimli::DW_FORM_addr, start),
        number(gimli::DW_AT_high_pc, gimli::DW_FORM_data4, end - start),
    ]
}
impl Fixture {
    fn new() -> Self {
        let mut info = vec![0; 4];
        info.extend_from_slice(&4_u16.to_le_bytes());
        info.extend_from_slice(&0_u32.to_le_bytes());
        info.push(4);
        let mut fixture = Self {
            info,
            abbrev: Vec::new(),
            codes: 0,
            loc: Vec::new(),
            ranges: Vec::new(),
        };
        fixture.die(gimli::DW_TAG_compile_unit, true, &range(0, 0x10000));
        fixture
    }
    fn die(&mut self, tag: gimli::DwTag, children: bool, attrs: &[Attr]) -> usize {
        self.codes += 1;
        uleb(&mut self.abbrev, self.codes);
        uleb(&mut self.abbrev, u64::from(tag.0));
        self.abbrev.push(u8::from(children));
        for (name, form, _) in attrs {
            uleb(&mut self.abbrev, u64::from(name.0));
            uleb(&mut self.abbrev, u64::from(form.0));
        }
        self.abbrev.extend_from_slice(&[0, 0]);
        let offset = self.info.len();
        uleb(&mut self.info, self.codes);
        for (_, _, data) in attrs {
            self.info.extend_from_slice(data);
        }
        offset
    }
    fn end(&mut self) {
        self.info.push(0);
    }
    fn ty(&mut self, name: &str) -> usize {
        self.die(
            gimli::DW_TAG_base_type,
            false,
            &[
                string(gimli::DW_AT_name, name),
                number(gimli::DW_AT_byte_size, gimli::DW_FORM_data4, 4),
            ],
        )
    }
    fn finish(mut self) -> Arc<[u8]> {
        self.end();
        let length = (self.info.len() - 4) as u32;
        self.info[..4].copy_from_slice(&length.to_le_bytes());
        self.abbrev.push(0);
        let mut object = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
        for (name, bytes) in [
            (".debug_info", self.info),
            (".debug_abbrev", self.abbrev),
            (".debug_loc", self.loc),
            (".debug_ranges", self.ranges),
        ] {
            let section =
                object.add_section(Vec::new(), name.as_bytes().to_vec(), SectionKind::Debug);
            object.append_section_data(section, &bytes, 1);
        }
        // A link of it at zero: a static executable.
        let mut bytes = object.write().unwrap();
        bytes[16..18].copy_from_slice(&2u16.to_le_bytes());
        Arc::from(bytes)
    }
}
fn read_fixture(elf: &Arc<[u8]>) -> (Dwarf, TypeFacts) {
    read(elf, &mut Work::new(u64::MAX)).unwrap()
}

#[test]
fn noreturn_inherits_origins_and_specifications_but_conflicts_stay_false() {
    let mut fixture = Fixture::new();
    let abstract_ = fixture.die(
        gimli::DW_TAG_subprogram,
        false,
        &[flag(gimli::DW_AT_noreturn, true)],
    );
    for (pc, attribute) in [
        (100, gimli::DW_AT_abstract_origin),
        (120, gimli::DW_AT_specification),
    ] {
        let mut attrs = range(pc, pc + 4).to_vec();
        attrs.push(reference_attr(attribute, abstract_));
        fixture.die(gimli::DW_TAG_subprogram, false, &attrs);
    }
    for proof in [Some(true), None, Some(false)] {
        let mut attrs = range(140, 144).to_vec();
        if let Some(proof) = proof {
            attrs.push(flag(gimli::DW_AT_noreturn, proof));
        }
        fixture.die(gimli::DW_TAG_subprogram, false, &attrs);
    }
    let mut attrs = range(160, 164).to_vec();
    attrs.push(flag(gimli::DW_AT_noreturn, true));
    fixture.die(gimli::DW_TAG_subprogram, false, &attrs);
    let elf = fixture.finish();
    let (dwarf, _) = read_fixture(&elf);
    for pc in [100, 120] {
        assert!(dwarf.noreturn(Callee::Address(
            oer_portable_values_address_space::Address::new(pc)
        )));
    }
    assert!(!dwarf.noreturn(Callee::Address(
        oer_portable_values_address_space::Address::new(140)
    )));
    assert!(dwarf.noreturn(Callee::Address(
        oer_portable_values_address_space::Address::new(160)
    )));
}

#[test]
fn noreturn_uses_the_nearest_flag_and_rejects_broken_or_cyclic_inheritance() {
    let mut fixture = Fixture::new();
    let declaration = fixture.die(
        gimli::DW_TAG_subprogram,
        false,
        &[flag(gimli::DW_AT_noreturn, true)],
    );
    let abstract_ = fixture.die(
        gimli::DW_TAG_subprogram,
        false,
        &[reference_attr(gimli::DW_AT_specification, declaration)],
    );
    let cycle = fixture.info.len();
    fixture.die(
        gimli::DW_TAG_subprogram,
        false,
        &[reference_attr(gimli::DW_AT_abstract_origin, cycle)],
    );
    let wrong_tag = fixture.ty("not a subprogram");
    for (pc, extra) in [
        (
            100,
            vec![reference_attr(gimli::DW_AT_abstract_origin, abstract_)],
        ),
        (
            120,
            vec![
                reference_attr(gimli::DW_AT_specification, declaration),
                flag(gimli::DW_AT_noreturn, false),
            ],
        ),
        (
            140,
            vec![
                reference_attr(gimli::DW_AT_specification, declaration),
                number(gimli::DW_AT_noreturn, gimli::DW_FORM_data4, 1),
            ],
        ),
        (160, vec![reference_attr(gimli::DW_AT_specification, cycle)]),
        (
            180,
            vec![reference_attr(gimli::DW_AT_specification, 0xffff)],
        ),
        (
            200,
            vec![reference_attr(gimli::DW_AT_specification, wrong_tag)],
        ),
        (
            220,
            vec![
                reference_attr(gimli::DW_AT_abstract_origin, 0xffff),
                reference_attr(gimli::DW_AT_specification, declaration),
            ],
        ),
        (
            240,
            vec![
                number(gimli::DW_AT_abstract_origin, gimli::DW_FORM_data4, 1),
                reference_attr(gimli::DW_AT_specification, declaration),
            ],
        ),
        (260, vec![]),
    ] {
        let mut attrs = range(pc, pc + 4).to_vec();
        attrs.extend(extra);
        fixture.die(gimli::DW_TAG_subprogram, false, &attrs);
    }
    let elf = fixture.finish();
    let (dwarf, _) = read_fixture(&elf);
    assert!(dwarf.noreturn(Callee::Address(
        oer_portable_values_address_space::Address::new(100)
    )));
    for pc in [120, 140, 160, 180, 200, 220, 240, 260] {
        assert!(
            !dwarf.noreturn(Callee::Address(
                oer_portable_values_address_space::Address::new(pc)
            )),
            "PC {pc}"
        );
    }
}

#[test]
fn a_return_follows_origins_and_specifications_and_says_unknown_where_dwarf_does_not() {
    let mut fixture = Fixture::new();
    let raw_waker = fixture.ty("RawWaker");
    let declaration = fixture.die(
        gimli::DW_TAG_subprogram,
        false,
        &[reference_attr(gimli::DW_AT_type, raw_waker)],
    );
    let abstract_ = fixture.die(
        gimli::DW_TAG_subprogram,
        false,
        &[reference_attr(gimli::DW_AT_specification, declaration)],
    );
    let concrete = |fixture: &mut Fixture, pc: u32, extra: &[Attr]| {
        let mut attrs = range(pc, pc + 4).to_vec();
        attrs.extend_from_slice(extra);
        fixture.die(gimli::DW_TAG_subprogram, false, &attrs);
    };
    // An out-of-line copy of an inlined function: abstract origin, then
    // specification.
    concrete(
        &mut fixture,
        100,
        &[reference_attr(gimli::DW_AT_abstract_origin, abstract_)],
    );
    concrete(
        &mut fixture,
        120,
        &[reference_attr(gimli::DW_AT_specification, declaration)],
    );
    concrete(
        &mut fixture,
        140,
        &[reference_attr(gimli::DW_AT_type, raw_waker)],
    );
    // No return type in a unit that describes types: nothing.
    concrete(&mut fixture, 160, &[]);
    // A present origin that names no entry does not fall through.
    concrete(
        &mut fixture,
        180,
        &[
            number(gimli::DW_AT_abstract_origin, gimli::DW_FORM_data4, 1),
            reference_attr(gimli::DW_AT_specification, declaration),
        ],
    );
    let cycle = fixture.info.len();
    concrete(
        &mut fixture,
        200,
        &[reference_attr(gimli::DW_AT_abstract_origin, cycle)],
    );
    // Two descriptions of one entry that disagree.
    concrete(
        &mut fixture,
        220,
        &[reference_attr(gimli::DW_AT_type, raw_waker)],
    );
    concrete(&mut fixture, 220, &[]);
    let (dwarf, _) = read_fixture(&fixture.finish());
    for pc in [100, 120, 140] {
        assert_eq!(dwarf.returned(at(pc)), Returned::Type("RawWaker"), "{pc}");
    }
    assert_eq!(dwarf.returned(at(160)), Returned::Nothing);
    for pc in [180, 200, 220, 240] {
        assert_eq!(dwarf.returned(at(pc)), Returned::Unknown, "{pc}");
    }
    // A unit with line tables only describes no type: its functions'
    // returns are unknown.
    let mut untyped = Fixture::new();
    concrete(&mut untyped, 100, &[]);
    let (dwarf, _) = read_fixture(&untyped.finish());
    assert_eq!(dwarf.returned(at(100)), Returned::Unknown);
}
