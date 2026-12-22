//! Targets that facts outside the machine code give the indirect sites the
//! analysis left unresolved, with the fact each set comes from.
//!
//! Every fact gives a superset of what its sites can reach, so the facts of
//! one site unite. An empty set never resolves a site: it is a hole (a
//! no-candidate hole), never a site that reaches nothing.
use oer_portable_values_address_space::{Address, Image};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Where a site's targets come from.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Fact {
    /// The functions whose type can be a static field's function pointer.
    FieldType,
    /// The compiler's classes (`tasks/628`): a site in a function with a
    /// body of ours reaches every function whose address the program takes
    /// in a class of the indirect calls of that function's MIR closure, the
    /// classes closed over the retypings ([`crate::classes`]). It names no
    /// [`Assumption`]: its premises (the optimiser moves code only along
    /// calls; the prebuilt part is read in its archive) are held by the
    /// refusals of [`crate::classes`] and by the census, not assumed by a
    /// bound.
    Classes,
    /// The jump out of the bootstrap into the stage-two entry the stack
    /// policy names. The checks verify, in both ELFs, that the site jumps
    /// to the entry and that the entry installs its stack pointer before any
    /// stack access; the bootstrap's stack path ends there.
    StageTwoEntry,
}

/// What a resolution takes for granted that the analysis does not prove: a
/// bound resting on one is conditional, and names it.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub enum Assumption {
    /// The executor invariant: a pointer erased to `()` or to bytes is read
    /// back as its own type. Every fact found from the image's types but not
    /// enumerated whole rests on it: a field's function reaches a site only
    /// if no reinterpreted memory puts another function there. The points-to
    /// analysis of the interrupt-reachable sites is to prove it.
    ExecutorInvariant,
}

impl Assumption {
    /// The assumption's short name, for a report's label.
    pub fn name(self) -> &'static str {
        match self {
            Self::ExecutorInvariant => "ExecutorInvariant",
        }
    }
}

impl std::fmt::Display for Assumption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::ExecutorInvariant => {
                "the executor invariant (an erased pointer is read back as its own type)"
            }
        })
    }
}

impl Fact {
    /// What a resolution from this fact assumes: the stage-two entry is
    /// checked and the classes hold their premises by their refusals; the
    /// field types rest on the executor invariant.
    pub fn assumption(self) -> Option<Assumption> {
        match self {
            Self::StageTwoEntry | Self::Classes => None,
            Self::FieldType => Some(Assumption::ExecutorInvariant),
        }
    }
}

/// One site's targets and the facts that gave them.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Resolution {
    pub targets: BTreeSet<Address<Image>>,
    pub facts: BTreeSet<Fact>,
}

impl Resolution {
    /// Whether the site reaches exactly `targets`: a nonempty set. Waker
    /// vtables and field types are found, not listed, so their empty set is
    /// a hole.
    pub fn resolves(&self) -> bool {
        !self.targets.is_empty()
    }
}

/// The resolutions of an image's indirect sites, by site.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Resolutions {
    sites: BTreeMap<Address<Image>, Resolution>,
    /// Addresses a transfer leaves the analysed stack for good: the stack
    /// below the transfer belongs to the code it enters, not to this root.
    exits: BTreeSet<Address<Image>>,
    /// The direct calls by which an executor polls one of its tasks: each
    /// enters the task's code.
    task_polls: BTreeSet<Address<Image>>,
    /// The functions those calls enter: each task's root.
    task_roots: BTreeSet<Address<Image>>,
    /// Sites a fact refuses, whatever another fact gives them: a fact that
    /// answers for itself ([`Fact::Classes`]) leaves its refusal a hole.
    refused_sites: BTreeMap<Address<Image>, Refused>,
    /// Functions a fact refuses: a hole of every bound that reaches one.
    refused_functions: BTreeMap<Address<Image>, Vec<Refused>>,
    /// Refusals of the facts (missing facts, a forging form): a hole of
    /// every site the machine code leaves unresolved, whose targets those
    /// facts would give.
    refused_facts: Vec<Refused>,
    /// Refusals of every bound (an address the census cannot place, which
    /// may be entered with no site of ours).
    refused_bounds: Vec<Refused>,
    /// Trap entries the image installs in place of the chip's: each may be
    /// taken on whatever stack is current, so its depth is added to every
    /// bound.
    installed_entries: BTreeSet<Address<Image>>,
}

/// Where a refusal or a hole of a bound is reported: a transfer's site, a
/// function by its entry, the word that holds a code address, or the
/// image, which has no address.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Place {
    Site(Address<Image>),
    Function(Address<Image>),
    Held(Address<Image>),
    Image,
}

impl Place {
    /// Its address, where it has one: none for the image.
    pub const fn address(self) -> Option<Address<Image>> {
        match self {
            Self::Site(at) | Self::Function(at) | Self::Held(at) => Some(at),
            Self::Image => None,
        }
    }
}

impl core::fmt::Display for Place {
    /// An address as `0x` and eight hex digits; the image by its name.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.address() {
            Some(at) => write!(f, "{at:#010x}"),
            None => f.write_str("the image"),
        }
    }
}

/// A refusal of a fact: where it lies, why, and what it names.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Refused {
    /// Where the refusal is reported: the place its store names.
    pub at: Place,
    pub reason: crate::Reason,
    /// What the refusal names: the site's function and classes, the
    /// archive's function, the address and its holder, the unit.
    pub detail: String,
}

impl Resolutions {
    pub fn new() -> Self {
        Self::default()
    }

    /// The bytes [`Self::add`] of `targets` targets may request, for a
    /// builder to admit first: the site's entry, its fact and every target.
    pub fn admission(targets: usize) -> usize {
        size_of::<(Address<Image>, Resolution)>()
            + size_of::<Fact>()
            + targets * size_of::<Address<Image>>()
    }

    /// Add the `targets` that `fact` gives `site`, to those other facts give.
    pub fn add(
        &mut self,
        site: Address<Image>,
        fact: Fact,
        targets: impl IntoIterator<Item = Address<Image>>,
    ) {
        let resolution = self.sites.entry(site).or_default();
        resolution.facts.insert(fact);
        resolution.targets.extend(targets);
    }

    /// Declare `address` an exit: a transfer that reaches it ends its path.
    pub fn add_exit(&mut self, address: Address<Image>) {
        self.exits.insert(address);
    }

    pub fn is_exit(&self, address: Address<Image>) -> bool {
        self.exits.contains(&address)
    }

    /// Declare the call at `site` an executor's poll of a task.
    pub fn add_task_poll(&mut self, site: Address<Image>) {
        self.task_polls.insert(site);
    }

    /// The calls by which an executor polls its tasks.
    pub fn task_polls(&self) -> &BTreeSet<Address<Image>> {
        &self.task_polls
    }

    /// Declare the function at `address` a task's root: the function an
    /// executor's task poll calls.
    pub fn add_task_root(&mut self, address: Address<Image>) {
        self.task_roots.insert(address);
    }

    /// The roots of the tasks the executor polls.
    pub fn task_roots(&self) -> &BTreeSet<Address<Image>> {
        &self.task_roots
    }

    /// Refuse the site `site` for `reason`, naming `detail`: a hole
    /// whatever other facts give it.
    pub fn refuse_site(&mut self, site: Address<Image>, reason: crate::Reason, detail: String) {
        self.refused_sites.insert(
            site,
            Refused {
                at: Place::Site(site),
                reason,
                detail,
            },
        );
    }

    /// Refuse the function at `function` for `reason`, naming `detail`: a
    /// hole of every bound reaching it.
    pub fn refuse_function(
        &mut self,
        function: Address<Image>,
        reason: crate::Reason,
        detail: String,
    ) {
        self.refused_functions
            .entry(function)
            .or_default()
            .push(Refused {
                at: Place::Function(function),
                reason,
                detail,
            });
    }

    /// Declare the function at `entry` a trap entry the image installs in
    /// place of the chip's: its depth joins every bound.
    pub fn add_installed_entry(&mut self, entry: Address<Image>) {
        self.installed_entries.insert(entry);
    }

    /// The trap entries the image installs.
    pub fn installed_entries(&self) -> &BTreeSet<Address<Image>> {
        &self.installed_entries
    }

    /// These resolutions without their installed entries: an installed
    /// entry's own walk, which joins none to itself.
    pub fn without_installed_entries(&self) -> Self {
        Self {
            installed_entries: BTreeSet::new(),
            ..self.clone()
        }
    }

    /// Refuse the image's facts for `reason`, naming `detail`: a hole of
    /// every site the machine code leaves unresolved.
    pub fn refuse_facts(&mut self, reason: crate::Reason, detail: String) {
        self.refused_facts.push(Refused {
            at: Place::Image,
            reason,
            detail,
        });
    }

    /// Refuse every bound of the image for `reason`, naming `detail`.
    pub fn refuse_every_bound(&mut self, reason: crate::Reason, detail: String) {
        self.refused_bounds.push(Refused {
            at: Place::Image,
            reason,
            detail,
        });
    }

    /// Refuse every bound for the code address held at `held`, for
    /// `reason`, naming `detail`: it may be entered with no site of ours.
    pub fn refuse_held(&mut self, held: Address<Image>, reason: crate::Reason, detail: String) {
        self.refused_bounds.push(Refused {
            at: Place::Held(held),
            reason,
            detail,
        });
    }

    /// The refusal of `site`, if a fact refuses it.
    pub fn refused_site(&self, site: Address<Image>) -> Option<&Refused> {
        self.refused_sites.get(&site)
    }

    /// The refusals of the function at `function`.
    pub fn refused_function(&self, function: Address<Image>) -> &[Refused] {
        self.refused_functions
            .get(&function)
            .map_or(&[], Vec::as_slice)
    }

    /// The refusals of the facts.
    pub fn refused_facts(&self) -> &[Refused] {
        &self.refused_facts
    }

    /// The refusals of every bound.
    pub fn refused_bounds(&self) -> &[Refused] {
        &self.refused_bounds
    }

    /// Every refusal, for a report: of the image, of functions, of sites.
    pub fn refusals(&self) -> impl Iterator<Item = &Refused> {
        self.refused_bounds
            .iter()
            .chain(&self.refused_facts)
            .chain(self.refused_functions.values().flatten())
            .chain(self.refused_sites.values())
    }

    /// Add every resolution, exit, task poll and task root of `other`.
    pub fn extend(&mut self, other: Resolutions) {
        self.refused_sites.extend(other.refused_sites);
        for (function, refused) in other.refused_functions {
            self.refused_functions
                .entry(function)
                .or_default()
                .extend(refused);
        }
        self.refused_facts.extend(other.refused_facts);
        self.installed_entries.extend(other.installed_entries);
        self.refused_bounds.extend(other.refused_bounds);
        self.exits.extend(other.exits);
        self.task_polls.extend(other.task_polls);
        self.task_roots.extend(other.task_roots);
        for (site, resolution) in other.sites {
            let into = self.sites.entry(site).or_default();
            into.facts.extend(resolution.facts);
            into.targets.extend(resolution.targets);
        }
    }

    pub fn get(&self, site: Address<Image>) -> Option<&Resolution> {
        self.sites.get(&site)
    }

    pub fn iter(&self) -> impl Iterator<Item = (Address<Image>, &Resolution)> {
        self.sites
            .iter()
            .map(|(&site, resolution)| (site, resolution))
    }

    pub fn len(&self) -> usize {
        self.sites.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sites.is_empty()
    }
}

/// The direct calls by which an executor polls its tasks
/// ([`crate::task_poll_resolutions`]).
pub fn task_poll_sites(resolutions: &Resolutions) -> std::collections::BTreeSet<Address<Image>> {
    resolutions.task_polls().clone()
}

#[cfg(test)]
mod place_tests {
    use super::*;

    #[test]
    fn a_place_prints_its_address_or_the_image() {
        let at = Address::new(0x4000_0010);
        for place in [Place::Site(at), Place::Function(at), Place::Held(at)] {
            assert_eq!(place.address(), Some(at));
            assert_eq!(place.to_string(), "0x40000010");
        }
        assert_eq!(Place::Image.address(), None);
        assert_eq!(Place::Image.to_string(), "the image");
    }
}
