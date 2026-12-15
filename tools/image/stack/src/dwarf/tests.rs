use super::locations::{Location, Place};
use super::*;
use crate::tests::at;
use object::write::Object;
use object::{Architecture, BinaryFormat, Endianness, SectionKind};
use oer_portable_address_space::{Displacement, Offset};
use oer_tools_analysis_riscv_model::Callee;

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
fn expr(bytes: &[u8]) -> Attr {
    let mut data = Vec::new();
    uleb(&mut data, bytes.len() as u64);
    data.extend_from_slice(bytes);
    (gimli::DW_AT_location, gimli::DW_FORM_exprloc, data)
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
    fn function(&mut self, start: u32, end: u32) -> usize {
        self.die(gimli::DW_TAG_subprogram, true, &range(start, end))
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

/// Every fixture PC asked: no location of the fixtures' code is filtered.
fn every_pc() -> LocationQueries {
    LocationQueries::asking(&(0..0x1000).map(at).collect::<Vec<_>>())
}

/// [`read_fixture`] with the locations [`every_pc`] asks for.
fn read_typed(elf: &Arc<[u8]>) -> (Dwarf, TypeFacts) {
    let (dwarf, mut types) = read_fixture(elf);
    read_locations(&mut types, &every_pc(), &mut Work::new(u64::MAX)).unwrap();
    (dwarf, types)
}

#[test]
fn common_pass_collects_register_parameters_stack_locals_and_pointer_values() {
    let mut fixture = Fixture::new();
    let ty = fixture.ty("word");
    fixture.function(100, 200);
    let parameter = fixture.die(
        gimli::DW_TAG_formal_parameter,
        false,
        &[reference_attr(gimli::DW_AT_type, ty), expr(&[0x5a])],
    ); // reg10
    let local = fixture.die(
        gimli::DW_TAG_variable,
        false,
        &[reference_attr(gimli::DW_AT_type, ty), expr(&[0x72, 36])],
    ); // breg2+36
    let pointer = fixture.die(
        gimli::DW_TAG_variable,
        false,
        &[
            reference_attr(gimli::DW_AT_type, ty),
            expr(&[0x73, 8, 0x9f]),
        ],
    ); // breg3+8; stack_value
    fixture.end();
    let elf = fixture.finish();
    let (_, standard) = read_fixture(&elf);
    let (_, mut typed) = read_typed(&elf);
    assert!(standard.locations.is_none());
    let locals = typed.locations.take().unwrap();
    assert_eq!(
        format!("{standard:?}"),
        format!("{typed:?}"),
        "common type/signature/global facts are identical"
    );
    for (register, owner, place) in [
        (10, parameter, Place::Register(10)),
        (2, local, Place::Memory(2, Displacement::new(36))),
        (3, pointer, Place::Pointer(3, Displacement::new(8))),
    ] {
        let location = locals.registers[&register][0];
        assert_eq!(
            (location.start, location.end, location.owner),
            (at(100), at(200), owner)
        );
        assert_eq!(
            (location.offset, location.bytes, location.place),
            (Offset::new(0), None, place)
        );
        assert_eq!(locals.variable_type(owner), Some(ty));
    }
}

#[test]
fn independent_missing_and_unsupported_pieces_keep_object_byte_offsets() {
    let mut fixture = Fixture::new();
    let ty = fixture.ty("aggregate");
    fixture.function(100, 200);
    fixture.die(
        gimli::DW_TAG_variable,
        false,
        &[
            reference_attr(gimli::DW_AT_type, ty),
            // reg10, missing 4 bytes, unsupported reg11 arithmetic, stack piece.
            expr(&[
                0x5a, 0x93, 4, 0x93, 4, 0x5b, 0x23, 1, 0x93, 4, 0x72, 36, 0x93, 4,
            ]),
        ],
    );
    // A non-byte bit piece stops subsequent offsets, retaining prior pieces.
    fixture.die(
        gimli::DW_TAG_formal_parameter,
        false,
        &[
            reference_attr(gimli::DW_AT_type, ty),
            expr(&[0x5c, 0x93, 4, 0x5d, 0x9d, 7, 1, 0x5e, 0x93, 4]),
        ],
    );
    // Unsupported expression/register produces no known location.
    fixture.die(
        gimli::DW_TAG_variable,
        false,
        &[
            reference_attr(gimli::DW_AT_type, ty),
            expr(&[0x03, 0, 0x20, 0, 0]),
        ],
    );
    fixture.die(
        gimli::DW_TAG_variable,
        false,
        &[reference_attr(gimli::DW_AT_type, ty), expr(&[0x90, 32])],
    );
    fixture.end();
    let (_, types) = read_typed(&fixture.finish());
    let locals = types.locations.unwrap();
    assert_eq!(locals.registers.len(), 3);
    assert_eq!(
        (
            locals.registers[&10][0].offset,
            locals.registers[&10][0].bytes
        ),
        (Offset::new(0), Some(Offset::WORD))
    );
    assert_eq!(
        (
            locals.registers[&2][0].offset,
            locals.registers[&2][0].bytes
        ),
        (Offset::new(12), Some(Offset::WORD))
    );
    assert_eq!(locals.registers[&12][0].offset, Offset::new(0));
    assert!(!locals.registers.contains_key(&11));
    assert!(!locals.registers.contains_key(&13));
    assert!(!locals.registers.contains_key(&14));
}

#[test]
fn lexical_ranges_and_location_lists_preserve_gaps_and_explicit_start_scope() {
    let mut fixture = Fixture::new();
    let ty = fixture.ty("word");
    fixture.function(100, 200);
    for (start, end) in [(110_u32, 120_u32), (140, 150), (0, 0)] {
        fixture.ranges.extend_from_slice(&start.to_le_bytes());
        fixture.ranges.extend_from_slice(&end.to_le_bytes());
    }
    fixture.die(
        gimli::DW_TAG_lexical_block,
        true,
        &[number(gimli::DW_AT_ranges, gimli::DW_FORM_sec_offset, 0)],
    );
    fixture.die(
        gimli::DW_TAG_formal_parameter,
        false,
        &[reference_attr(gimli::DW_AT_type, ty), expr(&[0x5a])],
    );
    fixture.die(
        gimli::DW_TAG_variable,
        false,
        &[
            reference_attr(gimli::DW_AT_type, ty),
            expr(&[0x5b]),
            number(gimli::DW_AT_start_scope, gimli::DW_FORM_data4, 1),
        ],
    );
    fixture.end();
    for (start, end) in [(112_u32, 115_u32), (145, 148)] {
        fixture.loc.extend_from_slice(&start.to_le_bytes());
        fixture.loc.extend_from_slice(&end.to_le_bytes());
        fixture.loc.extend_from_slice(&1_u16.to_le_bytes());
        fixture.loc.push(0x5c); // reg12
    }
    fixture.loc.extend_from_slice(&[0; 8]);
    fixture.die(
        gimli::DW_TAG_variable,
        false,
        &[
            reference_attr(gimli::DW_AT_type, ty),
            number(gimli::DW_AT_location, gimli::DW_FORM_sec_offset, 0),
        ],
    );
    fixture.end();
    let (_, types) = read_typed(&fixture.finish());
    let locals = types.locations.unwrap();
    let ranges = |register| {
        locals.registers[&register]
            .iter()
            .map(|location| (location.start.get(), location.end.get()))
            .collect::<Vec<_>>()
    };
    assert_eq!(ranges(10), [(110, 120), (140, 150)]);
    assert_eq!(ranges(12), [(112, 115), (145, 148)]);
    assert!(
        !locals.registers.contains_key(&11),
        "start_scope expressions are not extended to the containing scope"
    );
    for pc in [109, 120, 130, 150] {
        assert!(
            !locals.registers[&10]
                .iter()
                .any(|location| location.start <= at(pc) && pc < location.end.get())
        );
    }
}

#[test]
fn local_types_follow_origins_and_specifications_without_inheriting_locations() {
    let mut fixture = Fixture::new();
    let origin_ty = fixture.ty("origin");
    let own_ty = fixture.ty("own");
    let abstract_ = fixture.die(
        gimli::DW_TAG_variable,
        false,
        &[reference_attr(gimli::DW_AT_type, origin_ty), expr(&[0x5e])],
    );
    let specification = fixture.die(
        gimli::DW_TAG_formal_parameter,
        false,
        &[reference_attr(gimli::DW_AT_type, own_ty)],
    );
    fixture.function(100, 200);
    let origin = fixture.die(
        gimli::DW_TAG_variable,
        false,
        &[
            reference_attr(gimli::DW_AT_abstract_origin, abstract_),
            expr(&[0x5a]),
        ],
    );
    let specified = fixture.die(
        gimli::DW_TAG_formal_parameter,
        false,
        &[
            reference_attr(gimli::DW_AT_specification, specification),
            expr(&[0x5b]),
        ],
    );
    let own = fixture.die(
        gimli::DW_TAG_variable,
        false,
        &[
            reference_attr(gimli::DW_AT_abstract_origin, abstract_),
            reference_attr(gimli::DW_AT_type, own_ty),
            expr(&[0x5c]),
        ],
    );
    let preferred = fixture.die(
        gimli::DW_TAG_variable,
        false,
        &[
            reference_attr(gimli::DW_AT_abstract_origin, abstract_),
            reference_attr(gimli::DW_AT_specification, specification),
            expr(&[0x5d]),
        ],
    );
    fixture.die(
        gimli::DW_TAG_variable,
        false,
        &[reference_attr(gimli::DW_AT_abstract_origin, abstract_)],
    );
    let invalid_origin = fixture.die(
        gimli::DW_TAG_variable,
        false,
        &[
            number(gimli::DW_AT_abstract_origin, gimli::DW_FORM_data4, 1),
            reference_attr(gimli::DW_AT_specification, specification),
            expr(&[0x5f]),
        ],
    );
    let cycle = fixture.info.len();
    fixture.die(
        gimli::DW_TAG_variable,
        false,
        &[
            reference_attr(gimli::DW_AT_abstract_origin, cycle),
            expr(&[0x60]),
        ],
    );
    fixture.end();
    let (_, types) = read_typed(&fixture.finish());
    let locals = types.locations.unwrap();
    assert_eq!(locals.variable_type(origin), Some(origin_ty));
    assert_eq!(locals.variable_type(specified), Some(own_ty));
    assert_eq!(locals.variable_type(own), Some(own_ty));
    assert_eq!(locals.variable_type(preferred), Some(origin_ty));
    assert_eq!(
        locals.variable_type(invalid_origin),
        None,
        "a present but invalid origin does not fall through to specification"
    );
    assert_eq!(
        locals.variable_type(cycle),
        None,
        "reference cycles stay unknown"
    );
    assert!(
        !locals.registers.contains_key(&14),
        "a concrete DIE does not inherit abstract locations"
    );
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
        assert!(
            dwarf.noreturn(Callee::Address(oer_portable_address_space::Address::new(
                pc
            )))
        );
    }
    assert!(
        !dwarf.noreturn(Callee::Address(oer_portable_address_space::Address::new(
            140
        )))
    );
    assert!(
        dwarf.noreturn(Callee::Address(oer_portable_address_space::Address::new(
            160
        )))
    );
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
    assert!(
        dwarf.noreturn(Callee::Address(oer_portable_address_space::Address::new(
            100
        )))
    );
    for pc in [120, 140, 160, 180, 200, 220, 240, 260] {
        assert!(
            !dwarf.noreturn(Callee::Address(oer_portable_address_space::Address::new(
                pc
            ))),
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

fn local_image(start: u32, register: u8, count: usize) -> Arc<[u8]> {
    let mut fixture = Fixture::new();
    let ty = fixture.ty("word");
    fixture.function(start, start + 16);
    for _ in 0..count {
        fixture.die(
            gimli::DW_TAG_formal_parameter,
            false,
            &[
                reference_attr(gimli::DW_AT_type, ty),
                expr(&[0x50 + register]),
            ],
        );
    }
    fixture.end();
    fixture.finish()
}

#[test]
fn local_metadata_of_two_elfs_with_identical_die_offsets_is_independent() {
    let main = local_image(100, 10, 1);
    let companion = local_image(500, 11, 1);
    let (_, a) = read_typed(&main);
    let (_, b) = read_typed(&companion);
    let a = a.locations.unwrap();
    let b = b.locations.unwrap();
    assert_eq!(
        a.variables, b.variables,
        "DIE identities intentionally collide across files"
    );
    assert_eq!(
        (a.registers[&10][0].start, a.registers[&10][0].end),
        (at(100), at(116))
    );
    assert_eq!(
        (b.registers[&11][0].start, b.registers[&11][0].end),
        (at(500), at(516))
    );
    assert!(!a.registers.contains_key(&11));
    assert!(!b.registers.contains_key(&10));
}

#[test]
fn read_locations_obey_the_work_limit() {
    let elf = local_image(100, 10, 64);
    let queries = every_pc();
    let (_, mut types) = read_fixture(&elf);
    let mut control = Work::new(u64::MAX);
    read_locations(&mut types, &queries, &mut control).unwrap();
    assert_eq!(types.locations.as_ref().unwrap().registers[&10].len(), 64);
    let work = control.spent();
    assert!(work > 0);
    let (_, mut types) = read_fixture(&elf);
    let mut control = Work::new(work - 1);
    let error = read_locations(&mut types, &queries, &mut control)
        .expect_err("requested locations cannot silently fall back");
    assert_eq!(error.code, ErrorCode::ResourceLimited);
    assert!(types.locations.is_none(), "a refused read keeps nothing");
}

#[test]
fn the_type_read_does_not_decode_parameter_locations_and_the_location_read_does() {
    let mut fixture = Fixture::new();
    let ty = fixture.ty("word");
    fixture.function(100, 200);
    // An incomplete breg instruction is malformed rather than a supported
    // location. The type reader has no reason to decode it.
    fixture.die(
        gimli::DW_TAG_formal_parameter,
        false,
        &[reference_attr(gimli::DW_AT_type, ty), expr(&[0x72])],
    );
    fixture.end();
    let elf = fixture.finish();
    let (_, mut types) = read_fixture(&elf);
    // Asking nothing filters every location, but each is still decoded.
    let error = read_locations(
        &mut types,
        &LocationQueries::asking(&[]),
        &mut Work::new(u64::MAX),
    )
    .err()
    .unwrap();
    assert_eq!(error.code, ErrorCode::Integrity);
}

#[test]
fn a_second_location_read_is_refused() {
    let (_, mut types) = read_typed(&local_image(100, 10, 1));
    let error = read_locations(&mut types, &every_pc(), &mut Work::new(u64::MAX))
        .err()
        .unwrap();
    assert_eq!(error.code, ErrorCode::Incompatible);
    assert_eq!(types.locations.unwrap().registers[&10].len(), 1);
}

fn located(start: u32, end: u32, bytes: Option<u32>, place: Place) -> Location {
    Location {
        start: at(start),
        end: at(end),
        owner: 0,
        offset: Offset::new(0),
        bytes: bytes.map(Offset::new),
        place,
    }
}

#[test]
fn a_point_keeps_every_place_whose_half_open_range_contains_it() {
    let queries = LocationQueries::asking(&[at(19), at(10), at(10)]);
    for place in [
        Place::Register(10),
        Place::Memory(2, Displacement::new(8)),
        Place::Pointer(3, Displacement::new(4)),
    ] {
        for bytes in [None, Some(1), Some(4), Some(1664)] {
            assert!(queries.keeps(&located(10, 20, bytes, place)));
            assert!(queries.keeps(&located(19, 21, bytes, place)));
            assert!(
                !queries.keeps(&located(20, 30, bytes, place)),
                "end is exclusive"
            );
            assert!(!queries.keeps(&located(0, 10, bytes, place)));
            assert!(!queries.keeps(&located(11, 19, bytes, place)));
        }
    }
}
