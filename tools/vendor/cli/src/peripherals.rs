//! The tree of a chip's peripherals against the vendor's own lists.
//!
//! A peripheral that nobody entered is seen by nothing in the model, and neither is a number that
//! a row has wrong. The vendor's lists are the pinned `soc/reg_base.h` (the bases),
//! `hal/gdma_channel.h` (the requests to the DMA controllers) and `soc/pmu_icg_mapping.h` (the
//! gates that a sleep leaves open).

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use oer_build_pins_artifacts::Manifest;
use oer_build_registers_model::{Chip, chip_model::ChipModel};
use oer_host_os_files::Host;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// The vendor's name of a controller's bus and the controller's row.
const CONTROLLERS: [(&str, &str); 3] = [
    ("AHB", "AHB_DMA"),
    ("AXI", "AXI_DMA"),
    ("LP", "LP_AHB_PDMA"),
];

/// The vendor's name of a sleep's map and the map's row.
const MAPS: [(&str, &str); 2] = [("APB", "BUS"), ("FUNC", "FUNCTION")];

/// Compare the rows of `chip` with the vendor's lists.
///
/// # Errors
///
/// The model or a list cannot be read, or they differ.
pub fn check(root: &Path, chip: &str) -> Result<()> {
    let manifest = Manifest::load(root, chip)?;
    let text = |path: String| -> Result<String> {
        let artifact = manifest.artifact(&format!("esp-idf/components/{path}"))?;
        Ok(std::fs::read_to_string(manifest.location(root, artifact)?)?)
    };
    let model = Chip::load(&Host, root, chip)?.model;
    let bases = bases(&text(format!("soc/{chip}/register/soc/reg_base.h"))?)?;
    let requests = requests(&text(format!(
        "esp_hal_dma/{chip}/include/hal/gdma_channel.h"
    ))?)?;
    let gates = gates(&text(format!("soc/{chip}/include/soc/pmu_icg_mapping.h"))?)?;
    let mut differences = base_differences(&model, &bases);
    differences.extend(between("request", &rows_of_requests(&model), &requests));
    differences.extend(between("gate in a sleep", &rows_of_gates(&model), &gates));
    if !differences.is_empty() {
        return Err(format!("the peripherals of {chip}: {}", differences.join("; ")).into());
    }
    println!(
        "{} bases, {} DMA requests and {} gates in a sleep of {chip} are the vendor's",
        bases.len(),
        requests.len(),
        gates.len()
    );
    Ok(())
}

/// Each `#define` of `header` whose name begins with `prefix`: the rest of the name, and the value
/// without what is said of it.
fn defines<'a>(header: &'a str, prefix: &'a str) -> impl Iterator<Item = (&'a str, &'a str)> {
    header.lines().filter_map(move |line| {
        let (name, value) = line
            .strip_prefix("#define")?
            .trim_start()
            .strip_prefix(prefix)?
            .split_once(char::is_whitespace)?;
        let value = value.split_once("/*").map_or(value, |(value, _)| value);
        Some((name, value.trim()))
    })
}

/// The bases by their names. One is a number, another's name, or a sum of the two in brackets, and
/// what it names stands before it.
fn bases(header: &str) -> Result<BTreeMap<String, u64>> {
    let mut found: BTreeMap<String, u64> = BTreeMap::new();
    for (name, value) in defines(header, "DR_REG_") {
        let Some(name) = name.strip_suffix("_BASE") else {
            continue;
        };
        let sum = value.trim_start_matches('(').trim_end_matches(')');
        let mut base = 0_u64;
        for part in sum.split('+').map(str::trim) {
            let part = match part.strip_prefix("0x") {
                Some(digits) => u64::from_str_radix(digits, 16)?,
                None => part
                    .strip_prefix("DR_REG_")
                    .and_then(|part| part.strip_suffix("_BASE"))
                    .and_then(|part| found.get(part).copied())
                    .ok_or_else(|| {
                        format!("the base {name} is made of {part}, no base before it")
                    })?,
            };
            base = base
                .checked_add(part)
                .ok_or("a base beyond every address")?;
        }
        found.insert(name.to_owned(), base);
    }
    let empty = found.is_empty();
    some(found, empty, "base")
}

/// The requests by their controller's row and their number. Two names of one number are one
/// request; the number of a transfer inside the memory is none.
fn requests(header: &str) -> Result<BTreeSet<(String, String)>> {
    let values = defines(header, "SOC_GDMA_TRIG_PERIPH_").collect::<BTreeMap<_, _>>();
    let mut found = BTreeSet::new();
    for (name, number) in &values {
        if name.ends_with("_BUS") || number.starts_with('-') {
            continue;
        }
        let bus = values
            .get(format!("{name}_BUS").as_str())
            .and_then(|bus| bus.strip_prefix("SOC_GDMA_BUS_"))
            .ok_or_else(|| format!("the request {name} has no bus"))?;
        let controller = CONTROLLERS
            .iter()
            .find_map(|(theirs, ours)| (*theirs == bus).then_some(*ours))
            .ok_or_else(|| format!("no controller stands on the bus {bus}"))?;
        found.insert((controller.to_owned(), (*number).to_owned()));
    }
    let empty = found.is_empty();
    some(found, empty, "request")
}

/// The gates by their map's row, and each by its bit and its name.
fn gates(header: &str) -> Result<BTreeSet<(String, String)>> {
    let mut found = BTreeSet::new();
    for (theirs, ours) in MAPS {
        let prefix = format!("PMU_ICG_{theirs}_ENA_");
        for (name, bit) in defines(header, &prefix) {
            found.insert((ours.to_owned(), format!("{bit} {name}")));
        }
    }
    let empty = found.is_empty();
    some(found, empty, "gate")
}

/// A list without an entry is no list: the header has another form than the one that is read.
fn some<T>(found: T, empty: bool, what: &str) -> Result<T> {
    if empty {
        return Err(format!("the header names no {what}").into());
    }
    Ok(found)
}

/// Each base without an instance, and each instance that cites the list and is not in it.
fn base_differences(model: &ChipModel, vendor: &BTreeMap<String, u64>) -> Vec<String> {
    let rows = model
        .instances()
        .iter()
        .map(|instance| {
            let cites = instance
                .sources
                .iter()
                .any(|source| source.contains("REG_BASE_H") && !source.contains("MODEM"));
            (instance.base, instance.name.as_str(), cites)
        })
        .collect::<Vec<_>>();
    unmatched_bases(&rows, vendor)
}

fn unmatched_bases(rows: &[(u64, &str, bool)], vendor: &BTreeMap<String, u64>) -> Vec<String> {
    let missing = vendor
        .iter()
        .filter(|(_, base)| rows.iter().all(|(row, ..)| row != *base))
        .map(|(name, base)| format!("{name} at {base:#010x} has no row"));
    let foreign = rows
        .iter()
        .filter(|(base, _, cites)| *cites && vendor.values().all(|of| of != base))
        .map(|(base, name, _)| format!("{name} at {base:#010x} is in no list"));
    missing.chain(foreign).collect()
}

fn rows_of_requests(model: &ChipModel) -> BTreeSet<(String, String)> {
    model
        .dma_requests()
        .iter()
        .filter(|request| {
            CONTROLLERS
                .iter()
                .any(|(_, ours)| *ours == request.controller)
        })
        .map(|request| (request.controller.clone(), request.number.to_string()))
        .collect()
}

fn rows_of_gates(model: &ChipModel) -> BTreeSet<(String, String)> {
    model
        .sleep_maps()
        .iter()
        .flat_map(|map| {
            map.gates
                .iter()
                .map(|gate| (map.name.clone(), format!("{} {}", gate.bit, gate.name)))
        })
        .collect()
}

/// What one side alone has.
fn between(
    what: &str,
    rows: &BTreeSet<(String, String)>,
    vendor: &BTreeSet<(String, String)>,
) -> Vec<String> {
    let missing = vendor
        .difference(rows)
        .map(|(of, is)| format!("the {what} {is} of {of} has no row"));
    let foreign = rows
        .difference(vendor)
        .map(|(of, is)| format!("the {what} {is} of {of} is in no list"));
    missing.chain(foreign).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(pairs: &[(&str, &str)]) -> BTreeSet<(String, String)> {
        pairs
            .iter()
            .map(|(of, is)| ((*of).to_owned(), (*is).to_owned()))
            .collect()
    }

    #[test]
    fn a_base_is_a_number_another_s_name_or_their_sum() {
        let header = "#define DR_REG_AES_BASE   0x20508000\n\
                      #define  DR_REG_CRYPTO_BASE    DR_REG_AES_BASE  /* its first */\n\
                      #define DR_REG_ECC_MULT_BASE (DR_REG_AES_BASE + 0x3000)\n\
                      #define DR_REG_AES_SIZE 0x1000\n";
        let named = |name: &str, base| (name.to_owned(), base);
        assert_eq!(
            bases(header).unwrap(),
            BTreeMap::from([
                named("AES", 0x2050_8000),
                named("CRYPTO", 0x2050_8000),
                named("ECC_MULT", 0x2050_b000),
            ])
        );
        assert!(bases("int nothing;").is_err());
        assert!(bases("#define DR_REG_UART_BASE DR_REG_UART0_BASE\n").is_err());
    }

    #[test]
    fn a_base_without_a_row_and_a_row_without_its_base_are_seen() {
        let vendor = BTreeMap::from([("UART0".to_owned(), 0x10), ("I2C0".to_owned(), 0x20)]);
        assert!(
            unmatched_bases(&[(0x10, "UART0", true), (0x20, "I2C0", true)], &vendor).is_empty()
        );
        assert_eq!(
            unmatched_bases(
                &[
                    (0x10, "UART0", true),
                    (0x30, "I2C0", true),
                    (0x40, "PHY", false)
                ],
                &vendor
            ),
            [
                "I2C0 at 0x00000020 has no row",
                "I2C0 at 0x00000030 is in no list"
            ]
        );
    }

    #[test]
    fn a_request_has_its_controller_by_its_bus() {
        let header = "#define SOC_GDMA_TRIG_PERIPH_M2M0     -1\n\
                      #define SOC_GDMA_TRIG_PERIPH_UHCI0    0\n\
                      #define SOC_GDMA_TRIG_PERIPH_LCD0     0\n\
                      #define SOC_GDMA_TRIG_PERIPH_CAM0     0\n\
                      #define SOC_GDMA_TRIG_PERIPH_M2M0_BUS  SOC_GDMA_BUS_ANY\n\
                      #define SOC_GDMA_TRIG_PERIPH_UHCI0_BUS SOC_GDMA_BUS_AHB\n\
                      #define SOC_GDMA_TRIG_PERIPH_LCD0_BUS  SOC_GDMA_BUS_AXI\n\
                      #define SOC_GDMA_TRIG_PERIPH_CAM0_BUS  SOC_GDMA_BUS_AXI\n";
        assert_eq!(
            requests(header).unwrap(),
            set(&[("AHB_DMA", "0"), ("AXI_DMA", "0")])
        );
        assert!(requests("#define SOC_GDMA_TRIG_PERIPH_UHCI0 0\n").is_err());
    }

    #[test]
    fn a_gate_is_its_bit_with_its_name() {
        let header = "#define PMU_ICG_APB_ENA_UART3 13\n#define PMU_ICG_APB_ENA_PARL 13\n\
                      #define PMU_ICG_FUNC_ENA_PPA 4\n";
        let vendor = gates(header).unwrap();
        assert_eq!(
            vendor,
            set(&[
                ("BUS", "13 UART3"),
                ("BUS", "13 PARL"),
                ("FUNCTION", "4 PPA")
            ])
        );
        let rows = set(&[
            ("BUS", "13 UART3"),
            ("BUS", "14 PARL"),
            ("FUNCTION", "4 PPA"),
        ]);
        assert_eq!(
            between("gate", &rows, &vendor),
            [
                "the gate 13 PARL of BUS has no row",
                "the gate 14 PARL of BUS is in no list"
            ]
        );
    }
}
