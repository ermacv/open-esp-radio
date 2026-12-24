use super::*;

const ENTRY: u32 = 0x100;
const TRAP: u32 = 0x200;
const STUB: u32 = 0x300;
const HANDLER: u32 = 0x400;
const SECONDARY: u32 = 0x500;
const FAULT: u32 = 0x600;
const STARTER: u32 = 0x700;
const UNSERVED: u32 = 0x380;
const SLOTS: u32 = 4;

fn root(symbol: &str, kind: RootKind, presence: Presence) -> Root {
    Root {
        symbol: symbol.into(),
        kind,
        presence,
    }
}

/// One of each kind: hart 0's line 1 entry and handler, and hart 1's
/// entries.
fn roots() -> Vec<Root> {
    Vec::from([
        root("entry", RootKind::StageEntry, Presence::Required),
        root("trap", RootKind::ExceptionEntry, Presence::Required),
        root(
            "stub",
            RootKind::VectorEntry { hart: 0, line: 1 },
            Presence::Linked,
        ),
        root(
            "handler",
            RootKind::Handler { hart: 0, line: 1 },
            Presence::Linked,
        ),
        root("unserved", RootKind::UnservedEntry, Presence::Required),
        // Line 2 has no row: neither is linked.
        root(
            "stub2",
            RootKind::VectorEntry { hart: 0, line: 2 },
            Presence::Linked,
        ),
        root(
            "handler2",
            RootKind::Handler { hart: 0, line: 2 },
            Presence::Linked,
        ),
        root(
            "secondary",
            RootKind::SecondaryEntry { hart: 1 },
            Presence::Linked,
        ),
        root(
            "fault",
            RootKind::SecondaryFault { hart: 1 },
            Presence::Linked,
        ),
    ])
}

/// An image that installs every root of [`roots`] where its kind says.
fn installed() -> View {
    let mut functions = BTreeMap::new();
    for (name, start) in [
        ("entry", ENTRY),
        ("trap", TRAP),
        ("stub", STUB),
        ("handler", HANDLER),
        ("unserved", UNSERVED),
        ("secondary", SECONDARY),
        ("fault", FAULT),
        ("starter", STARTER),
    ] {
        functions.insert(name.into(), (at(start), at(start + 0x40)));
    }
    View {
        functions,
        symbols: BTreeMap::from([("bound".into(), at(0x800))]),
        entry: at(ENTRY),
        references: Vec::from([
            // The stage entry installs the trap; the stub calls the handler;
            // the starter writes the secondary entry; the secondary entry
            // installs its fault entry.
            (at(ENTRY + 8), at(TRAP)),
            (at(STUB + 4), at(HANDLER)),
            (at(STARTER + 12), at(SECONDARY)),
            (at(SECONDARY + 16), at(FAULT)),
        ]),
        // Hart 0's line 1 holds the stub (with the CLIC mode bit), its line 2 the entry of
        // the lines without a row.
        vector_words: Vec::from([UNSERVED, STUB | 1, UNSERVED, 0, 0, 0, 0, 0]),
        uses: Vec::new(),
        objects: BTreeMap::new(),
    }
}

fn refusal(view: &View, roots: &[Root], bounds: &[String]) -> String {
    check(view, roots, bounds, SLOTS)
        .expect_err("a refusal")
        .to_string()
}

#[test]
fn every_root_installed_where_its_kind_says_is_checked_with_its_address() {
    let checks = check(&installed(), &roots(), &["bound".into()], SLOTS).expect("checked");
    assert_eq!(checks.roots.len(), roots().len() - 2);
    assert_eq!(checks.address(RootKind::UnservedEntry), Some(at(UNSERVED)));
    assert_eq!(checks.address(RootKind::ExceptionEntry), Some(at(TRAP)));
    assert_eq!(
        checks.address(RootKind::Handler { hart: 0, line: 1 }),
        Some(at(HANDLER))
    );
    assert_eq!(checks.bounds, [("bound".to_owned(), at(0x800))]);
}

#[test]
fn a_required_root_the_image_lacks_refuses_by_name() {
    let mut view = installed();
    view.functions.remove("trap");
    assert!(refusal(&view, &roots(), &[]).contains("`trap` is not a function of the image"));
}

#[test]
fn each_kind_refuses_where_its_installer_does_not_make_it() {
    // The stage entry is not the ELF's entry point.
    let mut view = installed();
    view.entry = at(TRAP);
    assert!(refusal(&view, &roots(), &[]).contains("`entry`"));
    // The trap's address is made, but outside the stage entry.
    let mut view = installed();
    view.references[0].0 = at(STARTER);
    assert!(refusal(&view, &roots(), &[]).contains("`trap`"));
    // The vector table's word names another function.
    let mut view = installed();
    view.vector_words[1] = HANDLER;
    assert!(refusal(&view, &roots(), &[]).contains("`stub`"));
    // The handler is not called by its line's entry.
    let mut view = installed();
    view.references[1].0 = at(ENTRY);
    assert!(refusal(&view, &roots(), &[]).contains("`handler`"));
    // No code makes the secondary entry's address.
    let mut view = installed();
    view.references.remove(2);
    assert!(refusal(&view, &roots(), &[]).contains("`secondary`"));
    // The fault entry is installed outside its hart's entry.
    let mut view = installed();
    view.references[3].0 = at(STARTER);
    assert!(refusal(&view, &roots(), &[]).contains("`fault`"));
}

#[test]
fn a_secondary_harts_entries_are_linked_together_or_not_at_all() {
    // Neither: an image that never starts the hart.
    let mut view = installed();
    view.functions.remove("secondary");
    view.functions.remove("fault");
    let checks = check(&view, &roots(), &[], SLOTS).expect("checked");
    assert_eq!(checks.roots.len(), roots().len() - 4);
    // One without the other refuses.
    let mut view = installed();
    view.functions.remove("fault");
    assert!(refusal(&view, &roots(), &[]).contains("`fault` is missing beside its hart's entry"));
}

#[test]
fn a_line_without_a_row_is_entered_by_the_one_entry_of_such_lines() {
    // Its word names nothing, or another function: line 2's, and line 0's, which no row has.
    for (line, word) in [(2, 0), (2, HANDLER), (0, 0), (0, STUB)] {
        let mut view = installed();
        view.vector_words[line] = word;
        assert!(refusal(&view, &roots(), &[]).contains("`unserved`"));
    }
    // A row's handler without its line's entry, and an entry without its handler.
    let mut view = installed();
    view.functions
        .insert("handler2".into(), (at(FAULT), at(FAULT + 0x40)));
    assert!(refusal(&view, &roots(), &[]).contains("`stub2` is missing beside its handler"));
    let mut view = installed();
    view.functions.remove("handler");
    assert!(refusal(&view, &roots(), &[]).contains("`handler` is missing beside its line's entry"));
}

#[test]
fn a_bound_the_image_lacks_refuses_and_every_failure_is_named() {
    let mut view = installed();
    view.functions.remove("trap");
    let refused = refusal(&view, &roots(), &["absent".into()]);
    assert!(refused.contains("`trap`"));
    assert!(refused.contains("the layout's bound `absent` is not in the image"));
}

#[test]
fn a_vector_entry_is_read_in_its_own_harts_table() {
    const STUB_H1: u32 = 0x340;
    let roots = Vec::from([
        root(
            "stub",
            RootKind::VectorEntry { hart: 0, line: 1 },
            Presence::Required,
        ),
        root(
            "stub_h1",
            RootKind::VectorEntry { hart: 1, line: 1 },
            Presence::Required,
        ),
    ]);
    let mut view = installed();
    view.functions
        .insert("stub_h1".into(), (at(STUB_H1), at(STUB_H1 + 0x40)));
    // Hart 1's table starts at word `SLOTS`: its line 1 is word 5, and the
    // two harts' tables differ there.
    view.vector_words[usize::try_from(SLOTS + 1).expect("a word")] = STUB_H1 | 1;
    let checks = check(&view, &roots, &[], SLOTS).expect("each in its hart's table");
    assert_eq!(
        checks.address(RootKind::VectorEntry { hart: 1, line: 1 }),
        Some(at(STUB_H1))
    );
    // Hart 1's entry in hart 0's word, and hart 0's in hart 1's: both refuse.
    view.vector_words[1] = STUB_H1 | 1;
    view.vector_words[usize::try_from(SLOTS + 1).expect("a word")] = STUB | 1;
    let refused = refusal(&view, &roots, &[]);
    assert!(refused.contains("`stub`"), "{refused}");
    assert!(refused.contains("`stub_h1`"), "{refused}");
}

const ENTERED: u32 = 0x800;
const INSTALL: u32 = 0x900;
const VECTORS: u32 = 0xa00;

fn trap(holder: Option<&str>) -> InstalledTrap {
    InstalledTrap {
        entry: "entered".into(),
        installer: "install".into(),
        holder: holder.map(str::to_owned),
    }
}

/// An image whose `install` makes `entered`'s and `vectors`' addresses,
/// and whose `vectors` holds `entered` twice.
fn installing() -> View {
    let mut view = installed();
    view.functions
        .insert("entered".into(), (at(ENTERED), at(ENTERED + 0x40)));
    view.functions
        .insert("install".into(), (at(INSTALL), at(INSTALL + 0x40)));
    view.objects.insert(
        "vectors".into(),
        (at(VECTORS), Vec::from([ENTERED, ENTERED])),
    );
    view.uses = Vec::from([
        (at(INSTALL + 4), at(VECTORS)),
        (at(INSTALL + 8), at(ENTERED)),
        (at(VECTORS), at(ENTERED)),
        (at(VECTORS + 4), at(ENTERED)),
    ]);
    view
}

fn refused(view: &View, traps: &[InstalledTrap]) -> String {
    check_installed(view, traps)
        .expect_err("a refusal")
        .to_string()
}

#[test]
fn an_installed_trap_held_as_declared_is_checked_with_its_holders_extent() {
    let checked = check_installed(&installing(), &[trap(Some("vectors"))]).expect("checked");
    assert_eq!(
        checked,
        [CheckedTrap {
            entry: at(ENTERED),
            holder: Some((at(VECTORS), at(VECTORS + 8))),
        }]
    );
    // Without a holder, only the installer may make the entry's address.
    let mut view = installing();
    view.uses.retain(|&(made, _)| made < at(VECTORS));
    assert_eq!(
        check_installed(&view, &[trap(None)]).expect("checked")[0].holder,
        None
    );
}

#[test]
fn each_clause_of_an_installed_trap_refuses_by_name() {
    // The entry or the installer is no function.
    let mut view = installing();
    view.functions.remove("install");
    assert!(refused(&view, &[trap(Some("vectors"))]).contains("`install`"));
    // The holder is no object, or holds another word.
    assert!(refused(&installing(), &[trap(Some("absent"))]).contains("`absent`"));
    let mut view = installing();
    view.objects.insert(
        "vectors".into(),
        (at(VECTORS), Vec::from([ENTERED, INSTALL])),
    );
    assert!(refused(&view, &[trap(Some("vectors"))]).contains("`vectors`"));
    // A holder without a size.
    let mut view = installing();
    view.objects
        .insert("vectors".into(), (at(VECTORS), Vec::new()));
    assert!(refused(&view, &[trap(Some("vectors"))]).contains("no size"));
    // The entry's address made outside the installer and the holder.
    let mut view = installing();
    view.uses.push((at(ENTRY + 4), at(ENTERED)));
    assert!(refused(&view, &[trap(Some("vectors"))]).contains("`entered`"));
    // The holder's address made outside the installer, its own words
    // included.
    let mut view = installing();
    view.uses.push((at(VECTORS), at(VECTORS)));
    assert!(refused(&view, &[trap(Some("vectors"))]).contains("`vectors`"));
    // Without a holder, the entry's address in the vectors' words refuses.
    assert!(refused(&installing(), &[trap(None)]).contains("`entered`"));
}

/// A linked RV32 executable on bytes: `.text` at `BASE` with the function
/// `f` (three words) and the object `h` (one word); a linker script's
/// absolute symbol `__bound` equal to `h`'s address; and in `.rela.text`
/// a `PCREL_HI20` at `f` naming `__bound` and one at `f + 4` naming `h`.
fn relocated() -> Vec<u8> {
    use oer_analysis_riscv_program::rv32::R_RISCV_PCREL_HI20;
    const BASE: u32 = 0x1000;
    let (f, h) = (BASE, BASE + 12);
    let auipc = |rd: u32, from: u32, to: u32| {
        (to.wrapping_sub(from).wrapping_add(0x800) & 0xffff_f000) | rd << 7 | 0x17
    };
    let words = [auipc(10, f, h), auipc(11, f + 4, h), 0x0000_8067, 0];
    let text: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    let names = b"\0f\0h\0__bound\0";
    let symbol = |name: u32, value: u32, size: u32, info: u8, section: u16| {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&name.to_le_bytes());
        bytes.extend_from_slice(&value.to_le_bytes());
        bytes.extend_from_slice(&size.to_le_bytes());
        bytes.extend_from_slice(&[info, 0]);
        bytes.extend_from_slice(&section.to_le_bytes());
        bytes
    };
    let mut symtab = vec![0u8; 16];
    symtab.extend(symbol(1, f, 12, 0x12, 1)); // 1: FUNC
    symtab.extend(symbol(3, h, 4, 0x11, 1)); // 2: OBJECT
    symtab.extend(symbol(5, h, 0, 0x10, 0xfff1)); // 3: NOTYPE ABS
    let mut rela = Vec::new();
    for (at, index) in [(f, 3u32), (f + 4, 2)] {
        rela.extend_from_slice(&at.to_le_bytes());
        rela.extend_from_slice(&(index << 8 | R_RISCV_PCREL_HI20.0).to_le_bytes());
        rela.extend_from_slice(&0u32.to_le_bytes());
    }
    let shstrtab = b"\0.text\0.symtab\0.strtab\0.shstrtab\0.rela.text\0";
    let mut out = vec![0u8; 52 + 32];
    let mut place = |bytes: &[u8]| {
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
        let offset = out.len() as u32;
        out.extend_from_slice(bytes);
        offset
    };
    let text_at = place(&text);
    let symtab_at = place(&symtab);
    let strtab_at = place(names);
    let shstrtab_at = place(shstrtab);
    let rela_at = place(&rela);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
    let sections = out.len() as u32;
    let headers: [[u32; 10]; 6] = [
        [0; 10],
        [1, 1, 6, BASE, text_at, text.len() as u32, 0, 0, 4, 0],
        [7, 2, 0, 0, symtab_at, symtab.len() as u32, 3, 1, 4, 16],
        [15, 3, 0, 0, strtab_at, names.len() as u32, 0, 0, 1, 0],
        [23, 3, 0, 0, shstrtab_at, shstrtab.len() as u32, 0, 0, 1, 0],
        [33, 4, 0x40, 0, rela_at, rela.len() as u32, 2, 1, 4, 12],
    ];
    for fields in headers {
        for field in fields {
            out.extend_from_slice(&field.to_le_bytes());
        }
    }
    let mut elf = Vec::new();
    elf.extend_from_slice(b"\x7fELF\x01\x01\x01\0\0\0\0\0\0\0\0\0");
    elf.extend_from_slice(&2u16.to_le_bytes());
    elf.extend_from_slice(&243u16.to_le_bytes());
    for word in [1u32, BASE, 52, sections, 0] {
        elf.extend_from_slice(&word.to_le_bytes());
    }
    for half in [52u16, 32, 1, 40, 6, 4] {
        elf.extend_from_slice(&half.to_le_bytes());
    }
    let length = text.len() as u32;
    for word in [1u32, text_at, BASE, BASE, length, length, 5, 4] {
        elf.extend_from_slice(&word.to_le_bytes());
    }
    elf.extend_from_slice(&out[elf.len()..]);
    elf
}

#[test]
fn a_linker_scripts_absolute_symbol_is_no_use_of_the_object_it_equals() {
    let elf = relocated();
    let view = View::of(&Executable::read(&elf).expect("an ELF"), None, &["h"]).expect("a view");
    // `h`'s address made through `h` counts; through `__bound`, equal to
    // it, not.
    assert_eq!(view.uses, [(at(0x1004), at(0x100c))]);
    assert_eq!(view.objects["h"], (at(0x100c), Vec::from([0])));
}

fn at(address: u32) -> Address<Image> {
    Address::new(address)
}
