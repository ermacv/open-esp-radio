//! The compiler's classes as a fact of the image's indirect sites,
//! and the refusals that hold its premises.
//!
//! **A site's targets.** A site in a function with a body of ours (an
//! instance the compiler read) takes the classes of the indirect calls of
//! that function's MIR closure: its instance and every instance its calls
//! reach, the direct ones and, through each class it calls, every member of
//! that class (the optimiser moves code only along calls, a devirtualised
//! one among them). Its targets are
//! the functions whose address the program takes in one of those classes and
//! the image holds: a relocation makes it. A call through a value reaches
//! no other. The classes are closed over the retypings (a pointer of class
//! `D` given class `C` makes `D`'s members `C`'s). The graph's edges stay
//! the image's: the closure classes a site and adds no edge (rule 1).
//!
//! **The fact answers for itself.** A site whose classes have no member the
//! image holds is refused ([`Reason::NoClassMember`]), whatever another fact
//! gives it: the union with today's facts may widen a site's set and may not
//! hide that the classes found nothing.
//!
//! **A function's own `match`.** One such site is no call: an open plain
//! jump of a function that makes the address of a compiler's table whose
//! words all lie in it ([`crate::jump_tables::switches`]). It stays in the
//! function, whose whole code the sweep reads.
//!
//! **A pointer of no known class.** Prebuilt code may make a function's
//! address and hand it to ours. Where the image holds one that no class
//! explains, a pointer class without a member is not known to be empty: a
//! site of a function that calls through it is refused, whatever its other
//! classes give.
//!
//! **The prebuilt part** (rules 2 and 3). The closure continues into the
//! functions it has no body for, read in the toolchain's archives, and
//! through their transfers, back into ours where they lead there. A function
//! whose closure reaches an archive function with an indirect site, an
//! unread offset ([`archive::Read::undecoded`]) or a return through `t0`
//! that is no return by rule 3 is refused where a bound reaches it
//! ([`Reason::PrebuiltSite`]); so is an indirect site of the image in an
//! archive function. Rule 3: a jump through `t0` is a return where every
//! transfer into the function links `t0`, the function does not write
//! `t0`, and the jump is its only way out. A table's dispatch in an archive
//! function is a site: no structural check reads an archive's tables. An
//! archive's vtables name the methods they hold ([`archive::Method`]): each
//! is a member of its trait method's class, so a call of that method by our
//! code reaches it.
//!
//! **The census is the cross-check.** Every function entry whose address
//! the image's relocations make (a use that makes it: not the low part
//! completing a high part) is a member of a class (a target of the facts,
//! by any of its names), a method an archive's vtable holds, wherever its
//! address lies, a declared root or bound, a word of a generated object whose
//! every word the hardware enters (the vector table), or made by an archive
//! function (the prebuilt part, whose own sites refuse where reached). An
//! address inside a function is made by that function alone, or lies in a
//! table of the compiler's, which [`crate::jump_tables`] places.
//! Any other address ([`Reason::Unexplained`]), and one whose relocation
//! cannot be read, named with the
//! code or data that holds it, is a hole of every bound: the hardware may
//! enter it through a register the image writes, or code not ours given it,
//! with no site of ours, on whatever stack is current. A forging form in the
//! facts ([`Reason::Forged`]) and a crate whose facts are missing
//! ([`Reason::FactsMissing`]) refuse the facts: a hole of every site the
//! machine code leaves unresolved, whose targets the facts would give; a
//! bound that reaches no such site does not rest on them.

use std::collections::{BTreeMap, BTreeSet};

use oer_analysis_riscv_decode::Reg;
use oer_portable_values_address_space::{Address, Image, Offset};

use crate::Reason;
use crate::archive::{self, Exit};
use crate::resolutions::{Fact, Resolutions};
use crate::taken::{self, Class};

/// What the classes read of an image.
#[derive(Clone, Debug, Default)]
pub struct View {
    /// Every function's raw names, by its entry.
    pub functions: BTreeMap<Address<Image>, Vec<String>>,
    /// Every indirect site the image's code leaves unresolved, with the
    /// entry of the function that holds it.
    pub sites: Vec<(Address<Image>, Address<Image>)>,
    /// Every function entry a relocation makes: the relocation's address
    /// and the entry.
    pub addresses: Vec<(Address<Image>, Address<Image>)>,
    /// Every address inside a function, not its entry, that another place
    /// than that function or a table of the compiler's makes: the
    /// relocation's address, the address and the function's entry.
    pub inside: Vec<(Address<Image>, Address<Image>, Address<Image>)>,
    /// The relocations that make an address the reader cannot read.
    pub unread: Vec<u64>,
    /// The open plain jumps that may be their function's own `match`
    /// ([`crate::jump_tables::switches`]).
    pub switches: BTreeSet<Address<Image>>,
    /// Every address of data a relocation makes, with the relocations'
    /// addresses: whose object a refused word lies in, and who reads it.
    pub data: BTreeMap<Address<Image>, Vec<Address<Image>>>,
    /// The entries the pipeline declares and the image was checked to hold
    /// (the roots), and the layout's bounds that equal a function's entry.
    pub declared: BTreeSet<Address<Image>>,
    /// The extents (start, end) of the objects the pipeline generates whose
    /// every word is an entry the hardware enters: the vector table, for
    /// every hart of the chip, a hart this image leaves unused among them.
    pub declared_holders: Vec<(Address<Image>, Address<Image>)>,
}

impl View {
    /// The entry of the function that holds `address`, if one does.
    fn holder(
        &self,
        address: Address<Image>,
        sizes: &BTreeMap<Address<Image>, Offset>,
    ) -> Option<Address<Image>> {
        let (&entry, _) = self.functions.range(..=address).next_back()?;
        let size = sizes.get(&entry).copied().unwrap_or(Offset::new(0));
        address
            .checked_sub(entry)
            .is_some_and(|offset| offset < size)
            .then_some(entry)
    }

    /// Where the word at `at` lies: the function that makes the address, or
    /// data, with the code that makes the nearest address at or below it,
    /// through at most [`HOLDERS`] objects of data that hold one another.
    fn held_in(&self, at: Address<Image>, sizes: &BTreeMap<Address<Image>, Offset>) -> String {
        let name = |entry| label(self.functions.get(&entry), entry);
        if let Some(entry) = self.holder(at, sizes) {
            return format!(" in {}", name(entry));
        }
        let mut words = vec![at];
        for _ in 0..HOLDERS {
            let mut above = Vec::new();
            for word in &words {
                if let Some((_, makers)) = self.data.range(..=word).next_back() {
                    above.extend(makers.iter().copied());
                }
            }
            let users: BTreeSet<String> = above
                .iter()
                .filter_map(|&maker| self.holder(maker, sizes))
                .map(name)
                .collect();
            if !users.is_empty() {
                let users = users.into_iter().collect::<Vec<_>>().join(", ");
                return format!(" in data that {users} reads");
            }
            words = above;
        }
        " in data".to_owned()
    }
}

/// How many objects of data a refusal follows to the code that reads them: a
/// message's reach, which decides nothing.
const HOLDERS: usize = 4;

/// The view of `analysis` and `image`, with the `declared` entries. `tables`
/// holds the compiler's jump tables, whose words lie inside a function and are
/// checked as tables ([`crate::jump_tables`]).
pub fn view(
    image: &oer_analysis_riscv_program::facts::ImageFacts<'_>,
    analysis: &crate::Analysis,
    declared: BTreeSet<Address<Image>>,
    declared_holders: Vec<(Address<Image>, Address<Image>)>,
    tables: &crate::jump_tables::View,
) -> (View, BTreeMap<Address<Image>, Offset>) {
    let mut view = View {
        declared,
        declared_holders,
        switches: crate::jump_tables::switches(tables, analysis),
        ..View::default()
    };
    let mut sizes = BTreeMap::new();
    for (&entry, facts) in &analysis.functions {
        view.functions.insert(entry, facts.function.names.clone());
        sizes.insert(entry, facts.function.size);
        for transfer in &facts.transfers {
            if transfer.target.is_none() {
                view.sites.push((transfer.site, entry));
            }
        }
    }
    view.sites.sort_unstable();
    view.sites.dedup();
    for address_use in image.address_uses() {
        // A use that makes an address: a low part completes the high part
        // that makes it (a `PCREL_LO12` names its `auipc`'s label, not the
        // address). The index holds no hint and no transfer.
        if matches!(
            address_use.role,
            oer_analysis_riscv_program::rv32::Role::PcRelativeLow
                | oer_analysis_riscv_program::rv32::Role::AbsoluteLow
        ) {
            continue;
        }
        if address_use.role == oer_analysis_riscv_program::rv32::Role::Hint {
            continue;
        }
        // Whatever the relocation names, a function, a section or a linker
        // script's symbol, is the address it makes.
        let (Ok(at), Some(value)) = (
            Address::of_field("relocation offset", address_use.relocation.at),
            address_use.value.canonical().map(Address::new),
        ) else {
            view.unread.push(address_use.relocation.at);
            continue;
        };
        let holds = |address: Address<Image>| {
            analysis
                .functions
                .range(..=address)
                .next_back()
                .filter(|(_, facts)| crate::inside(&facts.function, address))
                .map(|(&entry, _)| entry)
        };
        match holds(value) {
            // No code.
            None => view.data.entry(value).or_default().push(at),
            Some(entry) if entry == value => view.addresses.push((at, value)),
            Some(entry) if holds(at) == Some(entry) => {}
            // A table of the compiler's lies in its own function.
            Some(_) if tables.tables.iter().any(|table| table.holds(at)) => {}
            Some(entry) => view.inside.push((at, value, entry)),
        }
    }
    (view, sizes)
}

/// Whether `symbol` is a linker script's absolute symbol (a section's
/// bound, typed by nothing and in no section): it names no function or
/// object, even where its value equals one's address, as a placed
/// section's copy loop bounds do. The check of an image's installed traps
/// leaves its uses out; the census takes the address for what it is, and the
/// layout's bounds are declared.
pub fn names_a_bound(symbol: &oer_analysis_elf::LinkedSymbol<'_>) -> bool {
    symbol.kind == oer_analysis_elf::SymbolKind::Unknown && symbol.section.is_none()
}

/// The compiler's facts indexed for the closures.
struct Index<'a> {
    fact: &'a taken::Fact,
    /// The direct callees of each instance read.
    callees: BTreeMap<&'a str, Vec<&'a str>>,
    /// The classes of each instance's indirect calls.
    calls: BTreeMap<&'a str, BTreeSet<&'a Class>>,
    /// The archive's reading by symbol.
    archive: BTreeMap<&'a str, &'a archive::Read>,
    /// Each class's members' symbols, closed over the retypings.
    members: BTreeMap<&'a Class, BTreeSet<&'a str>>,
    /// Each class's methods in the archives' vtables. No closure enters one:
    /// a prebuilt body is inlined nowhere, so its calls stay its own.
    methods: BTreeMap<&'a Class, BTreeSet<&'a str>>,
}

/// Whether two paths name one trait method: the trait's and the method's own
/// names, whichever module each path reaches the trait through.
fn same_method(left: &str, right: &str) -> bool {
    left.rsplit("::").take(2).eq(right.rsplit("::").take(2))
}

impl<'a> Index<'a> {
    fn of(fact: &'a taken::Fact) -> Self {
        let mut callees: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for edge in &fact.edges {
            callees
                .entry(edge.caller.as_str())
                .or_default()
                .push(edge.callee.as_str());
        }
        let mut calls: BTreeMap<&str, BTreeSet<&Class>> = BTreeMap::new();
        for call in &fact.calls {
            calls
                .entry(call.instance.as_str())
                .or_default()
                .insert(&call.class);
        }
        let archive = fact
            .prebuilt
            .read
            .iter()
            .map(|read| (read.symbol.as_str(), read))
            .collect();
        // A call of class `C` reaches the members of every class retyped
        // into `C`, transitively.
        let mut into: BTreeMap<&Class, BTreeSet<&Class>> = BTreeMap::new();
        for retyping in &fact.retypings {
            into.entry(&retyping.to).or_default().insert(&retyping.from);
        }
        let mut direct: BTreeMap<&Class, BTreeSet<&str>> = BTreeMap::new();
        for target in &fact.targets {
            direct
                .entry(&target.class)
                .or_default()
                .insert(target.symbol.as_str());
        }
        let mut members = BTreeMap::new();
        let mut methods = BTreeMap::new();
        let classes: BTreeSet<&Class> = calls.values().flatten().copied().collect();
        for class in classes {
            let mut seen = BTreeSet::from([class]);
            let mut work = Vec::from([class]);
            let mut found = BTreeSet::new();
            while let Some(class) = work.pop() {
                found.extend(direct.get(class).into_iter().flatten().copied());
                for from in into.get(class).into_iter().flatten() {
                    if seen.insert(from) {
                        work.push(from);
                    }
                }
            }
            members.insert(class, found);
            let prebuilt: BTreeSet<&str> = fact
                .prebuilt
                .methods
                .iter()
                .filter(|held| {
                    seen.iter().any(|class| match class {
                        Class::Method { method } => same_method(method, &held.method),
                        _ => false,
                    })
                })
                .map(|held| held.symbol.as_str())
                .collect();
            methods.insert(class, prebuilt);
        }
        Self {
            fact,
            callees,
            calls,
            archive,
            members,
            methods,
        }
    }

    /// The closure of `symbol`: the classes of its indirect calls, and the
    /// first archive function it reaches that refuses, with why.
    fn closure(&self, symbol: &'a str) -> (BTreeSet<&'a Class>, Option<(String, &'static str)>) {
        let instances: BTreeSet<&str> = self
            .fact
            .instances
            .iter()
            .map(|read| read.symbol.as_str())
            .collect();
        let mut classes = BTreeSet::new();
        let mut refused = None;
        let mut seen = BTreeSet::from([symbol]);
        let mut work = Vec::from([symbol]);
        while let Some(symbol) = work.pop() {
            let next: Vec<&str> = if instances.contains(symbol) {
                // Its direct callees, and every member of each class it
                // calls: a devirtualised, inlined callee's own indirect
                // calls are the caller's.
                let called = self.calls.get(symbol).into_iter().flatten().copied();
                let mut next = self.callees.get(symbol).cloned().unwrap_or_default();
                for class in called {
                    classes.insert(class);
                    next.extend(self.members.get(class).into_iter().flatten().copied());
                }
                next
            } else if let Some(read) = self.archive.get(symbol) {
                if refused.is_none()
                    && let Some(why) = refusal(read)
                {
                    refused = Some((read.symbol.clone(), why));
                }
                read.transfers.iter().map(String::as_str).collect()
            } else {
                // A callee without a body anywhere (rule 4): counted by kind
                // in the fact, no code to read.
                Vec::new()
            };
            for callee in next {
                if seen.insert(callee) {
                    work.push(callee);
                }
            }
        }
        (classes, refused)
    }
}

/// Why the archive function `read` refuses, if it does.
fn refusal(read: &archive::Read) -> Option<&'static str> {
    if !read.indirect.is_empty() {
        return Some("an indirect site");
    }
    if !read.undecoded.is_empty() {
        return Some("an offset the decoder cannot read");
    }
    let t0 = Reg::T0.number();
    let through_t0 = read
        .exits
        .iter()
        .any(|exit| matches!(exit, Exit::Return { register, .. } if *register == t0));
    if through_t0 && !rule_3(read) {
        return Some("a return through `t0` that is no return by rule 3");
    }
    None
}

/// Rule 3 ([`crate::sweep::alternate_return`]) of an archive's function.
fn rule_3(read: &archive::Read) -> bool {
    crate::sweep::alternate_return(
        read.entries.iter().map(|entry| entry.link),
        read.writes_t0,
        read.exits.len(),
    )
}

fn label(names: Option<&Vec<String>>, address: Address<Image>) -> String {
    names
        .and_then(|names| names.first())
        .map(|name| oer_analysis_elf::demangle(name))
        .unwrap_or_else(|| format!("{address:#010x}"))
}

fn describe(classes: &BTreeSet<&Class>) -> String {
    if classes.is_empty() {
        return "no class".into();
    }
    classes
        .iter()
        .map(|class| match class {
            Class::Pointer { signature } => signature.clone(),
            Class::Method { method } => method.clone(),
            Class::Drop { object } => format!("drop of {object}"),
            Class::Erased { place } => format!("erased in {place}"),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// The resolutions of `fact` over the image `view` (`sizes`: each
/// function's size by entry). `waker` holds the functions of the image's one
/// waker vtable ([`crate::wakers`]): the only targets the rule ("Static call
/// graph") admits for a site the classes resolve.
pub fn resolutions(
    view: &View,
    sizes: &BTreeMap<Address<Image>, Offset>,
    fact: &taken::Fact,
    waker: &BTreeSet<Address<Image>>,
) -> Resolutions {
    let mut resolutions = Resolutions::new();
    // Refusals of the image: missing facts, forging forms.
    for unit in fact.missing() {
        if let taken::Coverage::Missing { why } = &unit.coverage {
            resolutions.refuse_facts(
                Reason::FactsMissing,
                format!("{} ({}): {why}", unit.name, unit.file.display()),
            );
        }
    }
    for forged in &fact.refusals {
        resolutions.refuse_facts(
            Reason::Forged,
            format!(
                "{:?} in {} at {}: {}",
                forged.form, forged.instance, forged.span, forged.detail
            ),
        );
    }
    // What the driver could not read of a crate is not in its facts.
    for error in &fact.errors {
        resolutions.refuse_facts(Reason::FactsMissing, error.clone());
    }
    let index = Index::of(fact);
    // A callee nobody read: no crate has its body, no archive its code, and
    // the image no function of its name, whose code would be read there. A
    // constructor has none and calls nothing.
    let named: BTreeSet<&str> = view
        .functions
        .values()
        .flatten()
        .map(String::as_str)
        .collect();
    for callee in &fact.bodiless {
        if callee.kind != taken::BodilessKind::Constructor
            && !index.archive.contains_key(callee.symbol.as_str())
            && !named.contains(callee.symbol.as_str())
        {
            resolutions.refuse_facts(
                Reason::FactsMissing,
                format!(
                    "{} has no body in any crate, archive or the image",
                    callee.symbol
                ),
            );
        }
    }
    let instances: BTreeSet<&str> = fact
        .instances
        .iter()
        .map(|read| read.symbol.as_str())
        .collect();
    let mut by_name: BTreeMap<&str, Address<Image>> = BTreeMap::new();
    for (&entry, names) in &view.functions {
        for name in names {
            by_name.insert(name.as_str(), entry);
        }
    }
    // Rule 2 by function: a function of ours whose closure reaches a
    // refusing archive function.
    let mut closures: BTreeMap<Address<Image>, BTreeSet<&Class>> = BTreeMap::new();
    for (&entry, names) in &view.functions {
        // One body may have several names, each an instance of its own.
        let read = names
            .iter()
            .filter(|name| instances.contains(name.as_str()))
            .collect::<Vec<_>>();
        if !read.is_empty() {
            let mut classes = BTreeSet::new();
            let mut refused = None;
            for symbol in read {
                let (more, refusal) = index.closure(symbol);
                classes.extend(more);
                refused = refused.or(refusal);
            }
            if let Some((archive, why)) = refused {
                resolutions.refuse_function(
                    entry,
                    Reason::PrebuiltSite,
                    format!(
                        "{} reaches the archive's {archive}, which holds {why}",
                        label(Some(names), entry)
                    ),
                );
            }
            closures.insert(entry, classes);
        } else if let Some(read) = names
            .iter()
            .find_map(|name| index.archive.get(name.as_str()))
            && let Some(why) = refusal(read)
        {
            // An archive function the image holds, refused where reached.
            resolutions.refuse_function(
                entry,
                Reason::PrebuiltSite,
                format!("the archive's {}, which holds {why}", read.symbol),
            );
        }
    }
    let archive_functions: BTreeSet<Address<Image>> = view
        .functions
        .iter()
        .filter(|(_, names)| {
            names
                .iter()
                .any(|name| index.archive.contains_key(name.as_str()))
        })
        .map(|(&entry, _)| entry)
        .collect();
    // What the classes explain, by any name: the program's own targets and
    // the methods of the archives' vtables.
    let explained: BTreeSet<Address<Image>> = fact
        .targets
        .iter()
        .map(|target| target.symbol.as_str())
        .chain(
            fact.prebuilt
                .methods
                .iter()
                .map(|held| held.symbol.as_str()),
        )
        .filter_map(|symbol| by_name.get(symbol).copied())
        .collect();
    let held: BTreeSet<Address<Image>> = view.addresses.iter().map(|&(_, value)| value).collect();
    // A pointer an archive's code makes has no class here: where one of a
    // site's classes may be its own, no answer rests on the classes alone.
    let unclassed = view.addresses.iter().any(|&(at, value)| {
        !explained.contains(&value)
            && view
                .holder(at, sizes)
                .is_some_and(|holder| archive_functions.contains(&holder))
    });
    // Each site of a function of ours.
    for &(site, entry) in &view.sites {
        let Some(classes) = closures.get(&entry) else {
            // A site in a function without a body of ours: an archive
            // function's is refused with its function above; our assembly
            // and the ROM keep today's facts.
            continue;
        };
        let members_of = |class: &Class| -> BTreeSet<Address<Image>> {
            [&index.members, &index.methods]
                .into_iter()
                .filter_map(|members| members.get(class))
                .flatten()
                .filter_map(|symbol| by_name.get(symbol).copied())
                .filter(|entry| held.contains(entry))
                .collect()
        };
        let members: BTreeSet<Address<Image>> =
            classes.iter().flat_map(|class| members_of(class)).collect();
        // The classes that give the site a function outside the waker
        // vtable: a function pointer or a trait object, which the rule
        // admits at no site.
        let beyond: BTreeSet<&Class> = classes
            .iter()
            .copied()
            .filter(|class| !members_of(class).is_subset(waker))
            .collect();
        // A class of the function's calls that a pointer of the prebuilt
        // part may be of.
        let open: BTreeSet<&Class> = classes
            .iter()
            .copied()
            .filter(|class| {
                unclassed && !matches!(class, Class::Method { .. }) && members_of(class).is_empty()
            })
            .collect();
        if !open.is_empty() {
            resolutions.refuse_site(
                site,
                Reason::NoClassMember,
                format!(
                    "{}+{:#x}: classes {} have no member the image holds, and prebuilt code \
                     makes the address of a function of no known class",
                    label(view.functions.get(&entry), entry),
                    site.checked_sub(entry).map_or(0, |offset| offset.get()),
                    describe(&open)
                ),
            );
        } else if members.is_empty() && view.switches.contains(&site) {
            resolutions.stay_inside(site);
        } else if members.is_empty() {
            resolutions.refuse_site(
                site,
                Reason::NoClassMember,
                format!(
                    "{}+{:#x}: classes {}",
                    label(view.functions.get(&entry), entry),
                    site.checked_sub(entry).map_or(0, |offset| offset.get()),
                    describe(classes)
                ),
            );
        } else if !beyond.is_empty() {
            let functions = members
                .difference(waker)
                .map(|&function| label(view.functions.get(&function), function))
                .collect::<Vec<_>>()
                .join(", ");
            resolutions.refuse_site(
                site,
                Reason::ClassBeyondWaker,
                format!(
                    "{}+{:#x}: classes {} reach {functions}, no function of the waker vtable",
                    label(view.functions.get(&entry), entry),
                    site.checked_sub(entry).map_or(0, |offset| offset.get()),
                    describe(&beyond)
                ),
            );
        } else {
            resolutions.add(site, Fact::Classes, members);
        }
    }
    // The census.
    for &(at, value) in &view.addresses {
        let holder = view.holder(at, sizes);
        if explained.contains(&value)
            || view.declared.contains(&value)
            || view
                .declared_holders
                .iter()
                .any(|&(start, end)| start <= at && at < end)
            || holder.is_some_and(|holder| archive_functions.contains(&holder))
        {
            continue;
        }
        resolutions.refuse_held(
            at,
            Reason::Unexplained,
            format!(
                "{} at {value:#010x}, held at {at:#010x}{}",
                label(view.functions.get(&value), value),
                view.held_in(at, sizes)
            ),
        );
    }
    for &(at, value, entry) in &view.inside {
        resolutions.refuse_held(
            at,
            Reason::Unexplained,
            format!(
                "{value:#010x} inside {}, held at {at:#010x}{}",
                label(view.functions.get(&entry), entry),
                view.held_in(at, sizes)
            ),
        );
    }
    for at in &view.unread {
        resolutions.refuse_every_bound(
            Reason::Unexplained,
            format!("the relocation at {at:#010x} makes an address that cannot be read"),
        );
    }
    resolutions
}

#[cfg(test)]
mod tests;
