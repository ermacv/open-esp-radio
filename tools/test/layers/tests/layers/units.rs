//! A unit lies beside its facts and names no chip; the PAC has few readers.

use crate::edges::forbidden_edges;
use crate::roles::{Role, role, role_allows};
use crate::tree::{Built, Member, member, read_toml, root, workspace_members};
use std::path::Path;

/// Whether the type file `facts` of a unit is of a part that lies beside
/// the SoC: its registers are reached by commands, by index, and it says so.
/// The registers of a block inside a SoC are MMIO, and its file says no space.
fn is_beside_the_soc(facts: &toml::Value) -> bool {
    let space = facts
        .get("type")
        .and_then(|header| header.get("space"))
        .and_then(toml::Value::as_str);
    assert!(
        matches!(space, None | Some("byte-registers")),
        "the space {space:?} has no rule"
    );
    space.is_some()
}

/// Whether the package at `path` is of a unit whose facts say that it lies
/// beside the SoC.
pub(crate) fn beside_the_soc(root: &Path, path: &str) -> bool {
    let ["ip", vendor, unit, _] = path.split('/').collect::<Vec<_>>()[..] else {
        return false;
    };
    // A vendor's folder of tests is no unit and has no facts.
    if unit == "testing" {
        return false;
    }
    is_beside_the_soc(&read_toml(
        &root
            .join("ip")
            .join(vendor)
            .join(unit)
            .join("facts/type.toml"),
    ))
}

/// The edges a unit beside the SoC may not have: its packages stand on
/// `portable/` above the unsafe boundary and on themselves, so they access no
/// register and execute no instruction of a chip; and the PAC, which holds
/// what is reached by MMIO, does not stand on them.
fn beside_the_soc_on_a_chip(beside: impl Fn(&str) -> bool) -> impl Fn(&Member, &Member) -> bool {
    move |from, to| {
        let of_unit = |path: &str| path.rsplit_once('/').map(|(unit, _)| unit.to_owned());
        if beside(&from.path) {
            role(&to.path) != Some(Role::Portable) && of_unit(&from.path) != of_unit(&to.path)
        } else {
            role(&from.path) == Some(Role::Pac) && beside(&to.path)
        }
    }
}

#[test]
fn a_unit_beside_the_soc_reaches_no_chip() {
    let root = root();
    let members = workspace_members();
    // The facts say it of two, and of no other.
    let beside: Vec<_> = members
        .iter()
        .filter(|member| beside_the_soc(&root, &member.path))
        .map(|member| member.path.as_str())
        .collect();
    assert_eq!(
        beside,
        [
            "ip/ap-memory/octal-psram/block",
            "ip/ap-memory/octal-psram/model",
            "ip/jedec/spi-nor/block",
        ]
    );
    let found = forbidden_edges(
        &members,
        beside_the_soc_on_a_chip(|path| beside_the_soc(&root, path)),
    );
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn the_space_of_a_unit_s_type_decides_and_the_edges_to_a_chip_are_refused() {
    let of = |text: &str| is_beside_the_soc(&toml::from_str(text).expect("a type file"));
    assert!(of("[type]\nspace = \"byte-registers\""));
    assert!(!of("[type]\nname = \"TIMG\""));
    let part = "ip/v/part/block";
    let forbidden = beside_the_soc_on_a_chip(|path| path.starts_with("ip/v/part/"));
    let edge = |from: &str, to: &str| {
        let member = |path: &str| member(path, path, Built::Library, &[]);
        forbidden(&member(from), &member(to))
    };
    for to in [
        "portable/machine/mmio",
        "portable/machine/riscv",
        "soc/espressif/esp32s31/pac",
        "portable/machine/model",
        "ip/espressif/timg/block",
    ] {
        assert!(edge(part, to), "{to}");
        assert!(edge("ip/v/part/model", to), "{to}");
    }
    assert!(!edge(part, "portable/bus/contracts/command-port"));
    assert!(!edge("ip/v/part/model", part));
    assert!(edge("soc/espressif/esp32s31/pac", part));
    assert!(!edge(
        "soc/espressif/esp32s31/pac",
        "ip/espressif/timg/block"
    ));
    assert!(!edge("ip/espressif/timg/block", "portable/machine/mmio"));
}

/// Direct PAC authority is admitted by exact package path or by the role
/// [`role_of_path`] gives a package.
mod pac_authority {
    use std::path::Path;

    /// It reads hart 1's own words beside their owner.
    /// What the chip's code runs on: the harts' words, given by the root.
    const PLATFORM: &str = "soc/espressif/esp32s31/platform";
    const HART_1: &str = "hil/probes/esp32s31-hart-1";
    /// The CPU clock driver: its tests place its blocks' partitions over the
    /// register journal (a dev-dependency; its code names no PAC item).
    const CPU_CLOCK: &str = "soc/espressif/esp32s31/drivers/cpu-clock";
    /// The brownout driver: its tests place the detector's and the bus's
    /// partitions over the register journal (a dev-dependency; its code
    /// names no PAC item).
    const BROWNOUT: &str = "soc/espressif/esp32s31/drivers/brownout";
    /// The bias reference's driver: its tests place the analog bus's
    /// partitions over the register journal (a dev-dependency; its code
    /// names no PAC item).
    const BIAS_REFERENCE: &str = "soc/espressif/esp32s31/drivers/bias-reference";
    /// The automatic voltage's driver: its tests place the regulators', the
    /// voltage monitor's and its clocks' partitions over the register journal
    /// (a dev-dependency; its code names no PAC item).
    const AUTOMATIC_VOLTAGE: &str = "soc/espressif/esp32s31/drivers/automatic-voltage";
    const ENTROPY: &str = "soc/espressif/esp32s31/drivers/entropy";
    /// The 480 MHz PLL's driver: its tests place the clock tree's partitions over the
    /// register journal (a dev-dependency; its code names no PAC item).
    const BASEBAND_PLL: &str = "soc/espressif/esp32s31/drivers/baseband-pll";
    /// The low-power clocks' driver: its tests place the counter's, its
    /// target word's and LP-fast's selector's partitions over the register
    /// journal (a dev-dependency; its code names no PAC item).
    const LP_CLOCKS: &str = "soc/espressif/esp32s31/drivers/lp-clocks";
    /// The caches' driver: its tests place the caches' partition over the
    /// register journal (a dev-dependency; its code names no PAC item).
    const CACHE: &str = "soc/espressif/esp32s31/drivers/cache";
    /// The watchdogs' driver: its tests place the watchdogs' and the group
    /// clocks' partitions over the register journal (a dev-dependency; its
    /// code names no PAC item).
    const WATCHDOG: &str = "soc/espressif/esp32s31/drivers/watchdog";
    /// The PSRAM's driver: its tests place its blocks' partitions over the
    /// register journal (a dev-dependency; its code names no PAC item).
    const PSRAM: &str = "soc/espressif/esp32s31/drivers/psram";
    /// The flash's driver: its tests place the command port's partition
    /// over host memory (a dev-dependency; its code names no PAC item).
    const FLASH: &str = "soc/espressif/esp32s31/drivers/flash";
    const PAC: &str = "oer-soc-espressif-esp32s31-pac";

    fn inspect(
        owner: &str,
        value: &toml::Value,
        workspace: Option<&toml::Value>,
        found: &mut Vec<String>,
    ) {
        let Some(table) = value.as_table() else {
            return;
        };
        for (key, value) in table {
            if matches!(
                key.as_str(),
                "dependencies" | "dev-dependencies" | "build-dependencies"
            ) {
                for (alias, spec) in value.as_table().expect("dependency table") {
                    let spec = if spec.get("workspace").and_then(toml::Value::as_bool) == Some(true)
                    {
                        workspace
                            .and_then(|values| values.get(alias))
                            .unwrap_or(spec)
                    } else {
                        spec
                    };
                    let name = spec
                        .get("package")
                        .and_then(toml::Value::as_str)
                        .unwrap_or(alias);
                    let admitted =
                        matches!(owner, "soc/espressif/esp32s31/root" | PLATFORM | HART_1)
                            || matches!(
                                super::role(owner),
                                Some(
                                    super::Role::ChipBlock
                                        | super::Role::ChipModels
                                        | super::Role::BlockModel
                                )
                            )
                            || (matches!(
                                owner,
                                CPU_CLOCK
                                    | AUTOMATIC_VOLTAGE
                                    | ENTROPY
                                    | BASEBAND_PLL
                                    | BIAS_REFERENCE
                                    | BROWNOUT
                                    | LP_CLOCKS
                                    | CACHE
                                    | WATCHDOG
                                    | PSRAM
                                    | FLASH
                            ) && key == "dev-dependencies");
                    if name == PAC && !admitted {
                        found.push(format!("{owner}: direct PAC dependency"));
                    }
                }
            } else {
                inspect(owner, value, workspace, found);
            }
        }
    }

    #[test]
    fn only_the_root_the_platform_the_ip_blocks_the_chip_models_and_the_named_probes_may_depend_on_the_pac()
     {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let workspace: toml::Value =
            toml::from_str(&std::fs::read_to_string(root.join("Cargo.toml")).unwrap()).unwrap();
        let mut found = Vec::new();
        for member in workspace["workspace"]["members"].as_array().unwrap() {
            let member = member.as_str().unwrap();
            let manifest: toml::Value = toml::from_str(
                &std::fs::read_to_string(root.join(member).join("Cargo.toml")).unwrap(),
            )
            .unwrap();
            inspect(
                member,
                &manifest,
                workspace["workspace"].get("dependencies"),
                &mut found,
            );
        }
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn aliases_targets_and_other_facts_suffixes_do_not_expand_the_exception() {
        let spec: toml::Value = toml::from_str("[target.'cfg(test)'.dependencies]\nrenamed = { package = 'oer-soc-espressif-esp32s31-pac', path = 'pac' }\n").unwrap();
        for owner in [
            HART_1,
            "soc/espressif/esp32s31/root",
            "soc/espressif/esp32s31/ip/pmu/block",
        ] {
            let mut found = Vec::new();
            inspect(owner, &spec, None, &mut found);
            assert!(found.is_empty());
        }
        for owner in [
            "hil/probes/esp32s31-hart-1-2",
            "hil/probes/other-facts",
            "examples/x",
            "soc/espressif/esp32s31/ip/unlisted",
            CPU_CLOCK,
            CACHE,
        ] {
            let mut found = Vec::new();
            inspect(owner, &spec, None, &mut found);
            assert_eq!(found.len(), 1);
        }
    }

    #[test]
    fn workspace_aliases_are_resolved_at_the_actual_consumer() {
        let workspace: toml::Value = toml::from_str(
            "renamed = { package = 'oer-soc-espressif-esp32s31-pac', path = 'pac' }",
        )
        .unwrap();
        let consumer: toml::Value =
            toml::from_str("[dependencies]\nrenamed = { workspace = true }").unwrap();
        let mut found = Vec::new();
        inspect(
            "hil/probes/other-facts",
            &consumer,
            Some(&workspace),
            &mut found,
        );
        assert_eq!(found.len(), 1);
    }
}

/// A block that is a unit is the component `block` of its directory in
/// `ip/<vendor>/`, whatever its package is named, and stands on `portable/`
/// alone: the chip stands on it, never it on a chip.
#[test]
fn a_unit_is_bound_to_no_chip_and_the_chip_stands_on_it() {
    assert_eq!(role("ip/espressif/timg/block"), Some(Role::Unit));
    assert_eq!(role("ip/another/block/block"), Some(Role::Unit));
    assert_eq!(role("ip/ap-memory/octal-psram/block"), Some(Role::Unit));
    for part in [
        "ip/espressif/timg",
        "ip/espressif/timg/facts",
        "ip/espressif/block",
    ] {
        assert_eq!(role(part), None, "{part}");
    }
    let unit = "ip/espressif/timg/block";
    for from in [Role::Pac, Role::Root, Role::IpDriver, Role::ChipAdapter] {
        assert!(role_allows(from, Role::Unit, unit), "{from:?}");
    }
    assert!(role_allows(
        Role::Unit,
        Role::HardwareAccess,
        "portable/machine/mmio"
    ));
    assert!(role_allows(
        Role::Unit,
        Role::Portable,
        "portable/values/bounded"
    ));
    for (to, path) in [
        (Role::Pac, "soc/espressif/esp32s31/pac"),
        (Role::Root, "soc/espressif/esp32s31/root"),
        (Role::ChipBlock, "soc/espressif/esp32s31/ip/pmu/block"),
        (Role::Unit, unit),
        (Role::Facts, "soc/espressif/esp32s31/knowledge"),
    ] {
        assert!(!role_allows(Role::Unit, to, path), "{path}");
    }
    // A chip's own block stands on its PAC, never on a unit.
    assert!(!role_allows(Role::ChipBlock, Role::Unit, unit));
}

/// An order lies in its unit's directory beside the block, which has its atoms, and stands on values
/// alone; a unit's model and the drivers above take it too.
#[test]
fn a_unit_s_order_stands_on_values_alone_and_its_block_on_it() {
    let order = "ip/espressif/wifi-mac/receive-order";
    assert_eq!(role(order), Some(Role::UnitOrder));
    let access = "ip/espressif/systimer/access-order";
    assert_eq!(role(access), Some(Role::UnitOrder));
    // What names no register takes the order, never the block.
    for from in [Role::Platform, Role::Composition] {
        assert!(role_allows(from, Role::UnitOrder, access), "{from:?}");
        let block = "ip/espressif/systimer/block";
        assert!(!role_allows(from, Role::Unit, block), "{from:?}");
    }
    for from in [
        Role::Unit,
        Role::UnitModel,
        Role::HardwareDriver,
        Role::ChipAdapter,
    ] {
        assert!(role_allows(from, Role::UnitOrder, order), "{from:?}");
    }
    assert!(role_allows(
        Role::UnitOrder,
        Role::Portable,
        "portable/values/bounded"
    ));
    for (to, path) in [
        (Role::HardwareAccess, "portable/machine/mmio"),
        (Role::Unit, "ip/espressif/wifi-mac/block"),
        (Role::Root, "soc/espressif/esp32s31/root"),
    ] {
        assert!(!role_allows(Role::UnitOrder, to, path), "{path}");
    }
}

/// A unit's driver knows its block and no chip: what lies in other blocks' words its chip gives it,
/// by the block's own interface.
#[test]
fn a_unit_s_driver_stands_on_its_block_and_names_no_chip() {
    let driver = "ip/espressif/ecc/driver";
    assert_eq!(role(driver), Some(Role::UnitDriver));
    // A chip's drivers know more than it and take it as it is; the root gives what it stands on.
    for from in [Role::HardwareDriver, Role::ChipAdapter] {
        assert!(role_allows(from, Role::UnitDriver, driver), "{from:?}");
    }
    assert!(!role_allows(Role::Root, Role::UnitDriver, driver));
    for (to, path) in [
        (Role::Unit, "ip/espressif/ecc/block"),
        (Role::Portable, "portable/crypto/contracts/engine"),
        (Role::HardwareAccess, "portable/machine/mmio"),
    ] {
        assert!(role_allows(Role::UnitDriver, to, path), "{path}");
    }
    for (to, path) in [
        (Role::Pac, "soc/espressif/esp32s31/pac"),
        (Role::Root, "soc/espressif/esp32s31/root"),
        (Role::ChipBlock, "soc/espressif/esp32s31/ip/hp-sys/block"),
        (Role::Facts, "soc/espressif/esp32s31/knowledge"),
        (Role::HardwareDriver, "soc/espressif/family/boot"),
        (Role::UnitDriver, driver),
        (Role::UnitModel, "ip/espressif/ecc/model"),
    ] {
        assert!(!role_allows(Role::UnitDriver, to, path), "{path}");
    }
    assert!(role_allows(Role::Composition, Role::UnitDriver, driver));
    for from in [Role::Unit, Role::Pac, Role::Root, Role::HilImage] {
        assert!(!role_allows(from, Role::UnitDriver, driver), "{from:?}");
    }
}

/// A model is the component `model` of its unit's or its block's directory,
/// whatever its package is named.
#[test]
fn a_model_is_the_model_component_of_its_unit_s_directory() {
    assert_eq!(
        role("soc/espressif/esp32s31/ip/modem-syscon/model"),
        Some(Role::BlockModel)
    );
    assert_eq!(role("ip/another/unit/model"), Some(Role::UnitModel));
    assert_eq!(role("ip/another/testing/words"), Some(Role::UnitModel));
    assert_eq!(
        role("soc/espressif/esp32s31/ip/modem-syscon/block"),
        Some(Role::ChipBlock)
    );
    assert_eq!(role("soc/espressif/esp32s31/ip/modem-syscon"), None);
    assert_eq!(
        role("soc/espressif/esp32s31/testing/models"),
        Some(Role::ChipModels)
    );
    assert_eq!(role("ip/another/unit/model/extra"), None);
}

/// A unit's model stands on its unit, values and the journal; a chip's
/// block's on the PAC, its block and the journal; the chip's composition joins
/// them.
#[test]
fn the_models_edges_keep_a_unit_s_model_off_the_chip() {
    assert!(role_allows(
        Role::BlockModel,
        Role::Pac,
        "soc/espressif/esp32s31/pac"
    ));
    assert!(role_allows(
        Role::BlockModel,
        Role::TestSupport,
        "portable/machine/model"
    ));
    assert!(!role_allows(Role::BlockModel, Role::Unit, "ip/v/u/block"));
    assert!(!role_allows(
        Role::BlockModel,
        Role::UnitModel,
        "ip/v/u/model"
    ));
    assert!(role_allows(Role::UnitModel, Role::Unit, "ip/v/u/block"));
    assert!(role_allows(
        Role::UnitModel,
        Role::TestSupport,
        "portable/machine/model"
    ));
    assert!(!role_allows(
        Role::UnitModel,
        Role::Pac,
        "soc/espressif/esp32s31/pac"
    ));
    assert!(!role_allows(Role::Unit, Role::UnitModel, "ip/v/u/model"));
    let words = "ip/v/testing/words";
    assert!(role_allows(Role::UnitModel, Role::UnitModel, words));
    let other = "ip/v/other/model";
    assert!(!role_allows(Role::UnitModel, Role::UnitModel, other));
    assert!(!role_allows(Role::Unit, Role::UnitModel, words));
    assert!(role_allows(
        Role::ChipModels,
        Role::UnitModel,
        "ip/v/u/model"
    ));
    assert!(role_allows(
        Role::ChipModels,
        Role::BlockModel,
        "soc/espressif/esp32s31/ip/b/model"
    ));
    assert!(!role_allows(
        Role::ChipBlock,
        Role::BlockModel,
        "soc/espressif/esp32s31/ip/b/model"
    ));
    assert!(!role_allows(
        Role::IpDriver,
        Role::UnitModel,
        "ip/v/u/model"
    ));
}
