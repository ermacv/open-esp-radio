//! Reviewed summaries of companion functions, such as the chip's ROM, that
//! the machine-code analysis cannot bound alone: each one's frame and the
//! functions it calls, checked against the companion where the analysis can.
use crate::{Analysis, FrameSource, Reason, Transfer, TransferKind};
use oer_tools_analysis_riscv_decode::{Address, Image, Offset};
use oer_tools_analysis_riscv_model::{Error, ErrorCode, Result, Work};
use serde::Deserialize;
use std::collections::BTreeSet;

/// One reviewed function.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    pub name: String,
    /// The function's start, which must carry `name` in its ELF.
    #[serde(deserialize_with = "image_address")]
    pub address: Address<Image>,
    /// Bytes below the entry `sp`.
    pub frame: u64,
    /// The functions it calls or jumps to, by name.
    #[serde(default)]
    pub calls: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Summaries {
    function: Vec<Summary>,
}

/// The summaries of a `[[function]]` TOML document.
pub fn parse(text: &str) -> Result<Vec<Summary>> {
    toml::from_str::<Summaries>(text)
        .map(|summaries| summaries.function)
        .map_err(|error| Error::new(ErrorCode::InvalidRequest, format!("summaries: {error}")))
}

/// A summary's address, its record's word one step inside.
fn image_address<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> core::result::Result<Address<Image>, D::Error> {
    u32::deserialize(deserializer).map(Address::new)
}

fn integrity(message: String) -> Error {
    Error::new(ErrorCode::Integrity, message)
}

/// Apply `summaries` to `analysis`, whose functions at `image` are the
/// image's own. Every summary must name its function's address. A summary of
/// a function the image reaches applies: where the analysis bounds the
/// function itself, the two must agree, and otherwise the summary stands for
/// it, unless the machine code resolves a target outside the function that
/// the summary does not name: then the function keeps its machine code's
/// facts with a [`Reason::SummaryOmits`] hole at each such site. The names of
/// the summaries that applied are returned: a summary no image of the
/// platform uses is stale, which the platform's audit checks over all its
/// images.
pub(crate) fn apply(
    analysis: &mut Analysis,
    image: &BTreeSet<Address<Image>>,
    summaries: &[Summary],
    control: &mut Work,
) -> Result<BTreeSet<String>> {
    let address_of = |analysis: &Analysis, name: &str| {
        analysis
            .functions
            .values()
            .find(|facts| facts.function.names.iter().any(|n| n == name))
            .map(|facts| facts.function.address)
    };
    for summary in summaries {
        let facts = analysis.functions.get(&summary.address).ok_or_else(|| {
            integrity(format!(
                "summary of {} at {:#010x}: no function starts there",
                summary.name, summary.address
            ))
        })?;
        if !facts.function.names.contains(&summary.name) {
            return Err(integrity(format!(
                "summary of {} at {:#010x}: the function there is {}",
                summary.name,
                summary.address,
                facts.function.label()
            )));
        }
    }
    // Every function the image's own functions reach, as the machine code
    // and the summaries that apply say.
    let mut reached = BTreeSet::new();
    let mut used = BTreeSet::new();
    let mut pending: Vec<Address<Image>> = Vec::new();
    for &address in image {
        pending.push(address);
    }
    while let Some(address) = pending.pop() {
        control.checkpoint(1)?;
        if let Some(summary) = summaries.iter().find(|s| s.address == address)
            && !used.contains(&summary.name)
        {
            // The reviewed table's number, one step inside: the frame's extent.
            let frame = Offset::of_field("summary frame", summary.frame)?;
            let mut calls = BTreeSet::new();
            for name in &summary.calls {
                let call = address_of(analysis, name).ok_or_else(|| {
                    integrity(format!("summary of {}: no function {name}", summary.name))
                })?;
                calls.insert(call);
            }
            let preserved = analysis.functions.get(&address).is_some_and(|facts| {
                facts
                    .transfers
                    .iter()
                    .all(|transfer| analysis.preserves(facts, transfer))
            });
            let facts = analysis.functions.get_mut(&address).expect("checked above");
            let bounded = facts.frame.is_some()
                && facts.holes.is_empty()
                && preserved
                && facts.transfers.iter().all(|t| t.target.is_some());
            // A target the machine code resolved outside the function that
            // the summary does not name: the summary leaves out a callee.
            // An address inside the function is its own code, which the
            // summary's frame covers; a summary names other functions only.
            let function = &facts.function;
            let mut omitted = Vec::new();
            for transfer in &facts.transfers {
                if let Some(target) = transfer.target
                    && !crate::inside(function, target)
                    && !calls.contains(&target)
                {
                    omitted.push(transfer.site);
                }
            }
            if bounded {
                let mut targets = BTreeSet::new();
                for target in facts.transfers.iter().filter_map(|t| t.target) {
                    targets.insert(target);
                }
                if facts.frame != Some(frame) || targets != calls {
                    let words = |set: &BTreeSet<Address<Image>>| {
                        set.iter().map(|a| a.get()).collect::<BTreeSet<u32>>()
                    };
                    let (targets, calls) = (words(&targets), words(&calls));
                    return Err(integrity(format!(
                        "summary of {} disagrees with its machine code: frame {:?} and calls \
                         {targets:x?}, summarized as {} and {calls:x?}",
                        summary.name,
                        facts.frame.map(Offset::get),
                        summary.frame
                    )));
                }
                used.insert(summary.name.clone());
            } else if !omitted.is_empty() {
                // Refused: the function keeps its machine code's facts, and
                // each site whose target the summary leaves out is a hole.
                facts
                    .holes
                    .extend(omitted.into_iter().map(|site| (site, Reason::SummaryOmits)));
            } else {
                // The summary stands for the function's code, its holes
                // and its calls through `t0` included. Its calls count below
                // its whole frame: a depth the machine code measured at the
                // summary's site, such as 0 before a `jal t0,
                // __riscv_save_N` at the entry, is not where they run.
                used.insert(summary.name.clone());
                facts.holes = Vec::new();
                facts.alternate_links = Vec::new();
                facts.site_depths = std::collections::BTreeMap::new();
                facts.frame = Some(frame);
                facts.source = Some(FrameSource::Summary);
                facts.transfers = calls
                    .into_iter()
                    .map(|target| Transfer {
                        site: summary.address,
                        target: Some(target),
                        kind: TransferKind::Call,
                        source: None,
                        table: None,
                        load: None,
                    })
                    .collect();
            }
        }
        let Some(facts) = analysis.functions.get(&address) else {
            continue;
        };
        for target in facts.transfers.iter().filter_map(|t| t.target) {
            if !image.contains(&target) && reached.insert(target) {
                pending.push(target);
            }
        }
    }
    Ok(used)
}
