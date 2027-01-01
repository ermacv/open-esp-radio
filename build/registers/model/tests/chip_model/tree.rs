//! The tree of the peripherals: what a root that names its buses says of each instance.

use super::*;
use oer_build_registers_model::chip_model::{Absent, Block, Feed, Joined};

const BUSES: &str = r#"
[[buses]]
name = "NEAR"
ranges = [{ from = 0x60000000, to = 0x60009000 }, { from = 0x6000a000, to = 0x6000b000 }]
sources = ["SRC_BASE"]

[[buses]]
name = "FAR"
ranges = [{ from = 0x60009000, to = 0x6000a000 }, { from = 0x6000c000, to = 0x6000d000 }]
sources = ["SRC_BASE"]

[[power-domains]]
name = "MAIN"
off-in-sleep = "TIMG1.T0.CONFIG.EN"
after = ["SIDE"]
sources = ["SRC_HEADER"]

[[power-domains]]
name = "SIDE"
sources = ["SRC_HEADER"]

[[clock-sources]]
name = "XTAL"
sources = ["SRC_HEADER"]

[[clock-sources]]
name = "PLL"
parent = "XTAL"
sources = ["SRC_HEADER"]

[[clock-sources]]
name = "CPU"
selector = { field = "TIMG0.REGCLK_0.DIV", inputs = { 0 = "XTAL", 1 = "PLL" } }
sources = ["SRC_HEADER"]

[[instances]]
name = "PULSE"
type = { unread = "no code touches it" }
base = 0x6000c000
extent = { size = 0x1000 }
sources = ["SRC_BASE"]
clocks = [{ role = "bus", field = "TIMG0.T0.CONFIG.EN", feed = "CPU", sources = ["SRC_HEADER"] }]
resets = { none = ["SRC_HEADER"] }
power-domains = [{ name = "MAIN", sources = ["SRC_USE"] }]

[[dma-requests]]
controller = "BLE"
number = 2
direction = "out"
instance = "PULSE"
part = "a"
sources = ["SRC_HEADER"]

[[dma-requests]]
controller = "BLE"
number = 2
direction = "in"
instance = "TIMG0"
sources = ["SRC_HEADER"]

[[dma-requests]]
controller = "BLE"
number = 2
direction = "out"
instance = "PULSE"
part = "b"
sources = ["SRC_HEADER"]

[[sleep-maps]]
name = "BUS"
fields = ["TIMG0.T0.CONFIG.EN", "TIMG0.REGCLK_0.DIV"]
gates = [
  { bit = 0, name = "FIRST", of = ["TIMG0", "TIMG1"] },
  { bit = 1, name = "SECOND", of = ["BLE"], doubt = "two have it" },
  { bit = 1, name = "THIRD", of = { unknown = "the header" }, doubt = "two have it" },
  { bit = 2, name = "FOURTH", of = { none = ["SRC_HEADER"] } },
]
sources = ["SRC_HEADER"]

[[interrupts]]
name = "PULSE_A"
source = 0
instance = "PULSE"
sources = ["SRC_HEADER"]

[[interrupts]]
name = "PULSE_B"
source = 1
instance = "PULSE"
sources = ["SRC_HEADER"]
"#;

/// What the fixture's three instances say of the tree.
const UNKNOWN: &str = "clocks = { unknown = \"the header\" }\nresets = { unknown = \"the header\" }\n\
     power-domains = { unknown = \"the header\" }\n";

/// The fixture with a tree: its buses, a domain and one instance nobody has read.
fn planted() -> TestResult<Fixture> {
    let fixture = Fixture::new()?;
    for name in ["TIMG0", "TIMG1", "BLE"] {
        let row = format!("[[instances]]\nname = \"{name}\"\n");
        fixture.edit("root.toml", &row, &format!("{row}{UNKNOWN}"))?;
    }
    for source in [0, 1] {
        let row = format!(
            "\n[[unbound-interrupts]]\nsource = {source}\nname = \"UNBOUND_{source}\"\n\
             reason = \"No owner in the synthetic fixture.\"\nsources = [\"SRC_HEADER\"]\n"
        );
        fixture.edit("root.toml", &row, "")?;
    }
    let enable = "name = \"EN\"\nbits = \"31\"\nclass = \"plain\"";
    fixture.edit(
        "types/timg.toml",
        enable,
        &format!(
            "{enable}\nvalues = [{{ name = \"OFF\", value = 0 }}, {{ name = \"ON\", value = 1 }}]"
        ),
    )?;
    let root = fixture.read("root.toml")?;
    fixture.write("root.toml", &format!("{root}{BUSES}"))?;
    Ok(fixture)
}

#[test]
fn an_unread_instance_has_its_joins_and_no_word() -> TestResult {
    let model = planted()?.load()?;
    let pulse = model
        .instances()
        .iter()
        .find(|instance| instance.name == "PULSE")
        .ok_or("no PULSE")?;
    assert_eq!(pulse.block, Block::Unread("no code touches it".to_owned()));
    assert!(
        model
            .registers()
            .iter()
            .all(|register| register.instance != "PULSE")
    );
    assert_eq!(
        model
            .interrupts()
            .iter()
            .filter(|interrupt| interrupt.instance == "PULSE")
            .count(),
        2
    );
    let bus = model.bus_of(pulse).ok_or("no bus")?;
    assert_eq!(bus.name, "FAR");
    let [clock] = &*pulse.clocks else {
        return Err("one clock".into());
    };
    assert_eq!(clock.feed, Some(Feed::Clock("CPU".to_owned())));
    assert!(
        matches!(&pulse.resets, Joined::Absent(Absent::None(sources)) if sources == &["SRC_HEADER"])
    );
    assert_eq!(pulse.power_domains.len(), 1);
    Ok(())
}

/// Each way in which a row of the tree is not whole, or says what is not there.
#[test]
fn a_tree_has_no_gap() -> TestResult {
    let ble = "name = \"BLE\"\nclocks = { unknown = \"the header\" }\n";
    for (from, to, reason) in [
        (ble, "name = \"BLE\"\n", "clocks: has no row"),
        (
            ble,
            "name = \"BLE\"\nclocks = { unknown = \" \" }\n",
            "tells what was searched",
        ),
        (
            "resets = { none = [\"SRC_HEADER\"] }",
            "resets = { none = [] }",
            "sources",
        ),
        (
            "power-domains = [{ name = \"MAIN\"",
            "power-domains = [{ name = \"NONE\"",
            "names no power domain",
        ),
        ("feed = \"CPU\", ", "", "what it lets through"),
        ("feed = \"CPU\"", "feed = \"NONE\"", "unknown clock source"),
        (
            "{ unread = \"no code touches it\" }",
            "{ unread = \"\" }",
            "needs its reason",
        ),
        (
            "base = 0x6000c000",
            "base = 0x6000c800",
            "in no range of a bus",
        ),
        (
            "to = 0x60009000 }",
            "to = 0x60009004 }",
            "overlaps bus NEAR",
        ),
        ("after = [\"SIDE\"]", "after = [\"MAIN\"]", "after itself"),
        (
            "after = [\"SIDE\"]",
            "after = [\"NONE\"]",
            "no power domain",
        ),
        (
            "TIMG1.T0.CONFIG.EN",
            "TIMG1.T0.CONFIG.NONE",
            "names no expanded",
        ),
        ("1 = \"PLL\"", "1 = \"CPU\"", "comes of itself"),
        ("1 = \"PLL\"", "1 = \"NONE\"", "unknown selector input"),
        ("part = \"b\"", "part = \"a\"", "stands for PULSE too"),
        ("direction = \"in\"\n", "", "stands for PULSE too"),
        (
            "controller = \"BLE\"",
            "controller = \"NONE\"",
            "names instance \"NONE\"",
        ),
        ("{ bit = 0", "{ bit = 3", "has no row of bit 0"),
        ("{ bit = 2", "{ bit = 9", "outside its fields"),
        (
            "of = [\"BLE\"], doubt = \"two have it\"",
            "of = [\"BLE\"]",
            "two rows of bit 1",
        ),
        (
            "of = [\"BLE\"]",
            "of = [\"NONE\"]",
            "names instance \"NONE\"",
        ),
        ("of = [\"BLE\"]", "of = []", "of nobody, and no reason"),
        (
            "doubt = \"two have it\"",
            "doubt = \" \"",
            "a doubt says why",
        ),
        (
            "name = \"PULSE_A\"\nsource = 0\ninstance = \"PULSE\"",
            "name = \"PULSE_A\"\nsource = 0\ninstance = \"PULSE\"\noutput = \"A\"",
            "is unread",
        ),
    ] {
        let fixture = planted()?;
        fixture.edit("root.toml", from, to)?;
        let error = fixture.rejection()?.to_string();
        assert!(error.contains(reason), "{to}: {error}");
    }
    Ok(())
}

/// A root without buses states no tree, so a row of one is an error and not a half of one.
#[test]
fn a_root_without_buses_has_no_joins_of_a_tree() -> TestResult {
    let row = "[[instances]]\nname = \"BLE\"\n";
    for said in [
        "resets = { unknown = \"the header\" }\n",
        "power-domains = { unknown = \"the header\" }\n",
    ] {
        let error = rejected("root.toml", row, &format!("{row}{said}"))?;
        assert!(matches!(error.kind, ErrorKind::Tree(_)), "{error}");
    }
    Ok(())
}
