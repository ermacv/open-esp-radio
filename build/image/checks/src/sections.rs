//! Which code sections an image's reports single out, by their names: the
//! hot code, the interrupt entries' code and the code marked to run without the cache. One place, read by every
//! report that asks; an address is placed by its section's range.

use oer_portable_values_address_space::{Address, Image, Offset};

/// A section's addresses, from its start to before its end.
pub type Range = (Address<Image>, Address<Image>);

/// The address ranges of `elf`'s hot code: its executable sections
/// `.hot.text` and `.hot.<N>.text`.
pub fn hot_code(elf: &oer_analysis_elf::Executable<'_>) -> Vec<Range> {
    ranges(elf, hot_section)
}

/// The hot section of `elf` that holds `address`, by its name.
pub fn hot_section_of(
    elf: &oer_analysis_elf::Executable<'_>,
    address: Address<Image>,
) -> Option<String> {
    elf.sections()
        .filter(|section| hot_section(section.name))
        .find(|section| within(&ranges(elf, |name| name == section.name), address))
        .map(|section| section.name.to_owned())
}

/// The addresses of the marked hot functions that the image leaves with its ordinary code, between
/// the two marks that the runtime's script places round them (`[link.symbols] hot-left`).
///
/// # Errors
///
/// The family's link rows do not load, or `elf` has not the two marks.
pub fn hot_left(elf: &oer_analysis_elf::Executable<'_>) -> crate::Result<Range> {
    let marks = oer_build_chip_facts::sections::family()?
        .link
        .symbols
        .hot_left;
    let [start, end] = marks.map(|name| {
        elf.symbols()
            .find(|symbol| symbol.name == name)
            .ok_or_else(|| format!("the image has no mark `{name}`"))
            .and_then(|symbol| {
                Address::of_field("a mark", symbol.address).map_err(|error| error.to_string())
            })
    });
    Ok((start?, end?))
}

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

/// `.hot.text` or `.hot.<N>.text`.
fn hot_section(name: &str) -> bool {
    match name
        .strip_prefix(".hot.")
        .and_then(|rest| rest.strip_suffix("text"))
    {
        Some("") => true,
        Some(level) => level
            .strip_suffix('.')
            .is_some_and(|level| !level.is_empty() && level.bytes().all(|b| b.is_ascii_digit())),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{Address, hot_section, within};

    #[test]
    fn the_hot_code_is_the_hot_sections_by_name() {
        for (name, hot) in [
            (".hot.text", true),
            (".hot.1.text", true),
            (".hot.12.text", true),
            (".hot.end", false),
            (".hot..text", false),
            (".hot.a.text", false),
            (".text", false),
            (".isr.text", false),
        ] {
            assert_eq!(hot_section(name), hot, "{name}");
        }
    }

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
