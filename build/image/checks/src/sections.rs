//! Which code sections an image's reports single out, by their names: the
//! interrupt entries' code and the code marked to run without the cache. One place, read by every
//! report that asks; an address is placed by its section's range.

use oer_portable_values_address_space::{Address, Image, Offset};

/// A section's addresses, from its start to before its end.
pub type Range = (Address<Image>, Address<Image>);

/// The address ranges of `elf`'s interrupt code: its executable section
/// `.isr.text`.
pub fn isr_code(elf: &oer_analysis_elf::Executable<'_>) -> Vec<Range> {
    ranges(elf, |name| name == ".isr.text")
}

/// The address ranges of `elf`'s code that must run without the cache by its
/// mark: its executable section `.uncached.text`.
pub fn uncached_code(elf: &oer_analysis_elf::Executable<'_>) -> Vec<Range> {
    ranges(elf, |name| name == ".uncached.text")
}

/// Whether `address` lies in one of `ranges`.
pub fn within(ranges: &[Range], address: Address<Image>) -> bool {
    ranges
        .iter()
        .any(|&(start, end)| (start..end).contains(&address))
}

fn ranges(elf: &oer_analysis_elf::Executable<'_>, named: impl Fn(&str) -> bool) -> Vec<Range> {
    elf.sections()
        .filter(|section| section.executable && section.allocated && named(section.name))
        .filter_map(|section| {
            let start = Address::of_field("section address", section.address).ok()?;
            let end = start.checked_add(Offset::of_field("section size", section.size).ok()?)?;
            Some((start, end))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Address, within};

    #[test]
    fn an_address_lies_within_a_range_from_its_start_to_before_its_end() {
        let at = Address::new;
        let ranges = [(at(0x100), at(0x110)), (at(0x200), at(0x204))];
        assert!(
            within(&ranges, at(0x100)) && within(&ranges, at(0x10f)) && within(&ranges, at(0x203))
        );
        assert!(!within(&ranges, at(0x110)) && !within(&ranges, at(0x1ff)));
    }
}
