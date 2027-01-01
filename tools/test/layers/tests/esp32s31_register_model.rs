//! The ESP32-S31 chip root and its block types (`soc/espressif/esp32s31/registers/
//! {chip.toml,types/,layouts/}`) load through the block-type loader with
//! every evidence catalog beside them: the vendor blocks the import spec
//! names, the curated blocks no vendor header describes, the analog-I2C
//! space and the placed memory layouts. The ownership policy
//! (`policy.toml`) loads over that root.
//!
//! The committed model is the subject: the test reads the checkout through
//! `Host`, as `oer_build_registers_model::Chip::load` reads it for the
//! generator.

use std::path::{Path, PathBuf};

use oer_build_registers_model::{
    Chip, RegisterEvidenceSet,
    chip_model::{ChipModel, ControlKind, Location},
    chip_policy::{ChipPolicy, Claim, Holder},
};
use oer_build_registers_shape::mmio::FieldClass;
use oer_os_files::{FileSystem as _, Host, Memory};

/// The checkout this test is built from.
fn root() -> PathBuf {
    Host.canonicalize(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
        .expect("the checkout's root")
}

/// The chip's register directory.
fn registers() -> PathBuf {
    Chip::directory(&root(), "esp32s31")
}

/// The chip's evidence catalogs and root, as the generator loads them.
fn chip() -> Chip {
    Chip::load(&Host, &root(), "esp32s31").expect("the chip's register model loads")
}

fn evidence() -> RegisterEvidenceSet {
    chip().evidence
}

fn model() -> ChipModel {
    chip().model
}

/// The checkout's files a chip's model and facts are read from, in memory
/// below `/checkout`: what the stand's service carries.
fn carried() -> (Memory, PathBuf, Vec<PathBuf>) {
    let (fs, root) = (Memory::new(), PathBuf::from("/checkout"));
    let files = oer_build_chip_profile::service_inputs(&Host, &self::root())
        .expect("the files the service reads");
    for file in &files {
        let bytes = Host.read(&self::root().join(file)).expect("a listed file");
        fs.put(&root.join(file), &bytes).expect("a file in memory");
    }
    (fs, root, files)
}

/// The PAC's recipe reruns on `Chip::inputs`: every file of the chip's
/// registers, of a unit and of a device it takes lies below one of them.
#[test]
fn the_model_names_every_place_it_is_read_from() {
    let (fs, root, files) = carried();
    let chip = Chip::load(&fs, &root, "esp32s31").expect("the model loads from the carried files");
    for file in files.iter().filter(|file| {
        file.starts_with("soc/espressif/esp32s31/registers")
            || file.starts_with("ip")
            || file.starts_with("devices")
    }) {
        assert!(
            chip.inputs
                .iter()
                .any(|input| root.join(file).starts_with(input)),
            "{} is below no input: {:?}",
            file.display(),
            chip.inputs
        );
    }
}

/// The model is held against the facts where it is loaded, so no reader of
/// it, the PAC's recipe among them, takes one that disagrees.
#[test]
fn a_model_that_disagrees_with_its_facts_does_not_load() {
    let (fs, root, _) = carried();
    let path = root.join("soc/espressif/esp32s31/facts/chip.toml");
    let facts = String::from_utf8(fs.read(&path).expect("the facts")).expect("text");
    let named = "power-on = \"CHIP_POWER_ON\"";
    assert_eq!(facts.matches(named).count(), 1);
    let edited = facts.replace(named, "power-on = \"NO_SUCH_VALUE\"");
    fs.put(&path, edited.as_bytes()).expect("the edited facts");
    let error = Chip::load(&fs, &root, "esp32s31")
        .err()
        .expect("the facts name a value the model lacks")
        .to_string();
    assert!(error.contains("power-on` NO_SUCH_VALUE"), "{error}");
}

#[test]
fn the_bootstrap_soc_owner_holds_filters_and_trng_configuration() {
    let evidence = evidence();
    let model = model();
    let policy = ChipPolicy::load(&Host, &registers().join("policy.toml"), &model, &evidence)
        .expect("the SoC initialization policy loads");
    let owner = |word: &str| {
        let Some(Claim::Whole(Holder::Part(id))) = policy.claim(word) else {
            panic!("{word} has one whole-word owner");
        };
        policy.partitions()[id.partition].member.as_str()
    };
    for instance in ["LP_APM", "HP_APM", "HP_MEM_APM"] {
        let block = model
            .instances()
            .iter()
            .find(|block| block.name == instance)
            .expect("the root places the APM filter");
        assert!(block.extent.partial);
        assert!(!block.extent.sources.is_empty());
        assert_eq!(owner(&format!("{instance}.FUNC_CTRL")), "soc");
    }
    for word in [
        "TRNG.INT_RAW",
        "TRNG.CRC_SYNC_DATA",
        "TRNG.CONF",
        "TRNG.DEBUG_CONF",
        "TRNG.DATE",
        "LP_PERICLKRST.RNG_CTRL",
    ] {
        assert_eq!(owner(word), "entropy", "{word}");
    }
    let entropy = policy
        .partitions()
        .iter()
        .find(|partition| partition.member == "entropy")
        .expect("the entropy reader exists");
    let trng = entropy
        .parts
        .iter()
        .find(|part| part.name == "Trng")
        .expect("the entropy reader has its status view");
    assert_eq!(trng.observes, ["CONF", "DEBUG_CONF"]);
    for word in [
        "LP_SYS.LP_SYSTEM_REG_SYS_CTRL",
        "LP_SYS.LP_SYSTEM_REG_BOOT_ADDR_HP_CORE1",
        "PMU.CPU_STALL_SW",
        "HP_SYS.HP_CPU_CORESTALLED_ST",
        "HP_SYS_CLKRST.HPCORE1_CTRL0",
        "LP_AON_CLKRST.LP_AONCLKRST_HPCORE1_RESET_CTRL",
    ] {
        assert_eq!(owner(word), "core_control", "{word}");
    }
}

#[test]
fn the_esp32s31_root_binds_every_interrupt_source() {
    let model = model();
    let mut covered = model
        .interrupts()
        .iter()
        .map(|source| u32::from(source.source))
        .chain(
            model
                .unbound_interrupts()
                .iter()
                .map(|source| u32::from(source.source)),
        )
        .collect::<Vec<_>>();
    covered.sort();
    assert_eq!(
        covered,
        (0..model.interrupt_sources().count).collect::<Vec<_>>()
    );
    assert!(
        model
            .unbound_interrupts()
            .iter()
            .all(|source| !source.reason.trim().is_empty())
    );
}

#[test]
fn the_existing_uart0_contract_consumer_has_an_imported_interrupt_owner() {
    let model = model();
    let uart = model
        .instances()
        .iter()
        .find(|instance| instance.name == "UART0")
        .expect("the PAC soc_tests UART0 consumer is in the import boundary");
    let of = uart.block.type_name().expect("UART0 is read");
    assert!(!model.types()[of].elements.is_empty());
    assert!(
        model
            .interrupts()
            .iter()
            .any(|source| source.name == "UART0" && source.instance == uart.name)
    );
}

#[test]
fn the_curated_radio_blocks_are_placed_and_own_their_interrupts() {
    let model = model();
    for (name, base) in [
        ("FE", 0x2010_0000),
        ("BT_MAC", 0x2010_1000),
        ("BT_BB", 0x2010_2000),
        ("IEEE802154", 0x2010_3000),
        ("WIFI_MAC", 0x2010_4000),
        ("WIFI_BB", 0x2010_7000),
        ("MODEM_PWR", 0x2010_D000),
        ("COEX", 0x2010_F400),
        ("CLIC", 0x1080_0000),
    ] {
        let instance = model
            .instances()
            .iter()
            .find(|instance| instance.name == name)
            .unwrap_or_else(|| panic!("the root places {name}"));
        assert_eq!(instance.base, base, "{name}");
        assert!(instance.extent.partial, "{name} is known only in part");
    }
    for (source, instance, output) in [
        (120, "WIFI_MAC", Some("PRIMARY")),
        (122, "MODEM_PWR", Some("WIFI_PWR")),
        (124, "BT_MAC", Some("PRIMARY")),
        (133, "BT_MAC", Some("NRT")),
        (132, "IEEE802154", None),
    ] {
        let bound = model
            .interrupts()
            .iter()
            .find(|interrupt| interrupt.source == source)
            .unwrap_or_else(|| panic!("source {source} is bound"));
        assert_eq!(bound.instance, instance);
        assert_eq!(bound.output.as_deref(), output);
    }
}

#[test]
fn curated_registers_keep_their_absolute_words() {
    let model = model();
    let address = |identity: &str| {
        model
            .registers()
            .iter()
            .find(|register| register.identity == identity)
            .map(|register| register.location)
            .unwrap_or_else(|| panic!("{identity} is expanded"))
    };
    // A curated slice merged into its vendor block keeps the vendor name.
    assert_eq!(
        address("PMU.HP_ACTIVE_HP_CK_POWER"),
        Location::Mmio {
            address: 0x2070_401C
        }
    );
    // A positional opaque name takes its offset from the block's base.
    assert_eq!(
        address("WIFI_BB.WORD_1010_OPAQUE"),
        Location::Mmio {
            address: 0x2010_8010
        }
    );
    assert!(
        model
            .analog_instances()
            .iter()
            .any(|instance| instance.name == "BBPLL")
    );
}

#[test]
fn unestablished_facts_stay_unestablished() {
    use oer_build_registers_evidence::{
        FactAccuracy, FactCompleteness, FactProvenance, NameOrigin,
    };

    let model = model();
    // A curated name without its own source cites the record that found the
    // entity, its register's or its slice's; its behavior and name are
    // reconstructed, so accuracy and completeness stay unknown.
    let found_by = |identity: &str, source: &str| {
        let review = model
            .register(identity)
            .map(|register| &register.review)
            .or_else(|| model.field(identity).map(|field| &field.review))
            .expect("the entity exists");
        assert!(review.sources.iter().any(|s| s == source), "{identity}");
        assert_eq!(
            review.provenance,
            Some(FactProvenance::Observed),
            "{identity}"
        );
        assert_eq!(review.accuracy, Some(FactAccuracy::Unknown), "{identity}");
        assert_eq!(
            review.completeness,
            Some(FactCompleteness::Unknown),
            "{identity}"
        );
        assert_eq!(review.naming, Some(NameOrigin::Descriptive), "{identity}");
    };
    found_by(
        "WIFI_MAC.CTS_INTERRUPT.VALUE",
        "BLOB_LIBPP_PP_DEBUG_HW_STATISTICS",
    );
    found_by("WIFI_MAC.BITMAP_HIGH", "BLOB_LIBPP_DBG_READ_INTERNAL_TXBA");
    found_by(
        "WIFI_MAC.BITMAP_HIGH.BITMAP",
        "BLOB_LIBPP_DBG_READ_INTERNAL_TXBA",
    );
    let class = |identity: &str| model.field(identity).expect("the field exists").class;
    // No source states the access of this analog field.
    assert_eq!(
        class("MPLL.I2C_MPLL_IR_CAL_EXT_CAP.I2C_MPLL_IR_CAL_EXT_CAP"),
        FieldClass::Unknown
    );
    // The header's class stands against an observed read-modify-write.
    for field in [
        "TIE_HIGH_XPD_BB_I2C",
        "TIE_HIGH_XPD_XTALX2",
        "TIE_HIGH_XPD_XTAL",
    ] {
        assert_eq!(
            class(&format!("PMU.IMM_HP_CK_POWER_0.{field}")),
            FieldClass::WriteTrigger
        );
    }
    // A header-reserved bit the ROM writes and never reads.
    for host in ["I2C0_CTRL", "I2C1_CTRL"] {
        let field = model
            .field(&format!("I2C_ANA_MST.{host}.START_OR_RESET"))
            .expect("the reset bit exists");
        assert_eq!(field.class, FieldClass::WriteOnly);
        assert!(
            field
                .review
                .sources
                .iter()
                .any(|source| source == "ROM_REV0_PHY_I2C")
        );
    }
}

#[test]
fn the_esp32s31_policy_loads_over_the_root() {
    let evidence = evidence();
    let model = model();
    let policy = ChipPolicy::load(&Host, &registers().join("policy.toml"), &model, &evidence)
        .unwrap_or_else(|error| panic!("the policy loads: {error}"));
    // The interrupt handler's side holds the event word.
    let Some(Claim::Whole(Holder::Part(irq))) = policy.claim("IEEE802154.EVENT_STATUS") else {
        panic!("a part holds the IEEE 802.15.4 event word");
    };
    assert!(policy.part(*irq).expect("the holder is a part").isr_side);
    // Radio words are held whole by their distinct functional owners.
    let word_owner = |word: &str| {
        let Some(Claim::Whole(Holder::Part(id))) = policy.claim(word) else {
            panic!("{word} has one whole-word owner");
        };
        policy.part(*id).expect("the owner is a part").name.as_str()
    };
    for (word, expected) in [
        ("MODEM_SYSCON.CLK_CONF", "ModemSysconClocks"),
        ("MODEM_SYSCON.CLK_CONF1", "ModemSysconClocks"),
        ("MODEM_SYSCON.CLK_CONF_POWER_ST", "ModemSysconClocks"),
        ("MODEM_SYSCON.MODEM_RST_CONF", "ModemSysconResets"),
        ("MODEM_SYSCON.WIFI_BB_CFG", "ModemSysconRadio"),
        ("MODEM_LPCON.LP_TIMER_CONF", "BluetoothLpTimerClock"),
        ("MODEM_LPCON.COEX_LP_CLK_CONF", "CoexLpClock"),
        ("MODEM_LPCON.WIFI_LP_CLK_CONF", "ModemLpconPower"),
        ("MODEM_LPCON.MODEM_32K_CLK_CONF", "ModemLpconPower"),
        ("MODEM_LPCON.CLK_CONF_POWER_ST", "ModemLpconPower"),
        (
            "LP_AON_CLKRST.LP_AONCLKRST_ROOT_CLK_CONF",
            "LpAonRadioClock",
        ),
        (
            "LP_AON_CLKRST.LP_AONCLKRST_RTC_SAR2_PWDET_CCT",
            "LpAonClkrst",
        ),
    ] {
        assert_eq!(word_owner(word), expected, "{word}");
    }
    let timer_count = model
        .registers()
        .iter()
        .filter(|register| register.instance == "COEX" && register.key == "CONFIGURATION%s")
        .count();
    for timer in 0..timer_count {
        let expected = match timer {
            5 => Some("PhyGrantProtectTimer"),
            // The vendor's for a transmitted Null, which nothing of ours sets: the unit's facts leave
            // it undivided, so the chip has no owner to name.
            6 => None,
            _ => Some("CoexPolicyTimers"),
        };
        for register in [
            "CONFIGURATION",
            "SECONDARY_TARGET",
            "ENABLE_CONTROL",
            "DISABLE_CONTROL",
        ] {
            let word = format!("COEX.{register}{timer}");
            match expected {
                Some(expected) => assert_eq!(word_owner(&word), expected, "{word}"),
                None => assert!(policy.claim(&word).is_none(), "{word}"),
            }
        }
    }
    // The split trigger word: each channel's owner holds its own bits.
    let Some(Claim::Fields(fields)) = policy.claim("MODEM_ETM.CHANNEL_ENABLE_SET") else {
        panic!("the channel-enable set word is split by field");
    };
    let holder = |field: &str| match fields[field] {
        Holder::Part(id) => policy.part(id).expect("a part").name.as_str(),
        Holder::Unclaimed(_) => panic!("{field} is held"),
    };
    assert_eq!(holder("CH0"), "ModemEtmIeee802154");
    assert_eq!(holder("CH2"), "ModemEtmBluetoothPhy");
    assert_eq!(holder("CH7"), "ModemEtmBluetooth");
    // The counter latch every context reads stays shared: its update
    // strobe writes zero into the write-one-to-clear valid flag.
    let Some(Claim::Whole(Holder::Part(counter))) = policy.claim("SYSTIMER.UNIT0_OP") else {
        panic!("a part holds the counter latch");
    };
    let latch = policy
        .part(*counter)
        .and_then(|part| part.division.as_deref())
        .expect("the part is a division of the timer's unit");
    let timer = model.unit_of("SYSTIMER").expect("the timer is a unit");
    assert!(timer.unit.division(latch).expect("its division").shared);
    let class = |identity: &str| model.field(identity).expect("the field exists").class;
    assert_eq!(
        class("SYSTIMER.UNIT0_OP.TIMER_UNIT0_VALUE_VALID"),
        FieldClass::WriteOneToClear
    );
    // The header's read-only high byte of the read mask's word has no setter.
    assert_eq!(
        class("I2C_ANA_MST.ANA_CONF1.ANA_STATUS1"),
        FieldClass::ReadOnly
    );
    // Words no transaction reaches are unclaimed, not an owner's.
    assert!(matches!(
        policy.claim("MODEM_ETM.WORD_0144_OPAQUE"),
        Some(Claim::Whole(Holder::Unclaimed(_)))
    ));
    // A vendor block without a driver is unclaimed, not a catch-all part.
    assert!(matches!(
        policy.claim("UART0.FIFO"),
        Some(Claim::Whole(Holder::Unclaimed(_)))
    ));
}

#[test]
fn timg0_keeps_its_bus_timer_watchdog_gates_and_group_reset() {
    let model = model();
    for (kind, role, field) in [
        (ControlKind::Clock, "bus", "REG_TIMERGRP0_APB_CLK_EN"),
        (ControlKind::Clock, "t0", "REG_TIMERGRP0_T0_CLK_EN"),
        (ControlKind::Clock, "t1", "REG_TIMERGRP0_T1_CLK_EN"),
        (ControlKind::Clock, "wdt", "REG_TIMERGRP0_WDT_CLK_EN"),
        (ControlKind::Reset, "group", "REG_TIMERGRP0_RST_EN"),
    ] {
        let link = model
            .controls()
            .iter()
            .find(|link| link.instance == "TIMG0" && link.kind == kind && link.role == role)
            .expect("TIMG0 has the sourced control role");
        assert_eq!(
            link.field.identity,
            format!("HP_SYS_CLKRST.TIMERGRP0_CTRL0.{field}")
        );
        assert!(!link.sources.is_empty());
    }
    let timer_mux = model
        .controls()
        .iter()
        .find(|link| link.instance == "TIMG0" && link.kind == ControlKind::Mux && link.role == "t0")
        .expect("TIMG0 has its T0 source selector");
    assert_eq!(
        timer_mux
            .inputs
            .iter()
            .map(|(code, name)| (*code, name.as_str()))
            .collect::<Vec<_>>(),
        [(0, "XTAL"), (1, "RC_FAST"), (2, "REF_F80M")]
    );
    // The vendor's watchdog runs on XTAL from the select's reset value, which it never
    // writes: that is code 0 of the group whose select our start stores, and no other
    // code. Of timer group 0's select nothing is stated.
    let watchdog = |instance: &str| {
        model
            .controls()
            .iter()
            .find(|link| {
                link.instance == instance && link.kind == ControlKind::Mux && link.role == "wdt"
            })
            .map(|link| {
                link.inputs
                    .iter()
                    .map(|(code, name)| (*code, name.as_str()))
                    .collect::<Vec<_>>()
            })
    };
    assert_eq!(watchdog("TIMG1"), Some(vec![(0, "XTAL")]));
    assert_eq!(watchdog("TIMG0"), None);
}

#[test]
fn root_controls_keep_policy_dependencies_and_unestablished_relations_absent() {
    let model = model();
    assert!(
        model
            .gate_groups()
            .iter()
            .all(|group| group.name != "SOC_PLL_SOURCE_CG")
    );
    let pad_gate = "HP_SYS_CLKRST.MSPI_PAD_CTRL0.REG_MSPI_PAD_CTRL_APB_CLK_EN";
    let pad_users = model
        .controls()
        .iter()
        .filter(|link| link.field.identity == pad_gate)
        .map(|link| (link.instance.as_str(), link.kind, link.role.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(pad_users, [("IOMUX_MSPI_PIN", ControlKind::Clock, "bus")]);
    assert!(
        model
            .shared_controls()
            .iter()
            .all(|shared| shared.field != pad_gate)
    );
    assert!(!model.controls().iter().any(|link| {
        link.instance == "EFUSE" && link.kind == ControlKind::Clock && link.role == "core"
    }));

    let spi1 = model
        .controls()
        .iter()
        .filter(|link| link.instance == "SPI1")
        .collect::<Vec<_>>();
    // Three gates of the vendor's, the selector before the core's, and the two resets that a
    // stand run showed to clear both controllers' words.
    let source = |kind| match kind {
        ControlKind::Clock => "ESP_IDF_4D59230D_S31_SPIMEM_FLASH_LL_H_L810",
        ControlKind::Mux => "ESP_IDF_4D59230D_S31_MSPI_LL_H_L202",
        _ => "HW_S31_FLASH_RESET_WORDS_20261221",
    };
    let count = |kind| spi1.iter().filter(|link| link.kind == kind).count();
    assert_eq!(
        [ControlKind::Clock, ControlKind::Mux, ControlKind::Reset].map(count),
        [3, 1, 2]
    );
    assert_eq!(spi1.len(), 6);
    for link in spi1 {
        assert!(link.sources.iter().any(|cited| cited == source(link.kind)));
        let shared = model
            .shared_controls()
            .iter()
            .find(|shared| shared.field == link.field.identity)
            .expect("the established FLASH control has explicit users");
        assert_eq!(shared.instances, ["SPI0", "SPI1"]);
    }
}

/// A field that the vendor names as a gate or a reset says so by its dictionary, in each block that
/// keeps the clocks and the resets of others: then the model refuses the one that nobody is bound
/// to. A bit that forces a clock on, or that keeps a block out of a reset, is neither.
#[test]
fn every_switch_of_a_keeper_says_what_it_is() {
    let model = model();
    let silent = model
        .registers()
        .iter()
        .filter(|register| {
            [
                "HP_SYS_CLKRST",
                "LP_PERICLKRST",
                "LP_AON_CLKRST",
                "CNNT_SYS",
                "HP_ALIVE_SYS",
                "MODEM_SYSCON",
                "MODEM_LPCON",
            ]
            .contains(&register.instance.as_str())
        })
        .flat_map(|register| &register.fields)
        .filter(|field| {
            let name = field.identity.rsplit('.').next().unwrap_or_default();
            // `CLK_EN` by itself is the gate of the block's own registers.
            let own = ["CLK_EN", "REG_CLK_EN", "LP_AONCLKRST_CLK_EN"].contains(&name);
            let named = name.ends_with("_CLK_EN") || name.ends_with("RST_EN");
            named && !own && field.values.is_empty()
        })
        .map(|field| field.identity.as_str())
        .collect::<Vec<_>>();
    assert!(silent.is_empty(), "{silent:?}");
}

#[test]
fn lp_watchdog_slow_clock_link_cites_its_consumer_and_all_established_inputs() {
    let model = model();
    let mux = model
        .controls()
        .iter()
        .find(|link| {
            link.instance == "LP_WDT" && link.kind == ControlKind::Mux && link.role == "slow"
        })
        .expect("RWDT timeout ticks use the RTC slow-clock frequency");
    assert!(
        mux.sources
            .iter()
            .any(|source| source == "ESP_IDF_4D59230D_S31_BOOTLOADER_INIT_C_L95")
    );
    assert_eq!(
        mux.inputs
            .iter()
            .map(|(code, name)| (*code, name.as_str()))
            .collect::<Vec<_>>(),
        [(0, "RC_SLOW"), (1, "XTAL32K"), (3, "OSC_SLOW")]
    );
}

#[test]
fn bluetooth_and_ieee802154_share_the_bt_baseband_gate() {
    let model = model();
    let common = model
        .shared_controls()
        .iter()
        .find(|control| control.name == "BT_I154_COMMON_BB")
        .expect("the common BT/IEEE 802.15.4 baseband gate is explicit");
    assert_eq!(common.field, "MODEM_SYSCON.CLK_CONF1.CLK_BTBB_EN");
    assert_eq!(common.instances, ["BT_BB", "IEEE802154"]);
    for instance in &common.instances {
        assert!(model.controls().iter().any(|link| {
            &link.instance == instance
                && link.kind == ControlKind::Clock
                && link.role == "baseband"
                && link.field.identity == common.field
        }));
    }
}

#[test]
fn modem_power_and_coexistence_keep_pulse_resets_and_the_common_32k_mux() {
    let model = model();
    for (instance, role, field) in [
        ("MODEM_PWR", "wifi", "RST_WIFIPWR"),
        ("MODEM_PWR", "timer", "RST_LP_TIMER"),
        ("COEX", "block", "RST_COEX"),
        ("I2C_ANA_MST", "master", "RST_I2C_MST"),
    ] {
        let reset = model
            .controls()
            .iter()
            .find(|link| {
                link.instance == instance && link.kind == ControlKind::Reset && link.role == role
            })
            .expect("the LPCON pulse reset is sourced");
        assert_eq!(
            reset.field.identity,
            format!("MODEM_LPCON.RST_CONF.{field}")
        );
        assert_eq!(reset.field.class, FieldClass::WriteOnly);
    }
    let common = model
        .shared_controls()
        .iter()
        .find(|control| control.name == "MODEM_32K")
        .expect("the 32 kHz selector is shared");
    assert_eq!(common.instances, ["COEX", "MODEM_PWR"]);
    for instance in &common.instances {
        let mux = model
            .controls()
            .iter()
            .find(|link| {
                &link.instance == instance
                    && link.kind == ControlKind::Mux
                    && link.field.identity == common.field
            })
            .expect("each user links to the common selector");
        assert_eq!(
            mux.inputs
                .iter()
                .map(|(code, name)| (*code, name.as_str()))
                .collect::<Vec<_>>(),
            [(0, "XTAL32K"), (1, "RC32K"), (2, "EXT32K")]
        );
    }
}

#[test]
fn the_thin_renderer_renders_the_esp32s31_root_and_policy() {
    let evidence = evidence();
    let model = model();
    let policy = ChipPolicy::load(&Host, &registers().join("policy.toml"), &model, &evidence)
        .unwrap_or_else(|error| panic!("the policy loads: {error}"));
    let rendered = oer_build_registers_model::chip_render::render(&model, &policy)
        .unwrap_or_else(|error| panic!("the thin PAC renders: {error}"));
    // Each part the policy gives an interrupt serves its source: the
    // handlers' and the software lines'.
    for (part, source) in [
        ("Ieee802154MacIrq", 132),
        ("FromCpu0", 65),
        ("FromCpu3", 68),
    ] {
        let item = format!(
            "impl<P: oer_portable_machine_mmio::Placement> oer_portable_machine_mmio::InterruptSource for {part}<P> {{\nconst SOURCE: oer_portable_machine_mmio::SourceNumber = oer_portable_machine_mmio::SourceNumber::new({source});"
        );
        assert!(rendered.contains(&item), "{item}");
    }
    // The Bluetooth bank acknowledges the primary source 124 and the NRT
    // source 133, so its part serves both and names no single one.
    let bank = "impl<P: oer_portable_machine_mmio::Placement> oer_portable_machine_mmio::InterruptSources for BluetoothInterruptBank<P> {\nconst SOURCES: &'static [oer_portable_machine_mmio::SourceNumber] = &[oer_portable_machine_mmio::SourceNumber::new(124), oer_portable_machine_mmio::SourceNumber::new(133)];";
    assert!(rendered.contains(bank), "{bank}");
    assert!(!rendered.contains(
        "impl<P: oer_portable_machine_mmio::Placement> oer_portable_machine_mmio::InterruptSource for BluetoothInterruptBank<P>"
    ));
    // The irreducible acknowledgements render; ordinary transactions do not.
    assert!(rendered.contains("pub fn clear_bluetooth_primary_baseline_bank_0(&mut self)"));
    assert!(!rendered.contains("fn configure_bluetooth_cte_six_buffer_limit"));
    for item in [
        "pub mod analog_i2c {",
        "pub const BBPLL: Block = Block::new(0x66);",
    ] {
        assert!(rendered.contains(item), "{item}");
    }
    // The DMA window.
    let window = model
        .ram_regions()
        .iter()
        .find(|region| region.name == "dma-window")
        .expect("the S31 names its DMA window");
    assert_eq!((window.base, window.size), (0x2f00_0000, 0x8_0000));
}

/// The family's link requirement on the memory the radio's DMA reaches, that
/// nothing lies at its origin, is what a pointer whose zero is none asks: the
/// memory's first address is the one whose kept bits are zero.
#[test]
fn storage_the_dma_reaches_begins_past_an_origin_that_would_read_as_none() {
    let model = model();
    let asked = model
        .units()
        .values()
        .flat_map(|placed| placed.unit.block().templates.values())
        .flat_map(|register| &register.fields)
        .filter_map(|field| field.pointer.as_ref())
        .any(|pointer| pointer.encoding.zero_is_none);
    let family = oer_build_chip_facts::sections::family().expect("the family's layers");
    let required = family
        .link
        .requirements
        .iter()
        .find(|requirement| requirement.name == "dma")
        .expect("the DMA's requirement")
        .off_origin;
    assert!(asked);
    assert_eq!(required, asked);
}

/// The analog master's facts render its hosts' words written from zero, and the read mask as the ROM stores it: the
/// whole word, whose read-only high byte takes the fixed ones of that store.
#[test]
fn the_analog_master_s_facts_render_its_hosts_words_and_the_read_mask() {
    let unit = oer_build_registers_shape::unit::Unit::load(
        &Host,
        &root().join("ip/espressif/i2c-ana-mst"),
    )
    .expect("the unit loads");
    let rust = unit.render().expect("the unit renders");
    for item in [
        "pub fn write_i2c0_ctrl(",
        "pub fn write_i2c1_ctrl(",
        "pub fn publish_phy_i2c_read_mask(",
        "(0xff000000 | ana_conf1",
    ] {
        assert!(rust.contains(item), "{item}");
    }
}

/// The modem's power block divides its interrupt bank from the rest: its status and its raw word are
/// acknowledged by the division that holds them, and each half's division has its own line.
#[test]
fn the_modem_power_s_facts_render_its_interrupt_bank() {
    let unit =
        oer_build_registers_shape::unit::Unit::load(&Host, &root().join("ip/espressif/modem-pwr"))
            .expect("the unit loads");
    let holder = |form: &str| unit.holder(form).map(|division| division.name.as_str());
    assert_eq!(holder("mac_power_interrupt"), Some("InterruptEvents"));
    assert_eq!(holder("mac_power_interrupt_raw"), Some("InterruptEvents"));
    let line = |name: &str| {
        unit.divisions()
            .iter()
            .find(|division| division.name == name)
            .map(|division| division.interrupt.as_slice())
    };
    assert_eq!(line("InterruptEvents").expect("a division"), ["WIFI_PWR"]);
    assert_eq!(line("LowPowerTimer").expect("a division"), ["LP_TIMER"]);
    let rust = unit.render().expect("the unit renders");
    let item = "pub fn acknowledge_mac_power_interrupt_raw(&self";
    assert!(rust.contains(item), "{item}");
}

/// The Wi-Fi MAC's unit renders the accesses its code stands on: a completion
/// acknowledged by its sample and the queue it consumes, the walker's base as
/// a reference into the instance's memory with the prefix of it, and the
/// append's doorbell.
#[test]
fn the_wifi_mac_s_facts_render_its_accesses() {
    let unit =
        oer_build_registers_shape::unit::Unit::load(&Host, &root().join("ip/espressif/wifi-mac"))
            .expect("the unit loads");
    let completion = unit
        .forms()
        .snapshots
        .iter()
        .find(|snapshot| snapshot.name == "acknowledge_mac_tx_completion")
        .expect("the completion snapshot exists");
    assert_eq!(completion.consumed_fields.len(), 8);
    let holder = |form: &str| unit.holder(form).map(|division| division.name.as_str());
    assert_eq!(holder("acknowledge_mac_tx_completion"), Some("MacWords"));
    assert_eq!(holder("mac_interrupt"), Some("InterruptEvents"));
    let rust = unit.render().expect("the unit renders");
    for item in [
        "pub fn sample_mac_interrupt(&self)",
        "pub fn acknowledge_acknowledge_mac_tx_completion(",
        "pub fn set_address(&mut self, value: oer_portable_memory_dma::DmaRef<super::layouts::WifiRxDmaDescriptor<M>>) -> &mut Self",
        "pub fn set_address_high_prefix(&mut self) -> &mut Self",
        "pub fn rx_control_append_descriptor_reload_pending(&self) -> bool",
        "pub fn trigger_rx_control_append_descriptor_reload(&mut self)",
        "pub fn modify_rx_control(&mut self, change: impl FnOnce(&mut rx_control::W))",
    ] {
        assert!(rust.contains(item), "{item}");
    }
}

/// The unit of the CLIC says what its controller reports of itself, and the chip's facts what the images are made by:
/// each has its source, and they name one number of lines and of control bits.
#[test]
fn the_clic_s_unit_and_the_chip_s_facts_name_one_geometry() {
    let model = model();
    let facts = model.hart_geometry.expect("the chip has its facts");
    let clic = &model.types()["CLIC"];
    let value = clic.templates["INT_INFO"]
        .reset
        .as_ref()
        .expect("the header gives the word's reset")
        .value;
    let field = |name: &str| {
        let register = &clic.templates["INT_INFO"];
        let field = register
            .fields
            .iter()
            .find(|field| field.name == name)
            .expect("the word has the field");
        let (low, width) = oer_build_registers_shape::mmio::parse_bits(&field.bits).expect("bits");
        value >> low.to_u32() & ((1 << width.to_u32()) - 1)
    };
    assert_eq!(
        (field("NUM_INT"), field("CTLBITS")),
        (facts.lines, facts.control_bits)
    );
}
