//! Targets that facts outside the machine code give the indirect sites the
//! analysis left unresolved, with the fact each set comes from.
//!
//! Every fact gives a superset of what its sites can reach, so the facts of
//! one site unite. An empty set never resolves a site: it is a hole (a
//! no-candidate hole), never a site that reaches nothing.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Where a site's targets come from.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Fact {
    /// The image's one waker vtable, the executor's, by a census by type
    /// and by layout: every use of a typed waker clone function's address is
    /// that vtable's first word, and every row of four function pointers in
    /// data headed by a function the DWARF does not type is classified, so
    /// every waker the image builds carries it. It names no [`Assumption`];
    /// the census rests on the DWARF and the kept relocations being whole
    /// (a run-time vtable from an untyped clone function, or one in an
    /// executable section, is not found) and on memory safety (no unsafe
    /// code forges a vtable or a waker's vtable pointer).
    WakerVtables,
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
    /// checked and the waker vtable census classifies every vtable the
    /// DWARF and relocations show; the other facts found from types rest
    /// on the executor invariant.
    pub fn assumption(self) -> Option<Assumption> {
        match self {
            Self::StageTwoEntry | Self::WakerVtables | Self::Classes => None,
            Self::FieldType => Some(Assumption::ExecutorInvariant),
        }
    }
}

/// One site's targets and the facts that gave them.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Resolution {
    pub targets: BTreeSet<u32>,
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
    sites: BTreeMap<u32, Resolution>,
    /// Addresses a transfer leaves the analysed stack for good: the stack
    /// below the transfer belongs to the code it enters, not to this root.
    exits: BTreeSet<u32>,
    /// The direct calls by which an executor polls one of its tasks: each
    /// enters the task's code.
    task_polls: BTreeSet<u32>,
    /// The functions those calls enter: each task's root.
    task_roots: BTreeSet<u32>,
    /// Sites a fact refuses, whatever another fact gives them: a fact that
    /// answers for itself ([`Fact::Classes`]) leaves its refusal a hole.
    refused_sites: BTreeMap<u32, Refused>,
    /// Functions a fact refuses: a hole of every bound that reaches one.
    refused_functions: BTreeMap<u32, Vec<Refused>>,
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
    installed_entries: BTreeSet<u32>,
}

/// A refusal of a fact: where it lies, why, and what it names.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Refused {
    /// The site, the function, or (for the image) the address the refusal
    /// is reported at.
    pub at: u32,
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
        size_of::<(u32, Resolution)>() + size_of::<Fact>() + targets * size_of::<u32>()
    }

    /// Add the `targets` that `fact` gives `site`, to those other facts give.
    pub fn add(&mut self, site: u32, fact: Fact, targets: impl IntoIterator<Item = u32>) {
        let resolution = self.sites.entry(site).or_default();
        resolution.facts.insert(fact);
        resolution.targets.extend(targets);
    }

    /// Declare `address` an exit: a transfer that reaches it ends its path.
    pub fn add_exit(&mut self, address: u32) {
        self.exits.insert(address);
    }

    pub fn is_exit(&self, address: u32) -> bool {
        self.exits.contains(&address)
    }

    /// Declare the call at `site` an executor's poll of a task.
    pub fn add_task_poll(&mut self, site: u32) {
        self.task_polls.insert(site);
    }

    /// The calls by which an executor polls its tasks.
    pub fn task_polls(&self) -> &BTreeSet<u32> {
        &self.task_polls
    }

    /// Declare the function at `address` a task's root: the function an
    /// executor's task poll calls.
    pub fn add_task_root(&mut self, address: u32) {
        self.task_roots.insert(address);
    }

    /// The roots of the tasks the executor polls.
    pub fn task_roots(&self) -> &BTreeSet<u32> {
        &self.task_roots
    }

    /// Refuse the site `refused.at`: a hole whatever other facts give it.
    pub fn refuse_site(&mut self, refused: Refused) {
        self.refused_sites.insert(refused.at, refused);
    }

    /// Refuse the function at `function`: a hole of every bound reaching it.
    pub fn refuse_function(&mut self, function: u32, refused: Refused) {
        self.refused_functions
            .entry(function)
            .or_default()
            .push(refused);
    }

    /// Declare the function at `entry` a trap entry the image installs in
    /// place of the chip's: its depth joins every bound.
    pub fn add_installed_entry(&mut self, entry: u32) {
        self.installed_entries.insert(entry);
    }

    /// The trap entries the image installs.
    pub fn installed_entries(&self) -> &BTreeSet<u32> {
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

    /// Refuse the facts: a hole of every site the machine code leaves
    /// unresolved.
    pub fn refuse_facts(&mut self, refused: Refused) {
        self.refused_facts.push(refused);
    }

    /// Refuse every bound.
    pub fn refuse_every_bound(&mut self, refused: Refused) {
        self.refused_bounds.push(refused);
    }

    /// The refusal of `site`, if a fact refuses it.
    pub fn refused_site(&self, site: u32) -> Option<&Refused> {
        self.refused_sites.get(&site)
    }

    /// The refusals of the function at `function`.
    pub fn refused_function(&self, function: u32) -> &[Refused] {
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

    pub fn get(&self, site: u32) -> Option<&Resolution> {
        self.sites.get(&site)
    }

    pub fn iter(&self) -> impl Iterator<Item = (u32, &Resolution)> {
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
pub fn task_poll_sites(resolutions: &Resolutions) -> std::collections::BTreeSet<u32> {
    resolutions.task_polls().clone()
}
