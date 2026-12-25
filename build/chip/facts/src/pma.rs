//! Every hart's PMA chain: the chip's `[pma-chain] ranges` as an
//! ascending top-of-range chain over the family's `[pma]` CSRs, and the
//! writes a hart's entry makes (its assembly is
//! `oer-build-chip-render`'s).

use alloc::{format, string::String, vec::Vec};

use crate::{Facts, Result};
use crate::{PmaAccess, PmaCsrs, PmaRange, PmaRegion, RegionAccess};

/// One programmed entry: its byte end (the address CSR holds it shifted) and
/// configuration. The entry covers the previous entry's end, or zero, up to
/// `end`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PmaEntry {
    /// The range's name, or `gap` for one that no range names: between two of them, or
    /// from the last to the end of the address space.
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

/// A named range of the chain with its bounds and access: what a hart
/// reaches through its entry, and nothing outside the windows.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PmaWindow {
    pub name: String,
    pub start: u32,
    pub end: u32,
    pub access: PmaAccess,
}

impl PmaWindow {
    /// The windows of `facts`' `[pma-chain] ranges`, in its order, each
    /// region's bounds and access taken from `[memory]`.
    pub fn of(facts: &Facts) -> Result<Vec<Self>> {
        let missing = |what: &str| format!("{}: the PMA chain needs {what}", facts.id);
        let ranges = &facts
            .pma_chain
            .as_ref()
            .ok_or_else(|| missing("`[pma-chain]`"))?
            .ranges;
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
    /// every gap, before one and after the last up to the end of the address space, an
    /// enabled entry without access, every bound a multiple of the address granule, and
    /// at most the family's entries.
    ///
    /// So what no range names has no access. An address that no entry matched would
    /// have the hart's default instead, which is open: on the ESP32-S31 a load past the
    /// PSRAM gave a word and no fault (HW_S31_UNMAPPED_LOAD_20261224), and above it lie
    /// windows past the data cache. The last granule stays outside: an entry's address
    /// is its exclusive end, and none can name the end of the space.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/esp_hw_support/port/esp32s31/cpu_region_protect.c` ("End of address
    /// space": the last entry, without access, at `UINT32_MAX`, of which the CSR keeps
    /// the granules).
    pub fn of(facts: &Facts) -> Result<Self> {
        let missing = |what: &str| format!("{}: the PMA chain needs {what}", facts.id);
        let csrs = facts.pma.ok_or_else(|| missing("the family's `[pma]`"))?;
        let ranges = &facts
            .pma_chain
            .as_ref()
            .ok_or_else(|| missing("`[pma-chain]`"))?
            .ranges;
        let memory = facts.memory.as_ref().ok_or_else(|| missing("`[memory]`"))?;
        let granule = csrs.granule;
        let named = granule
            .checked_shr(u32::from(csrs.address_shift))
            .is_some_and(|granule| granule > 0);
        if !granule.is_power_of_two() || !named {
            return Err(format!(
                "`[pma] granule` {granule} is no power of two that the address CSR can name"
            )
            .into());
        }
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
        let gap = |end: u32| PmaEntry {
            name: "gap".into(),
            end,
            config: configuration(PmaAccess::None, false),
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
                entries.push(gap(start));
            }
            entries.push(PmaEntry {
                name: range.name().into(),
                end,
                config: configuration(access, cached),
            });
            previous = end;
        }
        let top = !granule.wrapping_sub(1);
        if !entries.is_empty() && previous < top {
            entries.push(gap(top));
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
            let (bounds, attributes) = memory.place(*region).ok_or_else(|| {
                format!(
                    "PMA range `{name}` names `{region}`, which the chip maps without attributes"
                )
            })?;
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
    use crate::tests::tracked;
    use crate::{MemoryPlace, PmaBounds, RegionName};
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
            facts
                .pma_chain
                .as_ref()
                .expect("the PMA chain")
                .ranges
                .len()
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
        for (entry, pair) in programmed.as_chunks::<2>().0.iter().enumerate() {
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

    /// What lies above the last range has no access, up to the last granule, which no
    /// top-of-range entry can name; a range that reaches there leaves no gap to close.
    #[test]
    fn the_chain_is_closed_to_the_end_of_the_address_space() {
        let facts = tracked("esp32s31");
        let pma = Pma::of(&facts).expect("S31 PMA chain");
        let [.., last_range, close] = pma.entries.as_slice() else {
            panic!("a range and its close");
        };
        assert_eq!(last_range.name, "psram");
        assert_eq!((close.name.as_str(), close.end), ("gap", 0xffff_ff80));
        let access = pma.csrs.read | pma.csrs.write | pma.csrs.execute;
        assert_eq!(close.config & access, 0);
        assert_ne!(close.config & pma.csrs.enable, 0);
        let mut to_the_top = facts;
        to_the_top
            .pma_chain
            .as_mut()
            .unwrap()
            .ranges
            .push(PmaRange::Bounds(PmaBounds {
                name: "top".into(),
                start: 0xf000_0000,
                end: 0xffff_ff80,
                access: PmaAccess::Rw,
                cached: false,
            }));
        let pma = Pma::of(&to_the_top).expect("a chain with a range at the top");
        assert_eq!(pma.entries.last().unwrap().name, "top");
    }

    #[test]
    fn overlapping_unaligned_mixed_or_excess_ranges_are_refused() {
        let base = tracked("esp32s31");
        let edit = |change: &dyn Fn(&mut Vec<PmaRange>)| {
            let mut facts = base.clone();
            change(&mut facts.pma_chain.as_mut().unwrap().ranges);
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
        // A word is not enough: the CSR would keep another bound than was written.
        assert!(edit(&|ranges| ranges.insert(0, bounds(0, 0x80))).is_ok());
        assert!(edit(&|ranges| ranges.insert(0, bounds(0, 0x84))).is_err());
        let too_many = edit(&|ranges| {
            for step in 1..12 {
                let start = 0x6000_0000 + step * 0x100_0000;
                ranges.push(bounds(start, start + 0x80));
            }
        });
        let refusal = too_many.expect_err("more ranges than the hart has entries");
        assert!(
            refusal.to_string().contains("needs 1 to 16 entries"),
            "{refusal}"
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
                region: MemoryPlace::Mapped(RegionName::Sram),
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
                region: MemoryPlace::InternalSram,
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
