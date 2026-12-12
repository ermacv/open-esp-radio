//! The stacks' profiles: for each root of a stack report, what makes up its
//! bound ([`oer_tools_image_stack::profile`]). Text and JSON beside the
//! stack report; the report decides nothing and fails no build.

use std::fmt::Write as _;

use oer_tools_image_stack::Bound;
use oer_tools_image_stack::profile::{Chain, NEAR_PERCENT, Profile};
use serde::Serialize;

use crate::Result;
use crate::stack::Image;

/// The runtime task stacks' profiles.
pub const RUNTIME_REPORT: &str = "runtime-stack-profile.txt";
pub const RUNTIME_JSON: &str = "runtime-stack-profile.json";
/// The bootstrap stack's profile.
pub const BOOTSTRAP_REPORT: &str = "bootstrap-stack-profile.txt";
pub const BOOTSTRAP_JSON: &str = "bootstrap-stack-profile.json";
/// The interrupt levels' profiles.
pub const INTERRUPT_REPORT: &str = "interrupt-stack-profile.txt";
pub const INTERRUPT_JSON: &str = "interrupt-stack-profile.json";

/// One root's profile as the JSON holds it.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum RootProfile {
    Read {
        label: String,
        bound: u64,
        proven: bool,
        installed: u64,
        worst: ChainRecord,
        costs: Vec<Cost>,
        next: Vec<NextRecord>,
        shares: Vec<ShareRecord>,
    },
    Differs {
        label: String,
        bound: u64,
        found: u64,
    },
}

#[derive(Clone, Debug, Serialize)]
pub struct ChainRecord {
    pub depth: u64,
    pub steps: Vec<StepRecord>,
}

#[derive(Clone, Debug, Serialize)]
pub struct StepRecord {
    pub function: String,
    pub address: u32,
    pub frame: u64,
    pub entry: u64,
    pub recursion: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Cost {
    pub function: String,
    pub address: u32,
    pub frame: u64,
    pub cost: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct NextRecord {
    pub avoided: String,
    pub unavoidable: Vec<String>,
    pub chain: Option<ChainRecord>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ShareRecord {
    pub percent: u64,
    pub chains: u64,
    pub at_least: bool,
}

/// The profiles of `roots` of `image`, each a label and its bound.
///
/// # Errors
///
/// A bound's root is no function of the analysis.
pub fn profiles(image: &Image, roots: &[(String, &Bound)]) -> Result<Vec<RootProfile>> {
    let mut profiles = Vec::new();
    for (label, bound) in roots {
        let profile = image.analysis.profile(bound, &image.resolutions)?;
        profiles.push(match profile {
            Profile::Differs { bound, found } => RootProfile::Differs {
                label: label.clone(),
                bound,
                found,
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
                bound: depth,
                proven: bound.bytes.is_some(),
                installed,
                worst: chain(image, &worst),
                costs: costs
                    .into_iter()
                    .map(|(address, cost)| Cost {
                        function: image.function_at(address),
                        address,
                        frame: frame(image, address),
                        cost,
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
    Ok(profiles)
}

fn frame(image: &Image, address: u32) -> u64 {
    image
        .analysis
        .functions
        .get(&address)
        .and_then(|facts| facts.frame)
        .unwrap_or(0)
}

fn chain(image: &Image, chain: &Chain) -> ChainRecord {
    ChainRecord {
        depth: chain.depth,
        steps: chain
            .steps
            .iter()
            .map(|step| StepRecord {
                function: image.function_at(step.function),
                address: step.function,
                frame: step.frame,
                entry: step.entry,
                recursion: step.recursion,
            })
            .collect(),
    }
}

/// The text of `profiles`.
pub fn render(profiles: &[RootProfile]) -> String {
    let mut out = String::from(
        "stack profiles: what makes up each bound, read over the bound's call graph; \
         decides nothing\n",
    );
    for profile in profiles {
        match profile {
            RootProfile::Differs {
                label,
                bound,
                found,
            } => {
                let _ = writeln!(
                    out,
                    "\n{label}: the profile's worst chain reaches {found} bytes, the bound \
                     {bound}: no profile"
                );
            }
            RootProfile::Read {
                label,
                bound,
                proven,
                installed,
                worst,
                costs,
                next,
                shares,
            } => {
                let state = if *proven { "proven" } else { "partial + ?" };
                let _ = writeln!(out, "\n{label}: {bound} bytes, {state}");
                if *installed != 0 {
                    let _ = writeln!(out, "  installed trap entries on top: {installed} bytes");
                }
                let _ = writeln!(
                    out,
                    "  worst chain (frame, depth at entry, depth at its deepest):"
                );
                render_steps(&mut out, worst);
                let _ = writeln!(
                    out,
                    "  cost (the bound less the bound with that frame zero), functions of the \
                     chains within {NEAR_PERCENT} % of the bound:"
                );
                for cost in costs {
                    let _ = writeln!(
                        out,
                        "    {:>7} {:>7} {}",
                        cost.cost, cost.frame, cost.function
                    );
                }
                for (index, next) in next.iter().enumerate() {
                    let rank = if index == 0 { "second" } else { "third" };
                    for unavoidable in &next.unavoidable {
                        let _ = writeln!(out, "  every chain passes {unavoidable}");
                    }
                    match &next.chain {
                        Some(found) => {
                            let _ = writeln!(
                                out,
                                "  {rank} chain, avoiding {}: {} bytes",
                                next.avoided, found.depth
                            );
                            render_steps(&mut out, found);
                        }
                        None => {
                            let _ = writeln!(out, "  {rank} chain: none avoids the frames above");
                        }
                    }
                }
                let _ = writeln!(out, "  root-to-leaf chains reaching a share of the bound:");
                for share in shares {
                    let at_least = if share.at_least { "at least " } else { "" };
                    let _ = writeln!(
                        out,
                        "    {:>3} %  {at_least}{}",
                        share.percent, share.chains
                    );
                }
            }
        }
    }
    out
}

fn render_steps(out: &mut String, chain: &ChainRecord) {
    for step in &chain.steps {
        let mark = if step.recursion {
            " (unfolded recursion)"
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "    {:>7} {:>7} {:>7} {}{mark}",
            step.frame,
            step.entry,
            step.entry.saturating_add(step.frame),
            step.function
        );
    }
}

/// Write the text and the JSON of `roots`' profiles into `output`.
///
/// # Errors
///
/// A profile cannot be read, or a file cannot be written.
pub fn write(
    fs: &dyn oer_tools_os_durable::FileSystem,
    image: &Image,
    roots: &[(String, &Bound)],
    output: &std::path::Path,
    (report, json): (&str, &str),
) -> Result<()> {
    let profiles = profiles(image, roots)?;
    crate::write_over(fs, output.join(report), render(&profiles))?;
    crate::write_over(fs, output.join(json), serde_json::to_vec_pretty(&profiles)?)?;
    Ok(())
}

#[cfg(test)]
mod tests;
