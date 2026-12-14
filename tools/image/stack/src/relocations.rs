//! Consumer projections of the image's structural address-use index.
use oer_tools_analysis_riscv_decode::{Address, Image};
use oer_tools_analysis_riscv_model::{Result, Work};
use oer_tools_analysis_riscv_program::facts::{ImageFacts, addresses::AddressUse};

/// Every numerical address taken through a symbol or absolute relocation.
/// Keep this consumer's existing policy: direct section targets do not enter
/// this set, and odd addresses have their instruction low bit cleared.
pub fn taken_addresses(
    image: &ImageFacts<'_>,
    control: &mut Work,
) -> Result<std::collections::BTreeSet<Address<Image>>> {
    let mut taken = std::collections::BTreeSet::new();
    for address_use in image.address_uses() {
        control.checkpoint(1)?;
        if let Some(address) = taken_address(address_use) {
            taken.insert(address);
        }
    }
    Ok(taken)
}

/// Numerical taken-address projection, shared with the callback audit's
/// candidate universe. This consumes an existing observation, not an index.
pub(super) fn taken_address(address_use: &AddressUse<'_>) -> Option<Address<Image>> {
    if matches!(
        address_use.relocation.target,
        oer_tools_analysis_elf::Target::Section(_) | oer_tools_analysis_elf::Target::Other
    ) {
        None
    } else {
        address_use.value.canonical().map(Address::new)
    }
}

pub(super) struct FunctionUse {
    pub containing: Option<Address<Image>>,
    pub function: Option<Address<Image>>,
    pub exact: bool,
}

/// Project onto the joint analysis's *numerical* function catalog. It can
/// include companion functions, while every section/symbol identity in the
/// observation continues to belong to its own ImageFacts. The index's local
/// function relations must not be interpreted as relations to another ELF.
/// This preserves the audits' existing nearest-entry policy even when the
/// structural index records overlapping extents or differing source/value
/// relations as ambiguous.
pub(super) fn function_use(
    address_use: &AddressUse<'_>,
    analysis: &crate::Analysis,
) -> Result<Option<FunctionUse>> {
    let Ok(raw) = Address::of_field("address-use value", address_use.value.elf_value()?) else {
        return Ok(None);
    };
    let symbol = address_use
        .symbol
        .as_ref()
        .and_then(|symbol| Address::of_field("symbol address", symbol.address).ok())
        .filter(|address| analysis.functions.contains_key(address));
    let canonical = address_use
        .value
        .canonical()
        .map(Address::new)
        .ok_or_else(|| {
            oer_tools_analysis_riscv_model::Error::new(
                oer_tools_analysis_riscv_model::ErrorCode::Integrity,
                "address-use value exceeds RV32",
            )
        })?;
    let candidate = symbol.unwrap_or(canonical);
    let containing = analysis
        .functions
        .range(..=raw)
        .next_back()
        .filter(|(_, facts)| crate::inside(&facts.function, raw))
        .map(|(&entry, _)| entry);
    let function = if analysis.functions.contains_key(&candidate) {
        Some(candidate)
    } else {
        containing
    };
    Ok(Some(FunctionUse {
        containing,
        function,
        exact: function == Some(raw) && symbol.is_none_or(|symbol| symbol == raw),
    }))
}
