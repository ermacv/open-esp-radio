//! The panic check: the panic sites each root of an ELF reaches, by the
//! crate layer of the function that holds them, held to the image's budget.
//!
//! A panic site is a direct call or jump from a function a root reaches
//! (over what is resolved) into a panic entry ([`panic_entry`]), from a
//! function that is not one itself. The roots are those of the stack and
//! interrupt analyses: each interrupt context (hart and level, and each
//! hart's exception), each hart's task entry and each task root in the
//! runtime; the bootstrap root in the bootstrap. A site counts once per ELF
//! however many roots reach it.
//! The compiler's own calls count as any other: an image is compiled without the
//! panic of an async function that is polled after its end (`-Zasync-panic=no`).
//!
//! Each layer takes its budget from the image's
//! `[package.metadata.open-radio.panic-budget]`, and so do the sites the
//! `Hardware` interrupt contexts reach together (`hardware`, any layer);
//! what it does not name has 0. A count above its budget refuses the image, at
//! either level of the optimiser ([`Report::refusal`]); one below it is a
//! warning. Only a probe whose subject is a panic has a budget.

use oer_portable_values_address_space::{Address, Image as Space};
use std::collections::{BTreeMap, BTreeSet};

use oer_build_image_stack::Analysis;

use crate::Result;
use oer_build_image_bundle::CheckedElf;

/// The crate layer a function belongs to.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Layer {
    /// Generated register access: `soc/**/pac`, `pac-raw`, `*-pac`,
    /// `*-pac-raw`.
    Pac,
    /// `soc/<vendor>/<soc>/hal`.
    Hal,
    /// Every other crate below `soc/`: drivers, platform, adapters.
    Soc,
    Portable,
    Protocols,
    Firmware,
    /// `core`, `alloc`, `compiler_builtins`.
    Core,
    /// `embassy-*`.
    Embassy,
    /// Every other crate.
    ThirdParty,
    /// Functions whose name names no crate: `#[no_mangle]` and assembly
    /// symbols.
    Unnamed,
}

impl Layer {
    pub const ALL: [Self; 10] = [
        Self::Pac,
        Self::Hal,
        Self::Soc,
        Self::Portable,
        Self::Protocols,
        Self::Firmware,
        Self::Core,
        Self::Embassy,
        Self::ThirdParty,
        Self::Unnamed,
    ];

    /// The layer's key in the budget and the reports.
    pub fn key(self) -> &'static str {
        match self {
            Self::Pac => "pac",
            Self::Hal => "hal",
            Self::Soc => "soc",
            Self::Portable => "portable",
            Self::Protocols => "protocols",
            Self::Firmware => "firmware",
            Self::Core => "core",
            Self::Embassy => "embassy",
            Self::ThirdParty => "third-party",
            Self::Unnamed => "unnamed",
        }
    }

    fn of_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|layer| layer.key() == key)
    }

    /// The layer of a workspace package from its directory, relative to
    /// the workspace root; `None` outside the layered roots.
    pub fn of_directory(directory: &std::path::Path) -> Option<Self> {
        let parts: Vec<&str> = directory.iter().filter_map(|part| part.to_str()).collect();
        let last = *parts.last()?;
        Some(match *parts.first()? {
            "soc" if last == "hal" => Self::Hal,
            // A chip's bootstrap is an image of its own.
            "soc" if last == "bootstrap" => Self::Firmware,
            "soc"
                if ["pac", "pac-raw"].contains(&last)
                    || last.ends_with("-pac")
                    || last.ends_with("-pac-raw") =>
            {
                Self::Pac
            }
            "soc" => Self::Soc,
            "portable" => Self::Portable,
            "protocols" => Self::Protocols,
            "examples" => Self::Firmware,
            // The scenarios' services are wire vocabularies; their images,
            // probes and agent are firmware.
            "hil" if parts.get(1) == Some(&"services") => Self::Protocols,
            "hil" => Self::Firmware,
            _ => return None,
        })
    }
}

impl std::fmt::Display for Layer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.key())
    }
}

/// The layer of each workspace crate, by its Rust name (`oer_soc_espressif_esp32s31_hal`).
#[derive(Clone, Debug, Default)]
pub struct Layers {
    crates: BTreeMap<String, Layer>,
}

impl Layers {
    /// The layers of `packages`: (package name, directory relative to the
    /// workspace root). Packages outside the layered roots are left out.
    pub fn of_packages<'a>(
        packages: impl IntoIterator<Item = (&'a str, &'a std::path::Path)>,
    ) -> Self {
        Self {
            crates: packages
                .into_iter()
                .filter_map(|(name, directory)| {
                    Some((name.replace('-', "_"), Layer::of_directory(directory)?))
                })
                .collect(),
        }
    }

    /// The layer of the demangled function `name`: its crate's, the crate
    /// being the first path segment (of the self type, for `<T as Trait>`).
    pub fn of(&self, name: &str) -> Layer {
        let Some(krate) = crate_of(name) else {
            return Layer::Unnamed;
        };
        if let Some(&layer) = self.crates.get(krate) {
            return layer;
        }
        match krate {
            "core" | "alloc" | "compiler_builtins" => Layer::Core,
            _ if krate.starts_with("embassy_") => Layer::Embassy,
            _ => Layer::ThirdParty,
        }
    }
}

/// The crate a demangled function name starts with.
fn crate_of(name: &str) -> Option<&str> {
    let name = name.trim_start_matches(['<', '&', '[', '(', '*', ' ']);
    let name = name
        .strip_prefix("const ")
        .or_else(|| name.strip_prefix("mut "))
        .or_else(|| name.strip_prefix("dyn "))
        .unwrap_or(name)
        .trim_start_matches(['<', '&', '[', '(']);
    let end = name
        .find(|character: char| !(character.is_ascii_alphanumeric() || character == '_'))
        .filter(|&end| end > 0 && name[end..].starts_with("::"))?;
    Some(&name[..end])
}

/// Demangled compiler panic entries in the pinned toolchain, and the panic
/// handler: where a panic starts. Checked on the final
/// machine-code call graph, rather than source names, since optimization
/// outlines or removes helpers. That the pinned compiler still names them so is a test on it
/// (`build/image/build/tests/toolchain.rs`).
pub fn panic_entry(name: &str) -> bool {
    name.starts_with("core::panicking::")
        || name.starts_with("core::option::unwrap_failed")
        || name.starts_with("core::option::expect_failed")
        || name.starts_with("core::result::unwrap_failed")
        || (name.starts_with("core::slice::index::slice_index") && name.contains("fail"))
        || name.starts_with("core::cell::panic_already")
        || panic_handler(name)
}

/// The panic handler, as the compiler exports it.
pub fn panic_handler(name: &str) -> bool {
    name.ends_with("::rust_begin_unwind")
}

/// Hold the names of [`panic_entry`] to the compiler that built the runtime: the panic's report,
/// the placement of its path and the terminal path's data all find it by them, and a set that
/// lags the compiler leaves each with nothing to check. That the pinned compiler names a panic so
/// is a test on it (`build/image/build/tests/toolchain.rs`). What a runtime says beside it: what
/// enters the handler, `core::panicking::panic_fmt` alone and never inlined, is a panic entry too,
/// and a function of a panic's has the handler behind it. A runtime with neither holds no panic,
/// since the linker drops a handler that nothing enters.
///
/// # Errors
/// A panic entry without a handler, or a function that enters the handler and is no panic entry.
pub(crate) fn known_by_name(analysis: &Analysis, names: &crate::stack::Names) -> Result<()> {
    let lag = "the names that the checks know a panic by (`panics::panic_entry`) are not this \
               compiler's, so nothing of the panic's path is checked";
    let handlers: BTreeSet<Address<Space>> = names.addresses(panic_handler).collect();
    if handlers.is_empty() {
        // The names are the linked symbols': one that has a function of a panic's has a panic.
        let entry = names
            .addresses(panic_entry)
            .next()
            .map(|address| names.label(address).unwrap_or("a function without a name"));
        return match entry {
            None => Ok(()),
            Some(entry) => {
                Err(format!("the runtime has `{entry}` and no `rust_begin_unwind`: {lag}").into())
            }
        };
    }
    let mut unknown = Vec::new();
    for (&caller, facts) in &analysis.functions {
        let enters = facts
            .transfers
            .iter()
            .filter_map(|transfer| transfer.target)
            .any(|target| handlers.contains(&target));
        if !enters || handlers.contains(&caller) {
            continue;
        }
        if !names.any(caller, panic_entry) {
            unknown.push(names.label(caller).unwrap_or("a function without a name"));
        }
    }
    if unknown.is_empty() {
        return Ok(());
    }
    Err(format!(
        "`{}` enters the panic handler and is no panic entry: {lag}",
        unknown.join("`, `")
    )
    .into())
}

/// One panic site: a call or jump at `site` in `caller` into the panic entry
/// `entry`.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Site {
    pub caller: Address<Space>,
    pub site: Address<Space>,
    pub entry: Address<Space>,
}

/// The panic sites in the functions of `reached`.
pub fn sites(
    analysis: &Analysis,
    names: &crate::stack::Names,
    reached: &BTreeSet<Address<Space>>,
) -> BTreeSet<Site> {
    // A panic entry is one by any of its names.
    let entry = |address: Address<Space>| names.any(address, panic_entry);
    let mut sites = BTreeSet::new();
    for &caller in reached {
        if entry(caller) {
            continue;
        }
        let Some(facts) = analysis.functions.get(&caller) else {
            continue;
        };
        for transfer in &facts.transfers {
            if let Some(target) = transfer.target.filter(|&target| entry(target)) {
                sites.insert(Site {
                    caller,
                    site: transfer.site,
                    entry: target,
                });
            }
        }
    }
    sites
}

/// One root of an ELF, the functions its bound reaches and the panic
/// sites among them.
#[derive(Clone, Debug)]
pub struct Root {
    pub label: String,
    /// A `Hardware` interrupt context: it may reach no panic site.
    pub hardware: bool,
    pub sites: BTreeSet<Site>,
    /// The functions the root's bound reaches, by address.
    pub reached: BTreeSet<Address<Space>>,
}

impl Root {
    /// The root `label` over the functions it reaches.
    pub fn of(
        label: impl Into<String>,
        hardware: bool,
        analysis: &Analysis,
        names: &crate::stack::Names,
        reached: &BTreeSet<Address<Space>>,
    ) -> Self {
        Self {
            label: label.into(),
            hardware,
            sites: sites(analysis, names, reached),
            reached: reached.clone(),
        }
    }
}

/// The roots of the interrupt analysis: each hart's levels, `Hardware`
/// ones marked, and its exception.
pub(crate) fn interrupt_roots(
    image: &crate::stack::Image,
    stacks: &crate::interrupts::InterruptStacks,
) -> Vec<Root> {
    let mut roots = Vec::new();
    for hart in &stacks.harts {
        for level in &hart.levels {
            roots.push(Root::of(
                format!("hart{}-P{}", hart.core, level.level),
                stacks.hardware_level(hart.core, level.level),
                &image.analysis,
                &image.names,
                &level.bound.reached,
            ));
        }
        roots.push(Root::of(
            format!("hart{}-exception", hart.core),
            false,
            &image.analysis,
            &image.names,
            &hart.exception.bound.reached,
        ));
    }
    roots
}

/// The roots of a stack audit: each hart's task entry and each task root,
/// or the bootstrap root.
pub(crate) fn stack_roots(
    image: &crate::stack::Image,
    audit: &crate::stack::StackAudit,
    policy: &oer_build_chip_profile::policy::StackPolicy,
) -> Vec<Root> {
    audit
        .roots(policy)
        .into_iter()
        .map(|(label, bound)| Root::of(label, false, &image.analysis, &image.names, &bound.reached))
        .collect()
}

/// The budget of one ELF: by layer, and for the `Hardware` contexts.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Limits {
    pub layers: BTreeMap<Layer, usize>,
    /// Distinct sites over all `Hardware` interrupt contexts, any layer.
    pub hardware: usize,
}

/// The image's panic budget of each ELF.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Budget {
    pub runtime: Limits,
    pub bootstrap: Limits,
}

/// The budget key of the `Hardware` interrupt contexts.
pub const HARDWARE: &str = "hardware";

impl Budget {
    /// The budget an image declares under `panic-budget`, a table of
    /// `runtime` and `bootstrap`, each a table of layer keys (and
    /// `hardware`) and site counts:
    /// `{ runtime = { core = 12, hardware = 2 }, bootstrap = { core = 3 } }`.
    /// Nothing declared is a budget of 0 everywhere.
    pub fn parse(declared: Option<&serde_json::Value>) -> Result<Self> {
        let mut budget = Self::default();
        let Some(declared) = declared else {
            return Ok(budget);
        };
        let table = declared
            .as_object()
            .ok_or("`panic-budget` is a table of `runtime` and `bootstrap`")?;
        for (elf, layers) in table {
            let target = match elf.as_str() {
                "runtime" => &mut budget.runtime,
                "bootstrap" => &mut budget.bootstrap,
                other => {
                    return Err(format!(
                        "`panic-budget` names `{other}`; only `runtime` and `bootstrap` exist"
                    )
                    .into());
                }
            };
            let layers = layers
                .as_object()
                .ok_or_else(|| format!("`panic-budget.{elf}` is a table of layers"))?;
            for (key, count) in layers {
                let count = count
                    .as_u64()
                    .and_then(|count| usize::try_from(count).ok())
                    .ok_or_else(|| {
                        format!("`panic-budget.{elf}.{key}` is a site count, not {count}")
                    })?;
                if key == HARDWARE {
                    target.hardware = count;
                    continue;
                }
                let layer = Layer::of_key(key).ok_or_else(|| {
                    format!(
                        "`panic-budget.{elf}` names the unknown layer `{key}`; the keys are {}, \
                         {HARDWARE}",
                        Layer::ALL.map(Layer::key).join(", ")
                    )
                })?;
                target.layers.insert(layer, count);
            }
        }
        Ok(budget)
    }

    fn limits(&self, elf: CheckedElf) -> &Limits {
        match elf {
            CheckedElf::Runtime => &self.runtime,
            CheckedElf::Bootstrap => &self.bootstrap,
        }
    }

    /// The budget of `layer` in `elf`.
    pub fn of(&self, elf: CheckedElf, layer: Layer) -> usize {
        self.limits(elf).layers.get(&layer).copied().unwrap_or(0)
    }

    /// The budget of the `Hardware` contexts in `elf`.
    pub fn hardware(&self, elf: CheckedElf) -> usize {
        self.limits(elf).hardware
    }
}

/// What the panic check of an image reads besides its ELF.
#[derive(Clone, Debug, Default)]
pub struct Contract {
    pub layers: Layers,
    pub budget: Budget,
}

/// The panic sites of one ELF's roots.
#[derive(Debug)]
pub struct Report<'a> {
    pub elf: CheckedElf,
    pub roots: Vec<Root>,
    pub names: &'a crate::stack::Names,
}

/// The sites that one budget holds.
struct Held {
    sites: Vec<Site>,
    budget: usize,
    /// Where they are, in words.
    place: String,
    /// The budget's key in the manifest.
    key: &'static str,
}

fn counted(sites: usize) -> String {
    match sites {
        1 => "1 panic site".to_owned(),
        sites => format!("{sites} panic sites"),
    }
}

impl Report<'_> {
    fn name(&self, address: Address<Space>) -> String {
        self.names
            .label(address)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{address:#010x}"))
    }

    fn layer(&self, contract: &Contract, site: &Site) -> Layer {
        contract.layers.of(&self.name(site.caller))
    }

    /// Every distinct site any root reaches.
    fn all_sites(&self) -> BTreeSet<Site> {
        self.roots
            .iter()
            .flat_map(|root| root.sites.iter().copied())
            .collect()
    }

    /// Every distinct site a `Hardware` context reaches.
    fn hardware_sites(&self) -> BTreeSet<Site> {
        self.roots
            .iter()
            .filter(|root| root.hardware)
            .flat_map(|root| root.sites.iter().copied())
            .collect()
    }

    /// The distinct sites of each layer over all roots.
    pub fn counts(&self, contract: &Contract) -> BTreeMap<Layer, usize> {
        let mut counts = BTreeMap::new();
        for site in self.all_sites() {
            *counts.entry(self.layer(contract, &site)).or_insert(0) += 1;
        }
        counts
    }

    /// Each layer that has a site or a budget, and the hardware contexts together.
    fn held(&self, contract: &Contract) -> Vec<Held> {
        let mut by_layer: BTreeMap<Layer, Vec<Site>> = BTreeMap::new();
        for site in self.all_sites() {
            by_layer
                .entry(self.layer(contract, &site))
                .or_default()
                .push(site);
        }
        let mut held: Vec<_> = Layer::ALL
            .into_iter()
            .map(|layer| Held {
                sites: by_layer.remove(&layer).unwrap_or_default(),
                budget: contract.budget.of(self.elf, layer),
                place: format!("in the {layer} layer"),
                key: layer.key(),
            })
            .collect();
        held.push(Held {
            sites: self.hardware_sites().into_iter().collect(),
            budget: contract.budget.hardware(self.elf),
            place: "from the hardware interrupt contexts".to_owned(),
            key: HARDWARE,
        });
        held
    }

    /// What refuses the image: each place with more sites than its budget, with the functions
    /// that hold them.
    pub fn refusal(&self, contract: &Contract) -> Option<String> {
        let over: Vec<_> = self
            .held(contract)
            .iter()
            .filter(|held| held.sites.len() > held.budget)
            .map(|held| {
                let functions: BTreeSet<_> = held
                    .sites
                    .iter()
                    .map(|site| self.name(site.caller))
                    .collect();
                format!(
                    "{} {}, over the budget of {}: {}",
                    counted(held.sites.len()),
                    held.place,
                    held.budget,
                    functions.into_iter().collect::<Vec<_>>().join(", ")
                )
            })
            .collect();
        (!over.is_empty()).then(|| over.join("; "))
    }

    /// Each budget that is above what the image has: it is to be lowered.
    pub fn warnings(&self, contract: &Contract) -> Vec<String> {
        let elf = self.elf.name();
        self.held(contract)
            .iter()
            .filter(|held| held.sites.len() < held.budget)
            .map(|held| {
                format!(
                    "{elf} reaches {} {}, under the budget of {}: lower `panic-budget.{elf}.{}` to {}",
                    counted(held.sites.len()),
                    held.place,
                    held.budget,
                    held.key,
                    held.sites.len()
                )
            })
            .collect()
    }

    /// The record's part: the counts and budget by layer, each root's sites
    /// by layer, and every site with the roots that reach it.
    pub fn part(&self, contract: &Contract) -> oer_build_image_report::panics::Panics {
        use oer_build_image_report::panics::{Budgeted, PanicRoot, PanicSite};
        let counts = self.counts(contract);
        let roots = self
            .roots
            .iter()
            .map(|root| {
                let mut by_layer: BTreeMap<Layer, usize> = BTreeMap::new();
                for site in &root.sites {
                    let count = by_layer.entry(self.layer(contract, site)).or_insert(0);
                    *count = count.saturating_add(1);
                }
                PanicRoot {
                    label: root.label.clone(),
                    hardware: root.hardware,
                    by_layer: by_layer
                        .into_iter()
                        .map(|(layer, count)| (layer.key().to_owned(), count))
                        .collect(),
                }
            })
            .collect();
        let all = self.all_sites();
        let sites = all
            .iter()
            .map(|site| PanicSite {
                class: self.layer(contract, site).key().to_owned(),
                caller: self.name(site.caller),
                site: site.site.get(),
                entry: self.name(site.entry),
                roots: self
                    .roots
                    .iter()
                    .filter(|root| root.sites.contains(site))
                    .map(|root| root.label.clone())
                    .collect(),
            })
            .collect();
        oer_build_image_report::panics::Panics {
            layers: Layer::ALL
                .into_iter()
                .map(|layer| Budgeted {
                    name: layer.key().to_owned(),
                    sites: counts.get(&layer).copied().unwrap_or(0),
                    budget: contract.budget.of(self.elf, layer),
                })
                .collect(),
            hardware: Budgeted {
                name: HARDWARE.to_owned(),
                sites: self.hardware_sites().len(),
                budget: contract.budget.hardware(self.elf),
            },
            warnings: self.warnings(contract),
            roots,
            sites,
        }
    }

    /// The text report of [`Report::part`].
    pub fn render(&self, contract: &Contract) -> String {
        self.part(contract).render()
    }
}

#[cfg(test)]
mod tests;
