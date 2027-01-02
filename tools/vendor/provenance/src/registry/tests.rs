use super::*;
use oer_host_os_files::Memory;

#[test]
fn identifiers_skip_short_words_and_numbers() {
    let mut words = BTreeSet::new();
    identifiers(
        "// SOURCE: complete `libpp.a[trc.o]::rcGetRate`, size 0xd0; in 2 of",
        &mut words,
    );
    assert!(words.contains("rcGetRate"));
    assert!(words.contains("SOURCE"));
    identifiers("the ROM main loop may abort ru2str", &mut words);
    assert!(!words.contains("main") && !words.contains("abort"));
    assert!(words.contains("ru2str"));
    assert!(!words.contains("of"));
    assert!(!words.contains("0xd0"));
    identifiers("phy_init.o (sha256 …) phy_rf_init", &mut words);
    assert!(
        !words.contains("phy_init"),
        "an archive member name is not a function"
    );
    assert!(words.contains("phy_rf_init"));
    let mut words = BTreeSet::new();
    identifiers(
        "calls `phy_track_pll()` (phy_init.c:399, phy_init.h)",
        &mut words,
    );
    assert!(
        !words.contains("phy_init"),
        "a source file name is not a function"
    );
    assert!(words.contains("phy_track_pll"));
}

#[test]
fn only_comment_blocks_opened_by_the_marker_are_cited() {
    let fs = Memory::new();
    fs.put(
        &Path::new(ROOT).join("chip-a/a.rs"),
        b"// Unrelated rcGetRate prose.\n\
         fn x() {}\n\
         /// SOURCE: complete\n\
         /// `hal_mac_tx_set_ppdu` body.\n\
         fn y() {}\n\
         // rcUpdateRate after the block\n",
    )
    .unwrap();
    let words = scan(&fs, "chip-a").0;
    assert!(words.contains("hal_mac_tx_set_ppdu"));
    assert!(!words.contains("rcGetRate"));
    assert!(!words.contains("rcUpdateRate"));
}

fn supported() -> Vec<String> {
    vec!["chip-b".into(), "chip-a".into()]
}

/// Another chip's facts cite its own pins, so they are not this chip's
/// references.
#[test]
fn another_chips_directory_is_not_scanned() {
    let fs = Memory::new();
    for (chip, symbol) in [
        ("chip-a", "bt_bb_v2_init_cmplx"),
        ("chip-b", "ieee802154_txon_delay_set"),
    ] {
        fs.put(
            &Path::new(ROOT).join("hardware").join(chip).join("a.rs"),
            format!("// SOURCE: `{symbol}` body.\nfn x() {{}}\n").as_bytes(),
        )
        .unwrap();
    }
    let (words, problems) = scan(&fs, "chip-a");
    assert!(words.contains("bt_bb_v2_init_cmplx"));
    assert!(!words.contains("ieee802154_txon_delay_set"));
    assert!(problems.is_empty(), "{problems:?}");
}

/// The tree a scan reads in memory.
const ROOT: &str = "/checkout";

/// Words and violations of a scan of `chip` under [`ROOT`] in `fs`.
fn scan(fs: &Memory, chip: &str) -> (BTreeSet<String>, Vec<String>) {
    let supported = supported();
    let mut found = Found::default();
    production_words(
        &Scan {
            chip,
            supported: &supported,
            citable: &supported,
            names: &Names::default(),
        },
        &crate::files::Files::from_dir(fs, Path::new(ROOT)).unwrap(),
        "",
        &mut found,
    )
    .unwrap();
    let mut problems = found.problems;
    for (location, _) in found.uncharted {
        problems.push(format!("{location}: names no chip"));
    }
    (found.words, problems)
}

/// A chip-neutral block cites only the chips it names, and names at least one.
#[test]
fn neutral_blocks_cite_the_chips_they_name() {
    let fs = Memory::new();
    fs.put(
        &Path::new(ROOT).join("a.rs"),
        b"// SOURCE(chip-a): `bt_bb_v2_init_cmplx`\nfn x() {}\n\
         // SOURCE(chip-a,chip-b)[TAG]: `phy_get_data_sat`\nfn y() {}\n\
         // SOURCE: `phy_i2c_init1`\nfn z() {}\n",
    )
    .unwrap();
    let (dut, s31_problems) = scan(&fs, "chip-a");
    let (peer, c5_problems) = scan(&fs, "chip-b");
    assert!(dut.contains("bt_bb_v2_init_cmplx") && dut.contains("phy_get_data_sat"));
    assert!(!peer.contains("bt_bb_v2_init_cmplx") && peer.contains("phy_get_data_sat"));
    assert!(!dut.contains("phy_i2c_init1") && !peer.contains("phy_i2c_init1"));
    assert!(
        !dut.contains("chip-b"),
        "chip names are not function candidates"
    );
    for problems in [s31_problems, c5_problems] {
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("a.rs:5") && problems[0].contains("names no chip"));
    }
}

/// An untagged neutral block is a violation of exactly the chips whose pins
/// define a function it names; a block citing only a standard passes.
#[test]
fn an_untagged_neutral_block_fails_only_the_chips_it_cites() {
    let fs = Memory::new();
    fs.put(
        &Path::new(ROOT).join("a.rs"),
        b"// SOURCE: `phy_i2c_init1` body\nfn x() {}\n\
         // SOURCE: IEEE Std 802.11-2024 12.7.1.6.2 (KDF)\nfn y() {}\n",
    )
    .unwrap();
    let supported = supported();
    let mut found = Found::default();
    production_words(
        &Scan {
            chip: "chip-b",
            supported: &supported,
            citable: &supported,
            names: &Names::default(),
        },
        &crate::files::Files::from_dir(&fs, Path::new(ROOT)).unwrap(),
        "",
        &mut found,
    )
    .unwrap();
    assert_eq!(found.uncharted.len(), 2);
    let peer: BTreeSet<&str> = ["phy_i2c_init1"].into();
    let dut: BTreeSet<&str> = ["bt_bb_v2_init_cmplx"].into();
    let c5_problems = uncharted_citations(&found.uncharted, &peer);
    assert_eq!(c5_problems.len(), 1, "{c5_problems:?}");
    assert!(c5_problems[0].starts_with("a.rs:1") && c5_problems[0].contains("phy_i2c_init1"));
    assert!(uncharted_citations(&found.uncharted, &dut).is_empty());
}

#[test]
fn notes_are_scanned_but_the_generated_facts_are_not() {
    assert!(PRODUCTION.contains(&"soc"));
    assert!(generated(
        "soc/espressif/esp32s31/vendor/facts/provenance.toml"
    ));
    assert!(!generated("soc/espressif/esp32s31/notes/wifi/rx-walker.md"));
    assert!(!generated("soc/espressif/esp32s31/vendor/artifacts.toml"));
}

#[test]
fn accepted_functions_take_the_printed_form() {
    assert_eq!(
        accepted_function("phy_write_pll_cap"),
        (None, "phy_write_pll_cap")
    );
    assert_eq!(
        accepted_function("libnet80211[wl_cnx.o]::sta_reset_beacon_timeout"),
        (
            Some(("libnet80211", "wl_cnx.o")),
            "sta_reset_beacon_timeout"
        )
    );
    assert_eq!(
        accepted_function("rom[]::sta_reset_beacon_timeout"),
        (Some(("rom", "")), "sta_reset_beacon_timeout")
    );
}

#[test]
fn accepting_reports_how_the_fingerprint_moves() {
    let entry = |code: &str| Entry {
        artifact: "libpp".into(),
        member: "pp.o".into(),
        symbol: "ppTxPkt".into(),
        code: code.into(),
    };
    assert_eq!(
        fingerprint_move(&entry("b"), &[]),
        "libpp[pp.o]::ppTxPkt: newly registered at b"
    );
    assert_eq!(
        fingerprint_move(&entry("b"), &[entry("b")]),
        "libpp[pp.o]::ppTxPkt: unchanged at b"
    );
    assert_eq!(
        fingerprint_move(&entry("b"), &[entry("a")]),
        "libpp[pp.o]::ppTxPkt: a -> b"
    );
}

#[test]
fn a_qualified_citation_names_one_copy_and_leaves_the_rest_of_the_text_bare() {
    let (bare, copies) = qualified_citations(
        "`libpp[pm.o]::pm_scale_listen_interval` and `rom[]::pm_tbtt_process`; \
         `pm_parse_beacon` bare, `x[y]` no citation, `libpp.a[pp.o]::sta_input` a file",
    );
    assert_eq!(
        copies,
        [
            (
                "libpp".into(),
                "pm.o".into(),
                "pm_scale_listen_interval".into()
            ),
            ("rom".into(), String::new(), "pm_tbtt_process".into()),
            ("libpp.a".into(), "pp.o".into(), "sta_input".into()),
        ]
    );
    let mut words = BTreeSet::new();
    identifiers(&bare, &mut words);
    assert!(words.contains("pm_parse_beacon"));
    assert!(!words.contains("pm_scale_listen_interval"));
    assert!(!words.contains("pm_tbtt_process"));
}

#[test]
fn the_text_without_its_qualified_citations_is_held() {
    let citations = |text: &str| {
        let (bare, copies) = qualified_citations(text);
        let copies: Vec<String> = copies
            .iter()
            .map(|(artifact, member, symbol)| format!("{artifact}[{member}]::{symbol}"))
            .collect();
        (bare, copies.join(" "))
    };
    for (text, bare, copies) in [
        // The whole text, its start and its end.
        ("rom[]::f", " ", "rom[]::f"),
        ("see `libpp[pm.o]::f`.", "see ` `.", "libpp[pm.o]::f"),
        ("lib-a.b[m.o]::f g", "  g", "lib-a.b[m.o]::f"),
        // Two that touch, and one whose symbol ends at the next form.
        ("a[b]::c,d[e]::f", " , ", "a[b]::c d[e]::f"),
        ("a[b]::c]::d", " ]::d", "a[b]::c"),
        // No form: no artifact, no symbol, a member with a space, no bracket.
        ("[m]::s", "[m]::s", ""),
        ("x [m]::s", "x [m]::s", ""),
        ("a[m]:: s", "a[m]:: s", ""),
        ("a[m n]::s", "a[m n]::s", ""),
        ("a]::s", "a]::s", ""),
        // The last bracket before the mark opens the member.
        ("a[b[c]::s", "a[ ", "b[c]::s"),
        ("no form at all", "no form at all", ""),
        ("", "", ""),
    ] {
        assert_eq!(
            citations(text),
            (bare.to_owned(), copies.to_owned()),
            "{text}"
        );
    }
}

#[test]
fn a_qualified_citation_stands_directly_after_a_character_of_any_width() {
    let (bare, copies) =
        qualified_citations("the copy\u{2014}rom[]::f\u{2014}and \u{e9}lib[m.o]::g");
    assert_eq!(bare, "the copy\u{2014} \u{2014}and \u{e9} ");
    assert_eq!(
        copies,
        [
            ("rom".into(), String::new(), "f".into()),
            ("lib".into(), "m.o".into(), "g".into())
        ]
    );
}

#[test]
fn a_word_before_a_one_letter_extension_is_a_file_only_where_the_name_ends_there() {
    let words = |text: &str| {
        let mut words = BTreeSet::new();
        identifiers(text, &mut words);
        words.into_iter().collect::<Vec<_>>().join(" ")
    };
    // The extension at the end of the text, before punctuation, and before
    // more of a name.
    assert_eq!(words("phy_init.o"), "");
    assert_eq!(words("phy_init.c:399 phy_init.h, phy_init.o)"), "");
    assert_eq!(
        words("phy_init.old phy_init.c_xy phy_init.o2"),
        "c_xy phy_init"
    );
    assert_eq!(words("phy_init. phy_init.x phy_init"), "phy_init");
    assert_eq!(words("phy_init."), "phy_init");
    assert_eq!(words("phy_init"), "phy_init");
    assert_eq!(words(""), "");
}

/// A survey of one function with a library and a ROM copy, both registered.
fn two_copies(references: &[&str], qualified: &[(&str, &str)]) -> Survey {
    let code = |copy: &str| format!("code of {copy}");
    let entry = |artifact: &str, member: &str| Entry {
        artifact: artifact.into(),
        member: member.into(),
        symbol: "pm_parse_beacon".into(),
        code: code(artifact),
    };
    let mut copies: BTreeMap<String, BTreeSet<(String, String)>> = BTreeMap::new();
    let mut qualified_at = vec![];
    for (artifact, member) in qualified {
        copies
            .entry("pm_parse_beacon".into())
            .or_default()
            .insert(((*artifact).into(), (*member).into()));
        qualified_at.push((
            "a.rs:1".into(),
            (*artifact).into(),
            (*member).into(),
            "pm_parse_beacon".into(),
        ));
    }
    Survey {
        citations: vec![],
        registry: vec![entry("libpp", "pm.o"), entry("rom", "")],
        current: BTreeMap::from([
            (
                ("libpp".into(), "pm.o".into(), "pm_parse_beacon".into()),
                code("libpp"),
            ),
            (
                ("rom".into(), String::new(), "pm_parse_beacon".into()),
                code("rom"),
            ),
        ]),
        references: references.iter().map(|r| (*r).into()).collect(),
        qualified: copies,
        qualified_at,
        bare_at: vec![Bare {
            at: "a.rs:1".into(),
            words: references.iter().map(|r| (*r).into()).collect(),
            files: BTreeSet::new(),
        }],
        words: BTreeSet::new(),
        pinned: BTreeMap::new(),
        documents: vec![],
    }
}

#[test]
fn a_bare_name_of_a_function_with_two_copies_is_an_error() {
    // Both copies stay cited and registered, but the citation names neither.
    let survey = two_copies(&["pm_parse_beacon"], &[]);
    assert_eq!(
        problems_of(&survey),
        [
            "a.rs:1: cites `pm_parse_beacon` bare, but 2 pinned copies define it \
          (libpp[pm.o]::pm_parse_beacon, rom[]::pm_parse_beacon); cite the copy the fact \
          was read from"
        ]
    );
}

#[test]
fn a_bare_name_of_a_function_with_one_copy_cites_it() {
    let mut survey = two_copies(&["pm_parse_beacon"], &[]);
    survey
        .current
        .retain(|(artifact, _, _), _| artifact == "libpp");
    survey.registry.retain(|e| e.artifact == "libpp");
    assert!(problems_of(&survey).is_empty());
}

#[test]
fn a_qualified_citation_requires_only_its_copy() {
    let mut survey = two_copies(&[], &[("libpp", "pm.o")]);
    let problems = problems_of(&survey);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].starts_with("rom[]::pm_parse_beacon is registered but no longer cited"));
    survey.registry.retain(|e| e.artifact == "libpp");
    assert!(problems_of(&survey).is_empty());
}

#[test]
fn a_qualified_citation_of_no_pinned_copy_is_an_error() {
    let mut survey = two_copies(&[], &[("libpp", "pm_typo.o")]);
    survey.registry.clear();
    let problems = problems_of(&survey);
    assert_eq!(
        problems,
        ["a.rs:1: cites libpp[pm_typo.o]::pm_parse_beacon, which no pinned artifact defines"]
    );
}

#[test]
fn a_form_of_an_unpinned_artifact_cites_its_symbol_bare() {
    let mut bare_at = vec![];
    let qualified = split_forms(
        vec![
            (
                "a.rs:1".into(),
                "libpp".into(),
                "pm.o".into(),
                "pm_parse_beacon".into(),
            ),
            (
                "a.rs:2".into(),
                "libpp.a".into(),
                "pm.o".into(),
                "pm_tbtt_process".into(),
            ),
        ],
        |artifact| artifact == "libpp",
        &mut bare_at,
    );
    assert_eq!(
        qualified,
        [(
            "a.rs:1".into(),
            "libpp".into(),
            "pm.o".into(),
            "pm_parse_beacon".into()
        )]
    );
    assert_eq!(
        bare_at,
        [Bare {
            at: "a.rs:2".to_owned(),
            words: BTreeSet::from(["pm_tbtt_process".to_owned()]),
            files: BTreeSet::new(),
        }]
    );
}

const OLD: &str = "00000000000000000000000000000000000000000000000000000000000000a1";
const NOW: &str = "00000000000000000000000000000000000000000000000000000000000000a2";

/// The names of a library with an earlier pin and today's, and of the ROM.
fn names() -> Names {
    let mut names = Names::of([("libpp", "libpp.a"), ("rom", "chip_rom.elf")]);
    for hash in [OLD, NOW] {
        let pin = format!("[[artifact]]\nid = \"libpp\"\nsha256 = \"{hash}\"\n");
        names.learn(&pin).unwrap();
    }
    names
}

#[test]
fn a_text_names_a_file_by_its_id_its_name_or_a_hash_that_some_pin_had() {
    let names = names();
    let named = |text: &str| names.named(text).into_iter().collect::<Vec<_>>().join(" ");
    assert_eq!(named("esp32s31/libpp.a: two stores."), "libpp");
    assert_eq!(named("libpp[lmac.o]::f"), "libpp");
    assert_eq!(named(&format!("file {OLD}, again {NOW}")), "libpp");
    assert_eq!(named("the ROM's copy; chip_rom.elf"), "rom");
    assert_eq!(named("libpp and the ROM"), "libpp rom");
    assert_eq!(named("libppx, aromatic"), "");
}

/// The form of the generated records of use: a file by its hash, then the function.
#[test]
fn a_function_after_a_hash_is_a_citation_of_that_file() {
    let names = names();
    let text = format!("libpp sha256 {OLD}::hal_f+0x10, then {NOW}::hal_g; a::b");
    // An older day's id for a file that a newer one names keeps the newer name.
    let mut names = names;
    let dated = format!("[[artifact]]\nid = \"libpp-dated\"\nsha256 = \"{NOW}\"\n");
    names.learn(&dated).unwrap();
    let (bare, found) = names.hashed(&text);
    let found: Vec<_> = found
        .iter()
        .map(|form| (form.artifact.as_deref(), form.symbol))
        .collect();
    assert_eq!(found, [(Some("libpp"), "hal_f"), (Some("libpp"), "hal_g")]);
    assert!(!bare.contains("hal_f") && bare.contains("a::b"), "{bare}");
    let unknown = OLD.replace('a', "b");
    // A file names its artifact in the form with a member too.
    let mut cited = Found::default();
    cited.cite(&names, "a.rs:1", "`libpp.a[pm.o]::pm_on`", &[]);
    assert_eq!(cited.qualified_at[0].1, "libpp");
    let mut cited = Found::default();
    cited.cite(&names, "e.toml", &format!("{unknown}::hal_f"), &[]);
    assert_eq!(cited.problems.len(), 1, "{:?}", cited.problems);
    assert!(cited.problems[0].contains("no pin had"));
}

/// The two rules of reading, and what they leave an error.
#[test]
fn a_bare_name_is_read_among_the_files_its_text_or_its_sources_name() {
    let survey = two_copies(&[], &[]);
    let mut names = names();
    names.record("BLOB_TWO_LOADS", "libpp.a: two loads");
    let read = |text: &str, beside: &str| {
        let mut found = Found::default();
        found.cite(&names, "e.toml", text, &[beside.to_owned()]);
        let mut qualified = BTreeMap::new();
        settle(&mut found.bare_at, &survey.current, &mut qualified);
        let copies = qualified.remove("pm_parse_beacon").unwrap_or_default();
        let left = found.bare_at[0].words.contains("pm_parse_beacon");
        (
            copies
                .into_iter()
                .map(|(artifact, _)| artifact)
                .collect::<Vec<_>>(),
            left,
        )
    };
    let one = |artifact: &str| (vec![artifact.to_owned()], false);
    assert_eq!(read("pm_parse_beacon of libpp.a", ""), one("libpp"));
    assert_eq!(read("the ROM's pm_parse_beacon", ""), one("rom"));
    // A description that names no file stands on its sources.
    assert_eq!(
        read("pm_parse_beacon reads it", "BLOB_TWO_LOADS"),
        one("libpp")
    );
    assert_eq!(
        read("the ROM's pm_parse_beacon", "BLOB_TWO_LOADS"),
        one("rom")
    );
    assert_eq!(
        read("pm_parse_beacon reads it (BLOB_TWO_LOADS)", ""),
        one("libpp")
    );
    // Both or none: the citation has to say.
    assert_eq!(
        read("pm_parse_beacon of libpp.a and the ROM", ""),
        (vec![], true)
    );
    assert_eq!(read("pm_parse_beacon", ""), (vec![], true));
}

/// A static table is cited by its name; the number the compiler gave it only where two
/// tables of its file differ by it.
#[test]
fn an_object_is_cited_without_the_number_that_tells_it_from_none() {
    let object = |name: &str| Object {
        member: "wdev.o".into(),
        name: name.into(),
        size: oer_portable_values_address_space::Offset::new(4),
        content: name.into(),
        named: name.into(),
    };
    let objects = [
        object("regs.5"),
        object("CSWTCH.27"),
        object("CSWTCH.31"),
        object("state"),
    ];
    let cited: Vec<_> = cited_names(&objects)
        .into_iter()
        .map(|(_, name)| name)
        .collect();
    assert_eq!(cited, ["regs", "CSWTCH.27", "CSWTCH.31", "state"]);
    let (bare, copies) = qualified_citations("libpp[core.o]::CSWTCH.31, rom[]::state.");
    let symbols: Vec<_> = copies
        .iter()
        .map(|(_, _, symbol)| symbol.as_str())
        .collect();
    assert_eq!(symbols, ["CSWTCH.31", "state"]);
    assert!(!bare.contains("CSWTCH"), "{bare}");
}
