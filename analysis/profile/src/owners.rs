//! Whose the samples are: the innermost function whose work somebody's is, whatever was inlined into it and whatever it
//! called that several use.

use std::collections::BTreeMap;

use crate::Table;
use crate::names::{Group, group, path};

/// Where the executor waits for an interrupt: no work.
const WAIT: &str = "oer_soc_espressif_family_platform_executor::executor::wait_for_work";

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Owner {
    /// The hart waited for an interrupt.
    Wait,
    Of(Group),
    /// What several use, and no caller of it is known.
    Nobody,
}

/// The samples of one function of an owner at one level.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Owned {
    pub level: Option<u8>,
    pub owner: Owner,
    /// Its path without generic arguments.
    pub function: String,
    pub samples: u32,
}

/// Whose a chain of functions is, the outermost first.
fn owner<'a>(chain: impl DoubleEndedIterator<Item = &'a str>) -> Option<(Owner, String)> {
    chain.rev().find_map(|name| {
        let path = path(name);
        // A function of generic arguments has them behind its name.
        let path = path.trim_end_matches("::");
        let owner = if path == WAIT {
            Owner::Wait
        } else {
            Owner::Of(group(path)?)
        };
        Some((owner, path.to_owned()))
    })
}

impl Table {
    /// Each sample by its owner, the most first. One in a function of nobody's is its caller's as far as the return address
    /// told who that was.
    pub fn owned(&self) -> Vec<Owned> {
        let mut counts: BTreeMap<_, u32> = BTreeMap::new();
        let mut add = |level, (owner, function): (Owner, String), samples: u32| {
            let count = counts.entry((level, owner, function)).or_default();
            *count = count.saturating_add(samples);
        };
        for row in self.rows() {
            let function = row.function.as_deref().unwrap_or("(no known code)");
            let outermost = owner([function].into_iter());
            let mut rest = row.samples;
            for inlined in &row.inlined {
                let chain = [function]
                    .into_iter()
                    .chain(inlined.chain.iter().map(String::as_str));
                if let Some(of) = owner(chain) {
                    add(row.level, of, inlined.samples);
                    rest = rest.saturating_sub(inlined.samples);
                }
            }
            if let Some(of) = outermost {
                add(row.level, of, rest);
                continue;
            }
            // The callers were counted over the whole row, the samples that had an owner among them.
            for (caller, samples) in &row.callers {
                let samples = rest.min(*samples);
                if let Some(of) = owner([caller.as_str()].into_iter()) {
                    add(row.level, of, samples);
                    rest = rest.saturating_sub(samples);
                }
            }
            add(row.level, (Owner::Nobody, path(function)), rest);
        }
        let mut owned: Vec<_> = counts
            .into_iter()
            .filter(|(_, samples)| *samples != 0)
            .map(|((level, owner, function), samples)| Owned {
                level,
                owner,
                function,
                samples,
            })
            .collect();
        owned.sort_by_key(|owned| core::cmp::Reverse(owned.samples));
        owned
    }
}

#[cfg(test)]
mod tests {
    use oer_portable_values_address_space::{Address, Image};

    use super::*;
    use crate::{Account, Code, Sample, Site};

    const ENGINE: &str = "<oer_protocols_ieee80211_core_datapath::engine::Engine<X> as T>::intake";
    const NETWORK: &str = "oer_protocols_network_core::machine::Core::input::<Y>";

    struct Image0;

    impl Code for Image0 {
        fn at(&self, address: Address<Image>) -> oer_analysis_elf::Result<Option<Site>> {
            let site = |function: &str, inlined: &[&str]| {
                Some(Site {
                    function: function.to_owned(),
                    inlined: inlined.iter().map(|name| (*name).to_owned()).collect(),
                })
            };
            Ok(match address.get() {
                0x100..0x200 => site(ENGINE, &["core::mem::swap"]),
                0x200..0x300 => site(NETWORK, &[]),
                0x300..0x400 => site("memcpy", &["compiler_builtins::copy"]),
                0x400..0x500 => site(
                    "oer_soc_espressif_family_platform_executor::executor::Executor<B, 0>::run",
                    &[
                        "oer_soc_espressif_family_platform_executor::executor::wait_for_work::<B>",
                        "core::arch::wfi",
                    ],
                ),
                _ => None,
            })
        }
    }

    #[test]
    fn a_sample_is_of_the_innermost_that_is_somebodys_or_of_its_caller() {
        let sample = |level, pc, caller: Option<u32>| Sample {
            pc: Address::new(pc),
            caller: caller.map(Address::new),
            level: Some(level),
        };
        let samples = [
            // What the language inlined into the engine is the engine's, and a copy is of who called it.
            sample(63, 0x104, None),
            sample(63, 0x304, Some(0x110)),
            sample(0, 0x204, None),
            sample(0, 0x304, Some(0x210)),
            sample(0, 0x308, None),
            sample(0, 0x404, None),
        ];
        let account = Account {
            ticks: 6,
            missed: 0,
        };
        let mut owned = Table::of(account, &samples, &Image0).unwrap().owned();
        owned.sort();
        let of = |level, owner, function: &str, samples| Owned {
            level: Some(level),
            owner,
            function: function.to_owned(),
            samples,
        };
        assert_eq!(
            owned,
            [
                of(0, Owner::Wait, WAIT, 1),
                of(
                    0,
                    Owner::Of(Group::Network),
                    "oer_protocols_network_core::machine::Core::input",
                    2
                ),
                of(0, Owner::Nobody, "memcpy", 1),
                of(
                    63,
                    Owner::Of(Group::Engine),
                    "oer_protocols_ieee80211_core_datapath::engine::Engine::intake",
                    2
                ),
            ]
        );
    }
}
