//! Renders what each unit's facts (`../../<unit>/facts/`) say of its words, by the register shape's tool.
use std::path::{Path, PathBuf};

/// The units whose tests read their tables.
const UNITS: &[&str] = &[
    "aes",
    "bus-monitor",
    "cache",
    "coex",
    "ecc",
    "fe",
    "i2c-ana-mst",
    "i2c-ana-mst-mem",
    "lp-ana",
    "modem-pwr",
    "pvt",
    "rtc-wdt",
    "sha",
    "spi-mem-c",
    "spi-mem-s",
    "spi1-mem-c",
    "spi1-mem-s",
    "systimer",
    "timg",
    "tsens",
    "usb-serial-jtag",
    "wifi-bb",
    "wifi-mac",
];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("cargo sets OUT_DIR")?);
    let family = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let units: Vec<PathBuf> = UNITS.iter().map(|unit| family.join(unit)).collect();
    for facts in oer_build_registers_shape::words::render_into(&units, &out)? {
        println!("cargo:rerun-if-changed={}", facts.display());
    }
    Ok(())
}
