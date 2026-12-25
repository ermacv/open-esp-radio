use super::*;
use crate::stack::Image;
use crate::stack::tests::{
    Code, LOAD_RA, RET, SAVE_RA, SP_DOWN_16, SP_UP_16, TEXT, call, executable_with_aliases,
    from_bytes, image,
};
use oer_portable_values_address_space::Address;
use std::path::Path;

const HAL: u32 = TEXT + 28;
const PROTOCOL: u32 = HAL + 24;
const PANIC: u32 = PROTOCOL + 24;
const PANIC_FMT: u32 = PANIC + 24;
const UNREACHED: u32 = PANIC_FMT + 4;

/// A function of 24 bytes at `at` that calls `target`.
fn caller(name: &'static str, at: u32, target: u32) -> Code {
    Code {
        name,
        words: vec![
            SP_DOWN_16,
            SAVE_RA,
            call(at + 8, target),
            LOAD_RA,
            SP_UP_16,
            RET,
        ],
        frame: Some(16),
    }
}

/// `root` calls a HAL function and a protocol function, each of which
/// calls `core::panicking::panic`, which calls `panic_fmt`; `unreached`
/// also calls `panic`, but no root reaches it.
fn program() -> Image {
    program_with_panic("core::panicking::panic", PANIC)
}

fn program_with_panic(entry: &'static str, protocol_target: u32) -> Image {
    image(
        &[
            Code {
                name: "root",
                words: vec![
                    SP_DOWN_16,
                    SAVE_RA,
                    call(TEXT + 8, HAL),
                    call(TEXT + 12, PROTOCOL),
                    LOAD_RA,
                    SP_UP_16,
                    RET,
                ],
                frame: Some(16),
            },
            caller(
                "oer_soc_espressif_esp32s31_hal::register::write",
                HAL,
                PANIC,
            ),
            caller("oer_ieee80211_mac::receive", PROTOCOL, protocol_target),
            caller(entry, PANIC, PANIC_FMT),
            Code {
                name: "core::panicking::panic_fmt",
                words: vec![RET],
                frame: Some(0),
            },
            caller("oer_ieee80211_mac::unreached", UNREACHED, PANIC),
        ],
        &[],
    )
}

fn root(image: &Image, label: &str, hardware: bool) -> Root {
    let bound = image
        .analysis
        .bound_with(Address::new(TEXT), &image.resolutions)
        .unwrap();
    Root::of(
        label,
        hardware,
        &image.analysis,
        &image.names,
        &bound.reached,
    )
}

fn contract(runtime: &[(Layer, usize)]) -> Contract {
    contract_with(runtime, 0)
}

fn contract_with(runtime: &[(Layer, usize)], hardware: usize) -> Contract {
    Contract {
        layers: Layers::of_packages([
            (
                "oer-soc-espressif-esp32s31-hal",
                Path::new("soc/espressif/esp32s31/hal"),
            ),
            ("oer-ieee80211-mac", Path::new("protocols/ieee80211/mac")),
        ]),
        budget: Budget {
            runtime: Limits {
                layers: runtime.iter().copied().collect(),
                hardware,
            },
            bootstrap: Limits::default(),
        },
    }
}

#[test]
fn a_reachable_panic_counts_once_in_the_layer_of_its_caller() {
    let image = program();
    let report = Report {
        elf: CheckedElf::Runtime,
        // Two roots reaching the same sites count each site once.
        roots: vec![root(&image, "CPU0", false), root(&image, "T0", false)],
        names: &image.names,
    };
    let contract = contract(&[(Layer::Hal, 1), (Layer::Protocols, 1)]);
    assert_eq!(
        report.counts(&contract),
        BTreeMap::from([(Layer::Hal, 1), (Layer::Protocols, 1)])
    );
    assert_eq!(report.roots[0].sites.len(), 2);
    assert!(
        report.roots[0]
            .sites
            .iter()
            .all(|site| site.entry == Address::new(PANIC) && site.caller != Address::new(UNREACHED))
    );
    assert_eq!(report.warnings(&contract), Vec::<String>::new());
    let text = report.render(&contract);
    assert!(text.contains("hal\t1\t1"), "{text}");
    assert!(text.contains("protocols\t1\t1"), "{text}");
    assert!(text.contains("CPU0: 2 (hal 1, protocols 1)"), "{text}");
    assert!(
        text.contains("oer_soc_espressif_esp32s31_hal::register::write at 0x00001024 calls core::panicking::panic\t[CPU0, T0]"),
        "{text}"
    );
}

#[test]
fn compiler_resumed_checks_have_a_separate_row_and_keep_their_locations() {
    let image = program_with_panic(ASYNC_FN_RESUMED, PANIC_FMT);
    let mut contract = contract_with(&[(Layer::Protocols, 1)], 1);
    contract.budget.bootstrap = contract.budget.runtime.clone();
    for elf in [CheckedElf::Runtime, CheckedElf::Bootstrap] {
        let report = Report {
            elf,
            roots: vec![root(&image, "CPU0", true), root(&image, "T0", false)],
            names: &image.names,
        };
        // Both direct callees are discovered, even though only one is budgeted.
        assert_eq!(report.roots[0].sites.len(), 2);
        assert_eq!(
            report.counts(&contract),
            BTreeMap::from([(Layer::Protocols, 1)])
        );
        assert!(report.warnings(&contract).is_empty());
        let text = report.render(&contract);
        for expected in [
            "panic sites (excluding compiler resumed-future checks, distinct over all roots): 1",
            "hal\t0\t0",
            "protocols\t1\t1",
            "hardware\t1\t1",
            "compiler-async-fn-resumed\t1\texcluded",
            "CPU0 (hardware): 1 (protocols 1); compiler-async-fn-resumed 1",
            "T0: 1 (protocols 1); compiler-async-fn-resumed 1",
            "compiler-async-fn-resumed\toer_soc_espressif_esp32s31_hal::register::write at 0x00001024 calls core::panicking::panic_const::panic_const_async_fn_resumed\t[CPU0, T0]",
            "protocols\toer_ieee80211_mac::receive at 0x0000103c calls core::panicking::panic_fmt\t[CPU0, T0]",
        ] {
            assert!(text.contains(expected), "missing {expected:?}: {text}");
        }
    }
}

#[test]
fn compiler_resumed_checks_do_not_spend_a_zero_budget_or_the_zero_target() {
    let image = program_with_panic(ASYNC_FN_RESUMED, PANIC);
    let report = Report {
        elf: CheckedElf::Runtime,
        roots: vec![root(&image, "CPU0", true), root(&image, "T0", false)],
        names: &image.names,
    };
    let contract = Contract::default();
    assert!(report.counts(&contract).is_empty());
    assert!(report.warnings(&contract).is_empty());
    let text = report.render(&contract);
    assert!(text.contains("distinct over all roots): 0"), "{text}");
    assert!(
        text.contains("compiler-async-fn-resumed\t2\texcluded"),
        "{text}"
    );
    assert!(text.contains("hardware\t0\t0"), "{text}");
    assert!(
        text.contains("CPU0 (hardware): 0; compiler-async-fn-resumed 2"),
        "{text}"
    );
}

#[test]
fn ordinary_panics_are_not_classified_by_a_similar_callee_or_the_caller_name() {
    for entry in [
        "core::panicking::panic",
        "core::panicking::panic_const::panic_const_async_fn_resumed_extra",
        "core::panicking::panic_const::panic_const_async_gen_fn_resumed",
    ] {
        let mut image = program_with_panic(entry, PANIC);
        // The caller renamed: its one name is the similar one.
        let mut labels = image.names.labels();
        labels.insert(
            Address::new(HAL),
            "oer_soc_espressif_esp32s31_hal::panic_const_async_fn_resumed".into(),
        );
        image.names = labels.into_iter().collect();
        let report = Report {
            elf: CheckedElf::Runtime,
            roots: vec![root(&image, "CPU0", true)],
            names: &image.names,
        };
        let contract = contract_with(&[(Layer::Hal, 1), (Layer::Protocols, 1)], 2);
        assert_eq!(report.counts(&contract).values().sum::<usize>(), 2);
        assert!(report.warnings(&contract).is_empty());
        let text = report.render(&contract);
        assert!(
            text.contains("compiler-async-fn-resumed\t0\texcluded"),
            "{text}"
        );
        assert!(
            text.contains("hal\toer_soc_espressif_esp32s31_hal::panic_const_async_fn_resumed"),
            "{text}"
        );
        assert!(text.contains("hardware\t2\t2"), "{text}");
    }
}

#[test]
fn a_layer_over_its_budget_warns_and_one_under_it_asks_to_lower_it() {
    let image = program();
    let report = Report {
        elf: CheckedElf::Runtime,
        roots: vec![root(&image, "CPU0", false)],
        names: &image.names,
    };
    let warnings = report.warnings(&contract(&[(Layer::Hal, 1)]));
    let error = &warnings[0];
    assert!(
        error
            .contains("runtime reaches 1 panic sites in the protocols layer, over its budget of 0"),
        "{error}"
    );
    assert!(
        report
            .render(&contract(&[(Layer::Hal, 1)]))
            .contains("warning: runtime reaches 1 panic sites in the protocols layer")
    );
    let warnings = report.warnings(&contract(&[(Layer::Hal, 3), (Layer::Protocols, 1)]));
    assert_eq!(
        warnings,
        [
            "runtime reaches 1 panic sites in the hal layer, under its budget of 3: lower \
          `panic-budget.runtime.hal` to 1"
        ]
    );
}

#[test]
fn the_hardware_contexts_have_their_own_budget_over_all_layers() {
    let image = program();
    let report = Report {
        elf: CheckedElf::Runtime,
        roots: vec![
            root(&image, "hart0-P3", true),
            root(&image, "hart0-P1", true),
        ],
        names: &image.names,
    };
    let layers = [(Layer::Hal, 1), (Layer::Protocols, 1)];
    let warnings = report.warnings(&contract_with(&layers, 1));
    let error = warnings[0].as_str();
    assert_eq!(
        error,
        "runtime reaches 2 panic sites from its hardware interrupt contexts, over its budget of 1"
    );
    assert_eq!(
        report.warnings(&contract_with(&layers, 2)),
        Vec::<String>::new()
    );
    assert!(
        report
            .render(&contract_with(&layers, 2))
            .contains("hardware\t2\t2")
    );
    // A non-hardware root reaching the same sites takes nothing from it.
    let task = Report {
        elf: CheckedElf::Runtime,
        roots: vec![root(&image, "T0", false)],
        names: &image.names,
    };
    assert_eq!(
        task.warnings(&contract_with(&layers, 0)),
        Vec::<String>::new()
    );
}

#[test]
fn the_pac_layer_is_budgeted_like_the_others() {
    let image = program();
    let report = Report {
        elf: CheckedElf::Bootstrap,
        roots: vec![root(&image, "bootstrap", false)],
        names: &image.names,
    };
    let pac = |declared: serde_json::Value| Contract {
        layers: Layers::of_packages([
            (
                "oer-soc-espressif-esp32s31-hal",
                Path::new("soc/espressif/esp32s31/pac"),
            ),
            ("oer-ieee80211-mac", Path::new("protocols/ieee80211/mac")),
        ]),
        budget: Budget::parse(Some(&declared)).unwrap(),
    };
    let warnings = report.warnings(&pac(serde_json::json!({ "bootstrap": { "protocols": 1 } })));
    let error = &warnings[0];
    assert!(
        error.contains("bootstrap reaches 1 panic sites in the pac layer, over its budget of 0"),
        "{error}"
    );
    assert!(
        report
            .warnings(&pac(
                serde_json::json!({ "bootstrap": { "protocols": 1, "pac": 1 } })
            ))
            .is_empty()
    );
    let unknown = Budget::parse(Some(&serde_json::json!({ "runtime": { "drivers": 1 } })))
        .unwrap_err()
        .to_string();
    assert!(unknown.contains("unknown layer `drivers`"), "{unknown}");
}

#[test]
fn every_category_and_hardware_excess_is_reported_without_a_failed_check() {
    let (reviews, policy) = crate::stack::tests::policy_with(
        "max_move_bytes = 4096\nmax_copy_bytes=2048\nmax_interrupt_copy_bytes=512\nmax_future_own_bytes=512\nanalysis_stack_bytes = 1024\n",
        "",
    );
    let directory = Path::new(crate::stack::tests::POLICY_DIRECTORY);
    let fs = oer_os_files::Memory::new();
    for (path, text) in oer_build_chip_facts::tracked::FILES {
        fs.put(&directory.join(path), text.as_bytes()).unwrap();
    }
    let profile = oer_build_chip_profile::Profile::load(&fs, directory, "esp32s31").unwrap();
    let mut image = program();
    image.stack_sizes.insert(
        Address::new(UNREACHED),
        oer_portable_values_address_space::Offset::new(4097),
    );
    let mut contract = Contract::default();
    let mut names = BTreeMap::new();
    let mut sites = BTreeSet::new();
    for (index, layer) in Layer::ALL.into_iter().enumerate() {
        let caller = u32::try_from(index).unwrap();
        let name = if layer == Layer::Unnamed {
            "_start".to_owned()
        } else {
            let name = format!("layer_{index}");
            contract.layers.crates.insert(name.clone(), layer);
            format!("{name}::may_panic")
        };
        names.insert(caller, name);
        sites.insert(Site {
            caller: Address::new(caller),
            site: Address::new(caller),
            entry: Address::new(PANIC),
        });
    }
    for (address, name) in names {
        image.names.add(Address::new(address), name);
    }
    let roots = vec![Root {
        label: "hardware".into(),
        hardware: true,
        sites,
        reached: BTreeSet::new(),
    }];
    let clock = std::time::Duration::default;
    let input = crate::CheckInput {
        clock: &clock,
        fs: &fs,
        root: directory,
        profile: &profile,
        policy: &policy,
        reviews: &reviews,
        elf: Path::new("unused.elf"),
        flat: None,
        output: directory,
        stage_two_elf: None,
        panics: Some(&contract),
        taken: &oer_build_image_stack::taken::Fact::default(),
        installed: &[],
        cached_polls: &[],
    };
    for elf in [CheckedElf::Runtime, CheckedElf::Bootstrap] {
        let mut outcome = crate::CheckOutcome::default();
        crate::frames_of(&image, input.policy, elf, &mut outcome);
        crate::panics_of(&image, input.panics, elf, Ok(roots.clone()), &mut outcome);
        outcome.write(input.fs, input.output).unwrap();
        // The frame of the fixture is above the limit, and refuses beside it.
        for (check, result) in &outcome.results {
            assert_eq!(result.passes(), check == "panics", "{check}");
        }
        assert_eq!(outcome.warnings.len(), Layer::ALL.len() + 1);
        let name = if elf == CheckedElf::Runtime {
            "runtime-panics.txt"
        } else {
            "bootstrap-panics.txt"
        };
        let text =
            String::from_utf8(oer_os_files::FileSystem::read(&fs, &directory.join(name)).unwrap())
                .unwrap();
        for layer in Layer::ALL {
            assert!(text.contains(&format!("{layer}\t1\t0")), "{text}");
        }
        assert!(text.contains("hardware\t10\t0"), "{text}");
        assert!(text.contains("_start at 0x00000009"), "{text}");
        assert!(!text.contains("FAIL:"), "{text}");
    }
}

#[test]
fn a_function_takes_the_layer_of_the_crate_its_name_starts_with() {
    let layers = Layers::of_packages([
        (
            "oer-soc-espressif-esp32s31-pac",
            Path::new("soc/espressif/esp32s31/pac"),
        ),
        (
            "oer-esp32s31-pac-raw",
            Path::new("soc/espressif/esp32s31/pac-raw"),
        ),
        (
            "oer-espressif-ieee80211-pac",
            Path::new("soc/espressif/family/ieee80211-pac"),
        ),
        (
            "oer-soc-espressif-esp32s31-hal",
            Path::new("soc/espressif/esp32s31/hal"),
        ),
        (
            "oer-soc-espressif-family-platform-executor",
            Path::new("soc/espressif/family/platform/executor"),
        ),
        (
            "oer-portable-time-values",
            Path::new("portable/time/values"),
        ),
        (
            "oer-protocols-ieee80211-core-roles-sta",
            Path::new("protocols/ieee80211/core/roles/sta"),
        ),
        (
            "oer-hil-probes-esp32s31-hart-1",
            Path::new("hil/probes/esp32s31-hart-1"),
        ),
        ("oer-hil-images-aes", Path::new("hil/images/aes")),
        ("oer-hil-services-aes", Path::new("hil/services/aes")),
        ("oer-build-image-checks", Path::new("build/image/checks")),
    ]);
    for (name, layer) in [
        ("oer_soc_espressif_esp32s31_pac::Block::read", Layer::Pac),
        ("oer_esp32s31_pac_raw::x", Layer::Pac),
        ("oer_espressif_ieee80211_pac::x", Layer::Pac),
        (
            "<oer_soc_espressif_esp32s31_hal::Uart as core::fmt::Write>::write_str",
            Layer::Hal,
        ),
        (
            "oer_soc_espressif_family_platform_executor::poll",
            Layer::Soc,
        ),
        (
            "<&oer_portable_time_values::Instant as core::fmt::Debug>::fmt",
            Layer::Portable,
        ),
        (
            "oer_protocols_ieee80211_core_roles_sta::Station::step",
            Layer::Protocols,
        ),
        ("oer_hil_probes_esp32s31_hart_1::main", Layer::Firmware),
        ("oer_hil_images_aes::main", Layer::Firmware),
        ("oer_hil_services_aes::Engine::unwrap_key", Layer::Protocols),
        (
            "core::ptr::drop_in_place<oer_portable_time_values::Instant>",
            Layer::Core,
        ),
        ("compiler_builtins::mem::memcpy", Layer::Core),
        ("embassy_sync::signal::Signal<M,T>::wait", Layer::Embassy),
        ("esp_radio::wifi::start", Layer::ThirdParty),
        ("esp32p4::Peripherals::steal", Layer::ThirdParty),
        ("heapless::vec::Vec<T,_>::push", Layer::ThirdParty),
        ("oer_build_image_checks::x", Layer::ThirdParty),
        ("memcpy", Layer::Unnamed),
        ("FROM_CPU_INTR3", Layer::Unnamed),
    ] {
        assert_eq!(layers.of(name), layer, "{name}");
    }
}

/// `program`'s functions with `alias` a second name of `function`.
fn program_aliased(alias: &'static str, function: &'static str) -> Image {
    let code = [
        Code {
            name: "root",
            words: vec![
                SP_DOWN_16,
                SAVE_RA,
                call(TEXT + 8, HAL),
                call(TEXT + 12, PROTOCOL),
                LOAD_RA,
                SP_UP_16,
                RET,
            ],
            frame: Some(16),
        },
        caller(
            "oer_soc_espressif_esp32s31_hal::register::write",
            HAL,
            PANIC,
        ),
        caller("oer_ieee80211_mac::receive", PROTOCOL, PANIC),
        caller("core::panicking::panic", PANIC, PANIC_FMT),
        Code {
            name: "core::panicking::panic_fmt",
            words: vec![RET],
            frame: Some(0),
        },
        caller("oer_ieee80211_mac::unreached", UNREACHED, PANIC),
    ];
    from_bytes(executable_with_aliases(
        TEXT,
        &code,
        &[],
        &[(alias, function)],
    ))
}

#[test]
fn a_panic_entry_behind_an_alias_that_sorts_first_is_still_one() {
    let image = program_aliased("aaa_shared_body", "core::panicking::panic");
    // The case: the report's label is the alias, not the entry's name.
    assert_eq!(
        image.names.label(Address::new(PANIC)),
        Some("aaa_shared_body")
    );
    let root = root(&image, "CPU0", true);
    let callers: Vec<u32> = root.sites.iter().map(|site| site.caller.get()).collect();
    assert_eq!(callers, [HAL, PROTOCOL]);
    assert!(
        root.sites
            .iter()
            .all(|site| site.entry == Address::new(PANIC))
    );
}

#[test]
fn the_panic_hook_behind_an_alias_that_sorts_first_is_found() {
    let image = program_aliased("aaa_shared_body", "oer_ieee80211_mac::receive");
    assert_eq!(crate::interrupts::panic_hook(&image.names), None);
    let code = [Code {
        name: "oer_platform_panic_hook",
        words: vec![RET],
        frame: Some(0),
    }];
    let image = from_bytes(executable_with_aliases(
        TEXT,
        &code,
        &[],
        &[("aaa_shared_body", "oer_platform_panic_hook")],
    ));
    assert_eq!(
        image.names.label(Address::new(TEXT)),
        Some("aaa_shared_body")
    );
    assert_eq!(
        crate::interrupts::panic_hook(&image.names),
        Some(Address::new(TEXT))
    );
}

/// A runtime whose handler `handler` is entered by `enters`, which `receive` calls.
fn with_handler(handler: &'static str, enters: &'static str, entered: u32) -> Image {
    image(
        &[
            caller("oer_ieee80211_mac::receive", TEXT, TEXT + 24),
            caller(enters, TEXT + 24, entered),
            Code {
                name: handler,
                words: vec![RET],
                frame: Some(0),
            },
            Code {
                name: "elsewhere",
                words: vec![RET],
                frame: Some(0),
            },
        ],
        &[],
    )
}

#[test]
fn a_compiler_that_names_the_panic_otherwise_is_refused() {
    let known = |handler, enters, entered| {
        let image = with_handler(handler, enters, entered);
        known_by_name(&image.analysis, &image.names).map_err(|error| error.to_string())
    };
    let (handler, entry) = ("__rustc::rust_begin_unwind", "core::panicking::panic_fmt");
    let (at, elsewhere) = (TEXT + 48, TEXT + 52);
    assert_eq!(known(handler, entry, at), Ok(()));
    let error = known("__rustc::panic_begin", entry, at).unwrap_err();
    assert!(error.contains("no `rust_begin_unwind`"), "{error}");
    let error = known(handler, "core::panics::start", at).unwrap_err();
    assert!(error.contains("`core::panics::start` enters"), "{error}");
    // An image without a panic is no error.
    assert_eq!(known(handler, entry, elsewhere), Ok(()));
}
