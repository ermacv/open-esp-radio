//! The check of `polls`: no hart waits in a loop on a word behind the data
//! cache.
//!
//! A hart that loads one cached address again and again may keep the other
//! hart's miss waiting for good, in the arbitration that every image runs
//! with (`ESP_IDF_ISSUE_19369_DCACHE_ARBITRATION`). The loads that do so are
//! the analysis's ([`oer_build_image_stack::Poll`]); which memory lies behind
//! the cache is the chip's map.
//!
//! What it refuses: a load of an address behind the cache in a loop that
//! waits, or that counts and is not proven to end after a few turns ([`FEW`]), but the load of a
//! compiler's jump table in one that counts: that is a `match` in a loop over something else, whose end does not hang on the
//! table, which nobody writes; a loop that waits and whose address the analysis cannot
//! read, since the silence would hide the first; and one that waits while it
//! loads from its own stack, which may lie in the cached memory. An atomic
//! update goes round only while another writes, and is lawful anywhere. What
//! else it cannot read is in the report ([`Polls::render`]).
//!
//! A probe that polls so on purpose names the function in its manifest, and
//! a name that no such loop answers to is refused.
//!
//! [`Polls::render`]: oer_build_image_report::polls::Polls::render

use std::collections::BTreeSet;

use oer_build_chip_facts::Region;
use oer_build_image_report::polls::{Ends, Poll, Polls, Reads};
use oer_build_image_stack::{Lines, LoadAddress, Turns, jump_tables::Table};

use crate::Result;
use crate::stack::Image;

/// What a load at `address` reads, `cached` the regions behind the data cache and `tables` the image's jump tables.
fn reads(address: &LoadAddress, cached: &[Region], tables: &[Table]) -> Reads {
    match address {
        LoadAddress::Exact(at) => {
            let dispatches = at
                .iter()
                .all(|&address| tables.iter().any(|table| table.holds(address)));
            let addresses: Vec<u32> = at.iter().map(|address| address.get()).collect();
            if addresses.iter().any(|&address| {
                let (start, end) = (u64::from(address), u64::from(address) + 1);
                cached
                    .iter()
                    .any(|region| region.contains_range(start, end))
            }) {
                if dispatches {
                    Reads::JumpTable { addresses }
                } else {
                    Reads::Cached { addresses }
                }
            } else {
                Reads::Uncached { addresses }
            }
        }
        LoadAddress::Stack => Reads::Stack,
        LoadAddress::Unread => Reads::Unread,
    }
}

/// The record's part over the functions of `image`, the ROM's not among them.
///
/// # Errors
///
/// The image's debug information cannot be read.
pub(crate) fn part(image: &Image, cached: &[Region], root: &std::path::Path) -> Result<Polls> {
    let lines = Lines::of(&image.elf)?;
    let root = format!("{}/", root.display());
    let mut polls = Vec::new();
    for function in &image.functions {
        let Some(facts) = image.analysis.functions.get(&function.address) else {
            continue;
        };
        for poll in &facts.polls {
            polls.push(Poll {
                site: poll.site.get(),
                function: image
                    .names
                    .label(function.address)
                    .map_or_else(|| function.label(), str::to_owned),
                source: lines
                    .source_line(poll.site)?
                    .map(|line| line.strip_prefix(&root).map_or(line.clone(), str::to_owned)),
                reads: reads(&poll.address, cached, &image.jump_tables),
                ends: match poll.turns {
                    Turns::Wait => Ends::Waits,
                    Turns::Count => Ends::Counts,
                    Turns::CountTo(most) => Ends::CountsTo(most),
                    Turns::Change => Ends::Settles,
                },
            });
        }
    }
    polls.sort_by_key(|poll| poll.site);
    polls.dedup();
    Ok(Polls { polls })
}

/// How often a loop that counts may read one word behind the cache.
///
/// What it costs the other hart is taken by a model that is worse than what was seen: each read throws that hart's
/// miss back to its begin. Beside a hart that polls the PSRAM without an end the longest miss was 160 or 162 cycles in
/// nearly every run, and never more than 612. So eight reads cost 1 296 cycles, or 4 896 by the longest: 15 us at 320 MHz,
/// less than the 20 us that driver code may spin, and a thirteenth of the 65 535 cycles after which the hart that
/// waits takes an access fault. What a loop without a bound costs nobody knows: it may be for good, the vendor says.
///
/// SOURCE: `HW_S31_DCACHE_ARBITRATION_20261224`, `HW_S31_DCACHE_ARBITRATION_PSRAM_POLL_20261224`,
/// `ESP_IDF_ISSUE_19369_DCACHE_ARBITRATION` (`soc/espressif/esp32s31/registers/evidence/memory.toml`).
const FEW: u32 = 8;

/// Whether the rule forbids `poll`.
fn forbidden(poll: &Poll) -> bool {
    match (&poll.reads, poll.ends) {
        (Reads::Cached { .. }, Ends::CountsTo(most)) => most > FEW,
        (Reads::Cached { .. }, Ends::Waits | Ends::Counts)
        | (Reads::JumpTable { .. } | Reads::Stack | Reads::Unread, Ends::Waits) => true,
        (Reads::Uncached { .. }, _)
        | (Reads::Cached { .. }, Ends::Settles)
        | (
            Reads::JumpTable { .. } | Reads::Stack | Reads::Unread,
            Ends::Counts | Ends::CountsTo(_) | Ends::Settles,
        ) => false,
    }
}

/// The check: no load of `polls` is forbidden but in a function that `declared`
/// names, and each of these has one behind the data cache.
///
/// # Errors
///
/// The forbidden loads, each with its function and line, or a declared
/// function without one.
pub(crate) fn held(polls: &Polls, declared: &[String]) -> Result<()> {
    let mut answered = BTreeSet::new();
    let mut refused = Vec::new();
    for poll in polls.polls.iter().filter(|poll| forbidden(poll)) {
        if matches!(poll.reads, Reads::Cached { .. })
            && let Some(name) = declared.iter().find(|name| **name == poll.function)
        {
            answered.insert(name);
            continue;
        }
        refused.push(format!(
            "  {:#010x} in {} at {}: {}",
            poll.site,
            poll.function,
            poll.source.as_deref().unwrap_or("?"),
            poll.text()
        ));
    }
    if !refused.is_empty() {
        return Err(format!(
            "loops that load one address again and again, which behind the data cache may keep \
             the other hart waiting for good: wait for a wake, or poll a word whose place the \
             code names in SRAM:\n{}",
            refused.join("\n")
        )
        .into());
    }
    if let Some(name) = declared.iter().find(|name| !answered.contains(name)) {
        return Err(format!(
            "the manifest declares that `{name}` polls a word behind the data cache, and no loop \
             of the image does so there"
        )
        .into());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
