//! Which code sections an image's reports single out, by their names: the
//! hot code and the interrupt entries' code. One place, read by every
//! report that asks; an address is placed by its section's range.

/// The address ranges of `elf`'s hot code: its executable sections
/// `.hot.text` and `.hot.<N>.text`.
pub fn hot_code(elf: &oer_tools_analysis_elf::Executable<'_>) -> Vec<(u32, u32)> {
    ranges(elf, hot_section)
}

/// The address ranges of `elf`'s interrupt code: its executable section
/// `.isr.text`.
pub fn isr_code(elf: &oer_tools_analysis_elf::Executable<'_>) -> Vec<(u32, u32)> {
    ranges(elf, |name| name == ".isr.text")
}

/// Whether `address` lies in one of `ranges`.
pub fn within(ranges: &[(u32, u32)], address: u32) -> bool {
    ranges
        .iter()
        .any(|&(start, end)| (start..end).contains(&address))
}

fn ranges(
    elf: &oer_tools_analysis_elf::Executable<'_>,
    named: impl Fn(&str) -> bool,
) -> Vec<(u32, u32)> {
    elf.sections()
        .filter(|section| section.executable && section.allocated && named(section.name))
        .filter_map(|section| {
            let start = u32::try_from(section.address).ok()?;
            let end = start.checked_add(u32::try_from(section.size).ok()?)?;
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
    use super::{hot_section, within};

    #[test]
    fn the_hot_code_is_the_hot_sections_by_name() {
        for (name, hot) in [
            (".hot.text", true),
            (".hot.1.text", true),
            (".hot.12.text", true),
            (".hot.text.end", false),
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
        let ranges = [(0x100, 0x110), (0x200, 0x204)];
        assert!(within(&ranges, 0x100) && within(&ranges, 0x10f) && within(&ranges, 0x203));
        assert!(!within(&ranges, 0x110) && !within(&ranges, 0x1ff));
    }
}
