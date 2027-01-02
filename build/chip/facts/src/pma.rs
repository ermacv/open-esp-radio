//! Every hart's PMA chain: the chip's `[pma-chain] ranges` as an
//! ascending top-of-range chain over the family's `[pma]` CSRs, and the
//! writes a hart's entry makes (its assembly is
//! `oer-build-chip-render`'s).

use alloc::{
    collections::BTreeMap,
    format,
    string::{String, ToString as _},
    vec::Vec,
};

use crate::{Facts, Result};
use crate::{MemoryPlace, PmaAccess, PmaCsrs, PmaRange, PmaRegion, RegionAccess, RegionName};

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
    /// The entry of the flash's window (`flash-xip`), whose end or access is
    /// another in each of the image's two programs.
    flash: Window,
}

/// The entry of the flash's window: its number in the chain, and where the window ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Window {
    number: u16,
    end: u32,
}

/// What a write of the chain puts into its CSR.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PmaValue {
    Word(u32),
    /// The end of what the bootstrap's image has in the flash's window, as an address CSR holds
    /// it: the bootstrap's link alone knows it (`[link.symbols] flash-end`).
    FlashEnd,
}

/// A write the entry makes: a CSR and its value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PmaWrite {
    pub csr: u16,
    pub value: PmaValue,
}

/// What an image's program has of the flash's window. The program lies in the PSRAM and has
/// nothing in the window, so it is closed to it unless the image says otherwise.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FlashWindow {
    /// No access: a load there is a fault, as above the PSRAM. A reset clears the entries, so the
    /// next start reads the flash all the same (HW_S31_PMA_ENTRIES_AFTER_A_RESET_20261231).
    #[default]
    Closed,
    /// All of it, the unmapped pages too, whose loads give a word that nobody wrote
    /// (HW_S31_UNMAPPED_LOAD_20261224).
    Open,
}

impl FlashWindow {
    /// The variable that carries it to the runtime's build script.
    pub const ENVIRONMENT: &'static str = "OPEN_RADIO_FLASH_WINDOW";

    pub const fn name(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::Open => "open",
        }
    }

    /// The one of `name`.
    pub fn named(name: &str) -> Option<Self> {
        [Self::Closed, Self::Open]
            .into_iter()
            .find(|window| window.name() == name)
    }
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
    /// region's bounds and access taken from `[memory]`, each window's bounds from
    /// `[windows]`.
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
                let (start, end, access, _) = resolve(range, memory, &facts.windows)?;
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
        let gap = |end: u32| PmaEntry {
            name: "gap".into(),
            end,
            config: configuration(csrs, PmaAccess::None, false),
        };
        let mut entries = Vec::new();
        let mut flash = None;
        let mut previous = 0_u32;
        for range in ranges {
            let (start, end, access, cached) = resolve(range, memory, &facts.windows)?;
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
            if matches!(range, PmaRange::Region(PmaRegion { region, .. }) if *region == MemoryPlace::Mapped(RegionName::FlashXip))
            {
                flash = Some(Window {
                    number: u16::try_from(entries.len()).map_err(|error| error.to_string())?,
                    end,
                });
            }
            entries.push(PmaEntry {
                name: range.name().into(),
                end,
                config: configuration(csrs, access, cached),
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
        let flash = flash.ok_or_else(|| missing("a range of the region `flash-xip`"))?;
        Ok(Self {
            csrs,
            entries,
            flash,
        })
    }

    /// The bootstrap's writes, in order: of the flash's window it has what lies below its
    /// image's end.
    pub fn bootstrap(&self) -> Vec<PmaWrite> {
        self.chain(|number, entry| {
            let end = if number == self.flash.number {
                PmaValue::FlashEnd
            } else {
                self.address(entry.end)
            };
            (end, entry.config)
        })
    }

    /// The writes of a secondary hart's entry, in order: that hart runs the program alone.
    pub fn secondary(&self, window: FlashWindow) -> Vec<PmaWrite> {
        self.chain(|number, entry| {
            let config = match window {
                FlashWindow::Closed if number == self.flash.number => self.without_access(),
                FlashWindow::Closed | FlashWindow::Open => entry.config,
            };
            (self.address(entry.end), config)
        })
    }

    /// The one write by which the boot hart goes from the bootstrap's chain to the program's.
    /// The entry of the window stays where it is in the chain, so no other one is written.
    pub fn handed_over(&self, window: FlashWindow) -> PmaWrite {
        match window {
            FlashWindow::Closed => PmaWrite {
                csr: self.csrs.cfg_csr.saturating_add(self.flash.number),
                value: PmaValue::Word(self.without_access()),
            },
            FlashWindow::Open => PmaWrite {
                csr: self.csrs.addr_csr.saturating_add(self.flash.number),
                value: self.address(self.flash.end),
            },
        }
    }

    /// The configuration of an entry that gives nothing.
    fn without_access(&self) -> u32 {
        configuration(self.csrs, PmaAccess::None, false)
    }

    /// `end` as an address CSR holds it.
    fn address(&self, end: u32) -> PmaValue {
        PmaValue::Word(
            end.checked_shr(u32::from(self.csrs.address_shift))
                .unwrap_or(0),
        )
    }

    /// Every write in order: each entry disabled, then the chain ascending,
    /// an entry's address before its configuration, both as `of` gives them for its number.
    fn chain(&self, of: impl Fn(u16, &PmaEntry) -> (PmaValue, u32)) -> Vec<PmaWrite> {
        let mut writes = Vec::new();
        for entry in 0..self.csrs.entries {
            writes.push(PmaWrite {
                csr: self.csrs.cfg_csr.saturating_add(entry),
                value: PmaValue::Word(self.csrs.disabled),
            });
        }
        for (number, entry) in (0_u16..).zip(&self.entries) {
            let (end, config) = of(number, entry);
            writes.push(PmaWrite {
                csr: self.csrs.addr_csr.saturating_add(number),
                value: end,
            });
            writes.push(PmaWrite {
                csr: self.csrs.cfg_csr.saturating_add(number),
                value: PmaValue::Word(config),
            });
        }
        writes
    }
}

/// The configuration of a top-of-range entry that gives `access`.
fn configuration(csrs: PmaCsrs, access: PmaAccess, cached: bool) -> u32 {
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
}

/// A range's bounds, access and cacheability.
fn resolve(
    range: &PmaRange,
    memory: &crate::Memory,
    windows: &BTreeMap<String, crate::Window>,
) -> Result<(u32, u32, PmaAccess, bool)> {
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
        PmaRange::Window(grant) => {
            let window = windows
                .get(&grant.window)
                .ok_or_else(|| format!("PMA range `{}` names no `[windows]` row", grant.window))?;
            Ok((window.start, window.end, grant.access, grant.cached))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::tracked;
    use crate::{PmaGrant, Window as Bounds};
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

    /// The word a write puts into its CSR.
    fn word(write: &PmaWrite) -> u32 {
        match write.value {
            PmaValue::Word(word) => word,
            PmaValue::FlashEnd => panic!("the link gives it"),
        }
    }

    #[test]
    fn the_chain_disables_every_entry_first_then_ascends() {
        let pma = Pma::of(&tracked("esp32s31")).expect("S31 PMA chain");
        let writes = pma.secondary(FlashWindow::Open);
        let entries = usize::from(pma.csrs.entries);
        // Every entry disabled before any is programmed.
        for (entry, write) in writes.iter().take(entries).enumerate() {
            assert_eq!(write.csr, pma.csrs.cfg_csr + u16::try_from(entry).unwrap());
            assert_eq!(word(write), pma.csrs.disabled);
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
            let address = word(&pair[0]) << pma.csrs.address_shift;
            assert!(address > end, "ascending top-of-range chain");
            end = address;
            assert_ne!(word(&pair[1]) & pma.csrs.enable, 0);
            assert_ne!(word(&pair[1]) & pma.csrs.top_of_range, 0);
        }
    }

    /// The writes whose value differs between two chains of one length.
    fn differing(first: &[PmaWrite], second: &[PmaWrite]) -> Vec<(PmaWrite, PmaWrite)> {
        assert_eq!(first.len(), second.len());
        first
            .iter()
            .zip(second)
            .filter(|(first, second)| first != second)
            .map(|(first, second)| (*first, *second))
            .collect()
    }

    /// The three forms of the chain are apart in the window's entry alone: its end in the bootstrap,
    /// its access in a program.
    #[test]
    fn the_flash_s_window_ends_with_the_bootstrap_s_image_and_is_closed_to_the_program() {
        let pma = Pma::of(&tracked("esp32s31")).expect("S31 PMA chain");
        let whole = pma.secondary(FlashWindow::Open);
        let [(open, bootstrap)] = differing(&whole, &pma.bootstrap())[..] else {
            panic!("one write of the bootstrap's is another");
        };
        assert_eq!(bootstrap.value, PmaValue::FlashEnd);
        assert_eq!(bootstrap.csr, open.csr);
        assert_eq!(word(&open) << pma.csrs.address_shift, 0x4400_0000);

        let closed = pma.secondary(FlashWindow::Closed);
        let [(_, closed_entry)] = differing(&whole, &closed)[..] else {
            panic!("one write of a closed program's is another");
        };
        assert_eq!(
            closed_entry.csr - pma.csrs.cfg_csr,
            bootstrap.csr - pma.csrs.addr_csr,
            "the same entry"
        );
        let access = pma.csrs.read | pma.csrs.write | pma.csrs.execute;
        assert_eq!(word(&closed_entry) & access, 0);
        assert_ne!(word(&closed_entry) & pma.csrs.enable, 0);
    }

    /// The boot hart's one write makes of the bootstrap's chain the one that a secondary hart programs.
    /// The bootstrap's end is left where the window is closed: it lies inside the entry then.
    #[test]
    fn one_write_hands_the_boot_hart_over_to_the_program_s_chain() {
        let pma = Pma::of(&tracked("esp32s31")).expect("S31 PMA chain");
        for window in [FlashWindow::Closed, FlashWindow::Open] {
            let write = pma.handed_over(window);
            let mut chain = pma.bootstrap();
            let last = chain
                .iter_mut()
                .rfind(|earlier| earlier.csr == write.csr)
                .expect("a CSR of the chain");
            *last = write;
            let left = differing(&chain, &pma.secondary(window));
            match window {
                FlashWindow::Open => assert_eq!(left, []),
                FlashWindow::Closed => {
                    let [(end, _)] = left[..] else {
                        panic!("the end alone: {left:?}");
                    };
                    assert_eq!(end.value, PmaValue::FlashEnd);
                }
            }
        }
    }

    #[test]
    fn a_window_s_choice_has_a_name_and_a_chain_without_the_window_is_refused() {
        for window in [FlashWindow::Closed, FlashWindow::Open] {
            assert_eq!(FlashWindow::named(window.name()), Some(window));
        }
        assert_eq!(FlashWindow::named("shut"), None);
        let mut facts = tracked("esp32s31");
        facts
            .pma_chain
            .as_mut()
            .unwrap()
            .ranges
            .retain(|range| range.name() != "flash");
        let error = Pma::of(&facts).expect_err("no window");
        assert!(error.to_string().contains("`flash-xip`"), "{error}");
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
            .push(grant("top"));
        to_the_top.windows.insert(
            "top".into(),
            Bounds {
                start: 0xf000_0000,
                end: 0xffff_ff80,
            },
        );
        let pma = Pma::of(&to_the_top).expect("a chain with a range at the top");
        assert_eq!(pma.entries.last().unwrap().name, "top");
    }

    fn grant(window: &str) -> PmaRange {
        PmaRange::Window(PmaGrant {
            window: window.into(),
            access: PmaAccess::Rw,
            cached: false,
        })
    }

    #[test]
    fn overlapping_unaligned_mixed_or_excess_ranges_are_refused() {
        let base = tracked("esp32s31");
        // Each window is added to the chip's and given to the hart at a place of the chain.
        let with = |added: &[(usize, u32, u32)]| {
            let mut facts = base.clone();
            for (number, (at, start, end)) in added.iter().enumerate() {
                let (name, start, end) = (format!("added-{number}"), *start, *end);
                let ranges = &mut facts.pma_chain.as_mut().unwrap().ranges;
                ranges.insert((*at).min(ranges.len()), grant(&name));
                facts.windows.insert(name, Bounds { start, end });
            }
            Pma::of(&facts)
        };
        let mut reversed = base.clone();
        reversed.pma_chain.as_mut().unwrap().ranges.reverse();
        assert!(Pma::of(&reversed).is_err());
        let mut unnamed = base.clone();
        unnamed.windows.remove("peripherals");
        let refusal = Pma::of(&unnamed).expect_err("a window that the chip has not");
        assert!(
            refusal.to_string().contains("`peripherals` names no"),
            "{refusal}"
        );
        assert!(with(&[(0, 0x2010_0001, 0x2010_0101)]).is_err());
        assert!(with(&[(1, 0, 0x100)]).is_err());
        // A word is not enough: the CSR would keep another bound than was written.
        assert!(with(&[(0, 0, 0x80)]).is_ok());
        assert!(with(&[(0, 0, 0x84)]).is_err());
        let above: Vec<_> = (1..12)
            .map(|step| {
                let start = 0x6000_0000 + step * 0x100_0000;
                (usize::MAX, start, start + 0x80)
            })
            .collect();
        let refusal = with(&above).expect_err("more ranges than the hart has entries");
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
        let bounds = "window = 'a'\naccess = 'rw'\n";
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
