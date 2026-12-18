//! A secondary hart's PMA chain: the chip's `[hart-entry] pma` ranges as an
//! ascending top-of-range chain over the family's `[pma]` CSRs, and the
//! writes its generated entry makes (its assembly is
//! `oer-tools-chip-render`'s).

use alloc::{format, string::String, vec::Vec};

use crate::{Facts, Result};
use crate::{PmaAccess, PmaCsrs, PmaPlace, PmaRange, PmaRegion, RegionAccess, RegionName};

/// One programmed entry: its byte end (the address CSR holds it shifted) and
/// configuration. The entry covers the previous entry's end, or zero, up to
/// `end`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PmaEntry {
    /// The range's name, or `gap` for a range between two named ones.
    pub name: String,
    pub end: u32,
    pub config: u32,
}

/// The chain and the CSRs it is written through.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Pma {
    pub csrs: PmaCsrs,
    pub entries: Vec<PmaEntry>,
}

/// A write the entry makes and reads back: a CSR and its value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PmaWrite {
    /// The reported index: the entry number, plus 0x100 for an address CSR.
    pub index: u32,
    pub csr: u16,
    pub value: u32,
}

/// A named range of the chain with its bounds and access: what a secondary
/// hart reaches through its entry, and nothing outside the windows.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PmaWindow {
    pub name: String,
    pub start: u32,
    pub end: u32,
    pub access: PmaAccess,
}

impl PmaWindow {
    /// The windows of `facts`' `[hart-entry] pma`, in its order, each
    /// region's bounds and access taken from `[memory]`.
    pub fn of(facts: &Facts) -> Result<Vec<Self>> {
        let missing = |what: &str| format!("{}: a secondary hart's PMA needs {what}", facts.id);
        let ranges = &facts
            .hart_entry
            .as_ref()
            .ok_or_else(|| missing("`[hart-entry]`"))?
            .pma;
        let memory = facts.memory.as_ref().ok_or_else(|| missing("`[memory]`"))?;
        ranges
            .iter()
            .map(|range| {
                let (start, end, access, _) = resolve(range, memory)?;
                Ok(Self {
                    name: range.name().into(),
                    start,
                    end,
                    access,
                })
            })
            .collect()
    }
}

/// The reported index of an address CSR write is the entry plus this.
pub const PMA_ADDRESS_INDEX: u32 = 0x100;

impl Pma {
    /// The chain of `facts`: each range ascending and disjoint from the last,
    /// a gap between two ranges an enabled entry without access, every bound
    /// a multiple of the address granule, and at most the family's entries.
    pub fn of(facts: &Facts) -> Result<Self> {
        let missing = |what: &str| format!("{}: a secondary hart's PMA needs {what}", facts.id);
        let csrs = facts.pma.ok_or_else(|| missing("the family's `[pma]`"))?;
        let ranges = &facts
            .hart_entry
            .as_ref()
            .ok_or_else(|| missing("`[hart-entry]`"))?
            .pma;
        let memory = facts.memory.as_ref().ok_or_else(|| missing("`[memory]`"))?;
        let granule = 1_u32
            .checked_shl(u32::from(csrs.address_shift))
            .ok_or("the PMA address shift exceeds a word")?;
        let configuration = |access: PmaAccess, cached: bool| {
            let (read, write, execute) = access.bits();
            let mut config = csrs.top_of_range | csrs.enable;
            for (set, bit) in [
                (read, csrs.read),
                (write, csrs.write),
                (execute, csrs.execute),
                (!cached, csrs.noncacheable),
            ] {
                if set {
                    config |= bit;
                }
            }
            config
        };
        let mut entries = Vec::new();
        let mut previous = 0_u32;
        for range in ranges {
            let (start, end, access, cached) = resolve(range, memory)?;
            if start < previous || end <= start {
                return Err(format!(
                    "PMA range `{}` {start:#010x}..{end:#010x} is empty or not above the previous range",
                    range.name()
                )
                .into());
            }
            if !start.is_multiple_of(granule) || !end.is_multiple_of(granule) {
                return Err(format!(
                    "PMA range `{}` bounds are not multiples of {granule} bytes",
                    range.name()
                )
                .into());
            }
            if start > previous {
                entries.push(PmaEntry {
                    name: "gap".into(),
                    end: start,
                    config: configuration(PmaAccess::None, false),
                });
            }
            entries.push(PmaEntry {
                name: range.name().into(),
                end,
                config: configuration(access, cached),
            });
            previous = end;
        }
        if entries.is_empty() || entries.len() > usize::from(csrs.entries) {
            return Err(format!(
                "{}: the PMA chain needs 1 to {} entries and has {}",
                facts.id,
                csrs.entries,
                entries.len()
            )
            .into());
        }
        Ok(Self { csrs, entries })
    }

    /// Every write in order: each entry disabled, then the chain ascending,
    /// an entry's address before its configuration.
    pub fn writes(&self) -> Vec<PmaWrite> {
        let mut writes = Vec::new();
        for entry in 0..self.csrs.entries {
            writes.push(PmaWrite {
                index: u32::from(entry),
                csr: self.csrs.cfg_csr.saturating_add(entry),
                value: self.csrs.disabled,
            });
        }
        for (entry, programmed) in (0_u16..).zip(&self.entries) {
            writes.push(PmaWrite {
                index: u32::from(entry) | PMA_ADDRESS_INDEX,
                csr: self.csrs.addr_csr.saturating_add(entry),
                value: programmed
                    .end
                    .checked_shr(u32::from(self.csrs.address_shift))
                    .unwrap_or(0),
            });
            writes.push(PmaWrite {
                index: u32::from(entry),
                csr: self.csrs.cfg_csr.saturating_add(entry),
                value: programmed.config,
            });
        }
        writes
    }
}

/// A range's bounds, access and cacheability.
fn resolve(range: &PmaRange, memory: &crate::Memory) -> Result<(u32, u32, PmaAccess, bool)> {
    match range {
        PmaRange::Region(PmaRegion { name, region }) => {
            let (bounds, attributes) = match *region {
                PmaPlace::InternalSram => (
                    memory.internal_sram,
                    memory.attributes.get(&RegionName::Sram).copied(),
                ),
                PmaPlace::Mapped(region) => {
                    let mapped = memory
                        .regions()
                        .into_iter()
                        .find(|mapped| mapped.name == region)
                        .ok_or_else(|| {
                            format!("PMA range `{name}` names no mapped region `{region}`")
                        })?;
                    (mapped.region, Some(mapped.attributes))
                }
            };
            let attributes = attributes
                .ok_or_else(|| format!("PMA range `{name}`: its region has no attributes"))?;
            let access = match attributes.access {
                RegionAccess::Rwx => PmaAccess::Rwx,
                RegionAccess::Rx => PmaAccess::Rx,
            };
            Ok((bounds.origin(), bounds.end(), access, attributes.cached()))
        }
        PmaRange::Bounds(bounds) => Ok((bounds.start, bounds.end, bounds.access, bounds.cached)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PmaBounds;
    use crate::tests::tracked;
    use alloc::string::ToString;

    #[test]
    fn the_windows_take_a_region_s_bounds_and_access_from_the_memory_map() {
        let facts = tracked("esp32s31");
        let windows = PmaWindow::of(&facts).expect("S31 windows");
        let memory = facts.memory.as_ref().expect("the memory map");
        let sram = windows
            .iter()
            .find(|window| window.name == "internal-sram")
            .expect("the internal SRAM's window");
        assert_eq!(
            (sram.start, sram.end, sram.access),
            (
                memory.internal_sram.origin(),
                memory.internal_sram.end(),
                PmaAccess::Rwx
            )
        );
        let peripherals = windows
            .iter()
            .find(|window| window.name == "peripherals")
            .expect("the peripherals' window");
        assert_eq!(peripherals.access, PmaAccess::Rw);
        assert_eq!(
            windows.len(),
            facts.hart_entry.as_ref().expect("the hart entry").pma.len()
        );
    }

    #[test]
    fn the_chain_disables_every_entry_first_then_ascends_with_read_back() {
        let pma = Pma::of(&tracked("esp32s31")).expect("S31 PMA chain");
        let writes = pma.writes();
        let entries = usize::from(pma.csrs.entries);
        // Every entry disabled before any is programmed.
        for (entry, write) in writes.iter().take(entries).enumerate() {
            assert_eq!(write.index, u32::try_from(entry).unwrap());
            assert_eq!(write.csr, pma.csrs.cfg_csr + u16::try_from(entry).unwrap());
            assert_eq!(write.value, pma.csrs.disabled);
        }
        // Then each entry's address before its configuration, ascending.
        let programmed = &writes[entries..];
        assert_eq!(programmed.len(), 2 * pma.entries.len());
        let mut end = 0;
        for (entry, pair) in programmed.chunks_exact(2).enumerate() {
            assert_eq!(
                pair[0].csr,
                pma.csrs.addr_csr + u16::try_from(entry).unwrap()
            );
            assert_eq!(
                pair[1].csr,
                pma.csrs.cfg_csr + u16::try_from(entry).unwrap()
            );
            let address = pair[0].value << pma.csrs.address_shift;
            assert!(address > end, "ascending top-of-range chain");
            end = address;
            assert_ne!(pair[1].value & pma.csrs.enable, 0);
            assert_ne!(pair[1].value & pma.csrs.top_of_range, 0);
        }
    }

    #[test]
    fn the_s31_chain_names_psram_writable_and_cached_and_gaps_without_access() {
        let facts = tracked("esp32s31");
        let pma = Pma::of(&facts).expect("S31 PMA chain");
        let csrs = pma.csrs;
        let psram = facts.memory.as_ref().unwrap().psram.unwrap();
        let entry = |name: &str| {
            pma.entries
                .iter()
                .find(|entry| entry.name == name)
                .unwrap_or_else(|| panic!("{name} entry"))
        };
        let psram_entry = entry("psram");
        assert_eq!(psram_entry.end, psram.end());
        for bit in [csrs.read, csrs.write, csrs.execute] {
            assert_ne!(psram_entry.config & bit, 0);
        }
        assert_eq!(psram_entry.config & csrs.noncacheable, 0);
        let flash = entry("flash");
        assert_eq!(flash.config & csrs.write, 0);
        assert_ne!(flash.config & csrs.execute, 0);
        assert_ne!(entry("internal-sram").config & csrs.noncacheable, 0);
        for gap in pma.entries.iter().filter(|entry| entry.name == "gap") {
            assert_eq!(gap.config & (csrs.read | csrs.write | csrs.execute), 0);
            assert_ne!(gap.config & csrs.enable, 0);
        }
        assert!(pma.entries.len() <= usize::from(csrs.entries));
    }

    #[test]
    fn overlapping_unaligned_mixed_or_excess_ranges_are_refused() {
        let base = tracked("esp32s31");
        let edit = |change: &dyn Fn(&mut Vec<PmaRange>)| {
            let mut facts = base.clone();
            change(&mut facts.hart_entry.as_mut().unwrap().pma);
            Pma::of(&facts)
        };
        assert!(edit(&|ranges| ranges.reverse()).is_err());
        let bounds = |start: u32, end: u32| {
            PmaRange::Bounds(PmaBounds {
                name: "added".into(),
                start,
                end,
                access: PmaAccess::Rw,
                cached: false,
            })
        };
        assert!(edit(&|ranges| ranges.insert(0, bounds(0x2010_0001, 0x2010_0101))).is_err());
        assert!(edit(&|ranges| ranges.insert(1, bounds(0, 0x100))).is_err());
        assert!(
            edit(&|ranges| {
                for step in 1..12 {
                    let start = 0x6000_0000 + step * 0x100_0000;
                    ranges.push(bounds(start, start + 0x10));
                }
            })
            .is_err()
        );
        let mut missing = base.clone();
        missing.pma = None;
        assert!(Pma::of(&missing).is_err());
    }

    #[test]
    fn a_range_in_a_file_names_one_of_its_two_shapes() {
        let range = |text: &str| toml::from_str::<PmaRange>(text);
        let bounds = "name = 'a'\nstart = 0\nend = 16\naccess = 'rw'\n";
        assert_eq!(
            range("name = 'a'\nregion = 'sram'\n"),
            Ok(PmaRange::Region(PmaRegion {
                name: "a".into(),
                region: PmaPlace::Mapped(RegionName::Sram),
            }))
        );
        assert_eq!(
            range(&format!("{bounds}cached = false\n")).map(|range| range.name().into()),
            Ok(alloc::string::String::from("a"))
        );
        // A region the memory map does not name is refused where it is read.
        assert!(range("name = 'a'\nregion = 'nowhere'\n").is_err());
        assert_eq!(
            range("name = 'a'\nregion = 'internal-sram'\n"),
            Ok(PmaRange::Region(PmaRegion {
                name: "a".into(),
                region: PmaPlace::InternalSram,
            }))
        );
        for text in [
            "name = 'a'\n".into(),
            bounds.into(),
            format!("{bounds}cached = false\nregion = 'sram'\n"),
        ] {
            let error = range(&text).expect_err("neither shape");
            assert!(error.to_string().contains("either a `region`"), "{error}");
        }
    }
}
