//! Consumer projections of the image's structural address-use index.
use oer_analysis_riscv_model::{Result, Work};
use oer_analysis_riscv_program::{
    facts::{ImageFacts, addresses::AddressUse},
    rv32::Role,
};
use oer_portable_values_address_space::{Address, Image};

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

/// The addresses that the image makes or holds, so that a jump through a register may lead there: every use but a transfer's
/// own, whose target its instruction says. None where a use of the image says no address, or there is no use at all: then
/// nothing is known of what is not there.
pub(super) fn jumped_to(
    image: &ImageFacts<'_>,
    control: &mut Work,
) -> Result<Option<std::collections::BTreeSet<Address<Image>>>> {
    let mut made = std::collections::BTreeSet::new();
    for address_use in image.address_uses() {
        control.checkpoint(1)?;
        match address_use.role {
            // The label of the instruction that the low bits complete is no address that they give.
            Role::Hint | Role::Call | Role::Jump | Role::Branch | Role::PcRelativeLow => {}
            Role::AbsoluteHigh
            | Role::AbsoluteLow
            | Role::PcRelativeHigh
            | Role::Word
            | Role::Other => {
                let Some(address) = address_use.value.canonical() else {
                    return Ok(None);
                };
                made.insert(Address::new(address));
            }
        }
    }
    Ok((!image.address_uses().is_empty()).then_some(made))
}

/// The address a use takes, when it names a symbol. This consumes an existing
/// observation, not an index.
pub(super) fn taken_address(address_use: &AddressUse<'_>) -> Option<Address<Image>> {
    if matches!(
        address_use.relocation.target,
        oer_analysis_elf::Target::Section(_) | oer_analysis_elf::Target::Other
    ) {
        None
    } else {
        address_use.value.canonical().map(Address::new)
    }
}
