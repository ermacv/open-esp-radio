//! Each recorded frame, reachable or not, is reported against the move limit;
//! every frame of at least [`LISTED_FRAME_BYTES`] is listed.
//! Missing records belong to the separate coverage check.

use oer_portable_values_address_space::Address;
use std::collections::{BTreeMap, BTreeSet};

use oer_build_chip_profile::policy::StackPolicy;
use oer_build_image_report::Part;
use oer_build_image_report::stack::{Excepted, Frame, Frames, LISTED_FRAME_BYTES};

use super::{Image, Result};
use oer_build_image_bundle::CheckedElf;

/// One ELF's recorded frames against the move limit and the frame
/// exceptions its policy declares, as the image's record holds them.
pub struct FrameAudit;

impl FrameAudit {
    pub fn of(image: &Image, policy: &StackPolicy, elf: CheckedElf) -> Frames {
        let exceptions = match elf {
            CheckedElf::Runtime => &policy.frame_exceptions.runtime,
            CheckedElf::Bootstrap => &policy.frame_exceptions.bootstrap,
        };
        let mut names: BTreeMap<String, BTreeSet<u32>> = BTreeMap::new();
        for function in &image.functions {
            for alias in &function.names {
                names
                    .entry(oer_analysis_elf::demangle(alias))
                    .or_default()
                    .insert(function.address.get());
            }
        }
        let mut audit = Frames {
            limit: policy.max_move_bytes,
            recorded: image.stack_sizes.len(),
            listed: Vec::new(),
            exceptions: Vec::new(),
            errors: Vec::new(),
        };
        let mut excepted = BTreeSet::new();
        for exception in exceptions {
            let addresses = names.get(&exception.function);
            let count = addresses.map_or(0, BTreeSet::len);
            let Some(&address) = addresses
                .filter(|addresses| addresses.len() == 1)
                .and_then(BTreeSet::first)
            else {
                audit.errors.push(format!(
                    "frame exception `{}` matches {count} functions (expected exactly one)",
                    exception.function
                ));
                continue;
            };
            let Some(bytes) = image
                .stack_sizes
                .get(&Address::new(address))
                .map(|bytes| u64::from(bytes.get()))
            else {
                audit.errors.push(format!(
                    "frame exception `{}` has no compiler frame record to except",
                    exception.function
                ));
                continue;
            };
            audit.exceptions.push(Excepted {
                function: exception.function.clone(),
                ceiling_bytes: exception.ceiling_bytes,
                reason: exception.reason.clone(),
                bytes,
            });
            if bytes <= audit.limit {
                audit.errors.push(format!(
                    "stale frame exception `{}`: frame {bytes} bytes is at or below the {}-byte limit; remove the exception",
                    exception.function, audit.limit
                ));
            }
            if !excepted.insert(address) {
                audit.errors.push(format!(
                    "multiple frame exceptions name the same implementation: `{}`",
                    exception.function
                ));
            }
        }
        for (&address, bytes) in &image.stack_sizes {
            // The audit's report counts against the policy's limit.
            let bytes = u64::from(bytes.get());
            if bytes >= LISTED_FRAME_BYTES || bytes > audit.limit {
                let function = image
                    .names
                    .label(address)
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("{address:#010x}"));
                audit.listed.push(Frame {
                    function,
                    bytes,
                    excepted: excepted.contains(&address.get()),
                });
            }
        }
        audit.listed.sort_by(|a, b| {
            b.bytes
                .cmp(&a.bytes)
                .then_with(|| a.function.cmp(&b.function))
        });
        audit
    }
}

/// The frames of `image`'s `elf` under `policy` as a part of the record;
/// the frames check's warnings, or its configuration errors.
pub(crate) fn audit(
    image: &Image,
    policy: &StackPolicy,
    elf: CheckedElf,
) -> (Part, Result<Vec<String>>) {
    let frames = FrameAudit::of(image, policy, elf);
    let result = frames.check().map_err(Into::into);
    (Part::Frames { elf, frames }, result)
}
