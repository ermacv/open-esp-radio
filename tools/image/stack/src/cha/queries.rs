//! Where the typed-location consumer can ask, from the instruction pass
//! alone, before the locations are read: `fields` asks at each word store
//! (and the instruction after it) in the straight-line lifetime of a
//! register an address-use low materializes ([`lifetime`]).
//!
//! The rule is a superset of the consumer's own conditions: a store the
//! consumer skips still adds its PC.
use super::audit::{Code, lifetime};
use crate::dwarf::locations::LocationQueries;
use crate::image::{length, widened};
use oer_tools_analysis_riscv_decode::IntegerOp;
use oer_tools_analysis_riscv_decode::Offset;
use oer_tools_analysis_riscv_model::*;
use oer_tools_analysis_riscv_program::facts::ImageFacts;
use oer_tools_analysis_riscv_program::rv32::Role;

/// The location queries of `image`, for [`crate::read_locations`] of the
/// same ELF.
pub fn location_queries(image: &ImageFacts<'_>, control: &mut Work) -> Result<LocationQueries> {
    let isa = crate::set::decoder(image)?;
    let mut queries = LocationQueries::default();
    // A code use's low is an address-use low that adds an immediate to its
    // own destination, in an image function of its section that contains it.
    let functions = image.functions();
    let longest = functions.iter().map(|function| function.size).max();
    for address_use in image.address_uses() {
        control.checkpoint(1)?;
        if !matches!(address_use.role, Role::AbsoluteLow | Role::PcRelativeLow) {
            continue;
        }
        let site = widened(address_use.relocation.at);
        let before = functions.partition_point(|function| function.address <= site);
        for owner in functions.iter().take(before).rev() {
            control.checkpoint(1)?;
            // The distance from the owner to the site, within its section.
            let Some(into) = site.checked_sub(owner.address).map(|into| into.get()) else {
                continue;
            };
            if longest.is_none_or(|longest| longest <= into) {
                break;
            }
            if owner.section != address_use.relocation.section || into >= owner.size {
                continue;
            }
            let code = crate::image::function_bytes(image.file(), owner)?;
            let Some(bytes) = code.get(into as usize..) else {
                continue;
            };
            let Some(decoded) = isa.decode(bytes) else {
                continue;
            };
            let SemanticOp::Integer {
                op: IntegerOp::Add,
                dest,
                left: Operand::Register(base),
                right: Operand::Immediate(_),
            } = isa.lift(bytes).operation()
            else {
                continue;
            };
            if dest == 0 || dest != base {
                continue;
            }
            lifetime(
                Code {
                    isa,
                    bytes: code,
                    address: owner.address,
                },
                &|_| false,
                match length(decoded.length)
                    .and_then(|length| site.checked_add(Offset::from(length)))
                {
                    Some(next) => next,
                    None => continue,
                },
                dest,
                &mut |store, _| {
                    queries.point(store.site);
                    queries.point(store.next);
                    Ok(true)
                },
                control,
            )?;
        }
    }
    queries.finish(control)?;
    Ok(queries)
}
