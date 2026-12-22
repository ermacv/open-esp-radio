//! The stacks' profiles: for each root of a stack report, what makes up its
//! bound ([`oer_build_image_stack::profile`]), as the image's record holds
//! them ([`oer_build_image_report::stack::Profiles`]); the report decides
//! nothing and fails no build.

use oer_build_image_report::stack::{
    ChainRecord, Cost, NextRecord, Profiles, RootProfile, ShareRecord, StepRecord,
};
use oer_build_image_stack::Bound;
use oer_build_image_stack::profile::{Chain, NEAR_PERCENT, Profile};
use oer_portable_values_address_space::Address;

use crate::Result;
use crate::stack::Image;

/// The profiles of `roots` of `image`, each a label and its bound.
///
/// # Errors
///
/// A bound's root is no function of the analysis.
pub fn profiles(image: &Image, roots: &[(String, &Bound)]) -> Result<Profiles> {
    let mut profiles = Vec::new();
    for (label, bound) in roots {
        let profile = image.analysis.profile(bound, &image.resolutions)?;
        profiles.push(match profile {
            Profile::Differs { bound, found } => RootProfile::Differs {
                label: label.clone(),
                bound: u64::from(bound.get()),
                found: u64::from(found.get()),
            },
            Profile::Read {
                bound: depth,
                worst,
                installed,
                costs,
                next,
                shares,
            } => RootProfile::Read {
                label: label.clone(),
                bound: u64::from(depth.get()),
                proven: bound.bytes.is_some(),
                installed: u64::from(installed.get()),
                worst: chain(image, &worst),
                costs: costs
                    .into_iter()
                    .map(|(address, cost)| Cost {
                        function: image.function_at(address),
                        address: address.get(),
                        frame: frame(image, address.get()),
                        cost: u64::from(cost.get()),
                    })
                    .collect(),
                next: next
                    .into_iter()
                    .map(|next| NextRecord {
                        avoided: image.function_at(next.avoided),
                        unavoidable: next
                            .unavoidable
                            .iter()
                            .map(|&address| image.function_at(address))
                            .collect(),
                        chain: next.chain.as_ref().map(|found| chain(image, found)),
                    })
                    .collect(),
                shares: shares
                    .into_iter()
                    .map(|share| ShareRecord {
                        percent: share.percent,
                        chains: share.chains,
                        at_least: share.saturated,
                    })
                    .collect(),
            },
        });
    }
    Ok(Profiles {
        near_percent: NEAR_PERCENT,
        roots: profiles,
    })
}

fn frame(image: &Image, address: u32) -> u64 {
    image
        .analysis
        .functions
        .get(&Address::new(address))
        .and_then(|facts| facts.frame)
        .map_or(0, |frame| u64::from(frame.get()))
}

fn chain(image: &Image, chain: &Chain) -> ChainRecord {
    ChainRecord {
        depth: u64::from(chain.depth.get()),
        steps: chain
            .steps
            .iter()
            .map(|step| StepRecord {
                function: image.function_at(step.function),
                address: step.function.get(),
                frame: u64::from(step.frame.get()),
                entry: u64::from(step.entry.get()),
                recursion: step.recursion,
            })
            .collect(),
    }
}
