//! What an owner of a block's words is in the PAC: its type over the
//! words it reaches, the accessors its words' classes give, and the block
//! several owners divide.
//!
//! Who an owner is, a part of a chip's policy or a division of a unit, is
//! the caller's: it states the words and how they are held, and renders
//! what else the owner has between the pieces here.

use oer_portable_values_address_space::Offset;
use std::collections::{BTreeMap, BTreeSet};

use super::{
    bits,
    render::{Call, Mode, Template, TypePlan, clean, render_methods, render_split_triggers},
};
use crate::{
    Error, line,
    names::{self, push_doc},
};

/// The words one owner reaches, as byte offsets from its instance's base.
#[derive(Clone, Debug, Default)]
pub struct Reached {
    pub owned: BTreeSet<Offset>,
    pub observed: BTreeSet<Offset>,
    /// Words of write-trigger fields split by field: the owner's fields.
    pub triggers: BTreeMap<Offset, BTreeSet<String>>,
    /// Which of the owned and observed offsets are byte registers (8-bit
    /// registers of their own inside a word): listed apart, reached by
    /// byte accesses.
    pub bytes: BTreeSet<Offset>,
    /// Byte registers of a shared owner of the same instance the owner only
    /// reads: no division joins them, and the shared owner's block claims
    /// them.
    pub observed_shared: BTreeSet<Offset>,
}

impl Reached {
    /// The owned 32-bit words.
    fn owned_words(&self) -> BTreeSet<Offset> {
        self.owned.difference(&self.bytes).copied().collect()
    }
    /// The owned byte registers.
    fn owned_bytes(&self) -> BTreeSet<Offset> {
        self.owned.intersection(&self.bytes).copied().collect()
    }
    /// The observed 32-bit words.
    fn observed_words(&self) -> BTreeSet<Offset> {
        self.observed.difference(&self.bytes).copied().collect()
    }
    /// The observed byte registers.
    fn observed_bytes(&self) -> BTreeSet<Offset> {
        self.observed.intersection(&self.bytes).copied().collect()
    }

    /// The bits the owner writes of a split trigger word at `offset`.
    pub fn trigger_mask(&self, template: &Template<'_>, offset: Offset) -> u32 {
        self.triggers.get(&offset).map_or(0, |fields| {
            template
                .fields
                .iter()
                .filter(|field| fields.contains(&field.field.name))
                .fold(0, |mask, field| mask | field.mask())
        })
    }
}

/// How an owner holds its words.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Held {
    /// Alone, by `&mut`.
    Owned,
    /// Alone, by `&mut`, and lent by borrow to users of one context.
    Lent,
    /// Reads alone: the owner gave up their writes. A `copy` one is `Copy`.
    Read { copy: bool },
    /// By every execution context at once, through `&self`. With a hart's
    /// proof its stores are the caller's, each for that proof.
    /// A `copy` one is `Copy`: each of its holders has a value of its own.
    Shared { hart_proof: bool, copy: bool },
}

/// One owner of a block's words.
#[derive(Clone, Debug)]
pub struct Owner<'a> {
    /// What an error names.
    pub entity: String,
    /// Its type's name.
    pub name: &'a str,
    /// Whose words it holds: an instance or a type.
    pub of: &'a str,
    pub description: Option<&'a str>,
    pub sources: &'a [String],
    pub held: Held,
    /// Each hart reaches its own copy of the words: the owner is one type a hart, whose number is its first
    /// argument, so that what waits for one hart's takes no other's.
    pub hart_local: bool,
    pub words: &'a Reached,
    /// The type of the division it is a member of, if several owners divide
    /// one block.
    pub division: Option<String>,
    /// The place it stands at when none is named: its instance's. None for
    /// an owner of a type's words, whose instance the caller names.
    pub place: Option<String>,
    /// Words whose write the caller renders: they are only read here.
    pub acknowledged: BTreeSet<Offset>,
}

impl Owner<'_> {
    fn copy(&self) -> bool {
        matches!(
            self.held,
            Held::Read { copy: true } | Held::Shared { copy: true, .. }
        )
    }

    fn hart_proof(&self) -> bool {
        matches!(
            self.held,
            Held::Shared {
                hart_proof: true,
                ..
            }
        )
    }

    /// Whether every execution context reaches it at once, through `&self`.
    pub fn shared(&self) -> bool {
        matches!(self.held, Held::Shared { .. })
    }

    fn mode(&self) -> Mode {
        match self.held {
            Held::Owned | Held::Lent => Mode::Owned,
            Held::Read { .. } => Mode::Read,
            Held::Shared { .. } => Mode::Shared,
        }
    }

    /// The owner's own words as its block lists them: held words and, for
    /// an owner alone on its block, the split trigger words it is the only
    /// one to hold fields of.
    fn listed(&self) -> BTreeSet<Offset> {
        let mut words = self.words.owned.clone();
        if self.division.is_none() {
            words.extend(self.words.triggers.keys());
        }
        words
    }

    /// The generics of its type's methods and their use, a hart's before
    /// the place.
    pub fn hart(&self) -> (&'static str, &'static str) {
        if self.hart_local {
            ("const H: u8, ", "H, ")
        } else {
            ("", "")
        }
    }
}

/// The words of an instance or a type that several owners divide.
#[derive(Clone, Debug)]
pub struct Division<'a> {
    /// Its type's name.
    pub name: String,
    /// The stem of its functions: `<stem>_divide`, `<stem>_join` and `<stem>_host`.
    pub stem: String,
    /// Whose words: an instance or a type.
    pub of: &'a str,
    /// The place of its claim, as [`Owner::place`].
    pub place: Option<String>,
    pub members: Vec<Owner<'a>>,
}

impl Division<'_> {
    /// Every word of a member, held or split by field.
    fn words(&self) -> BTreeSet<Offset> {
        let mut words = BTreeSet::new();
        for owner in &self.members {
            words.extend(&owner.words.owned);
            words.extend(owner.words.triggers.keys());
        }
        words
    }

    /// The byte registers of the divided block.
    fn bytes(&self) -> BTreeSet<Offset> {
        self.members
            .iter()
            .flat_map(|owner| owner.words.owned_bytes())
            .collect()
    }

    /// The bytes of a shared owner the members observe.
    fn observed_shared(&self) -> BTreeSet<Offset> {
        self.members
            .iter()
            .flat_map(|owner| owner.words.observed_shared.iter().copied())
            .collect()
    }
}

fn list(words: impl IntoIterator<Item = Offset>) -> String {
    words
        .into_iter()
        .map(|word| format!("0x{word:x}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A byte-register list constant, or nothing for none.
fn byte_list(name: &str, bytes: &BTreeSet<Offset>) -> String {
    if bytes.is_empty() {
        String::new()
    } else {
        format!(
            "const {name}: &'static [usize] = &[{}];\n",
            list(bytes.iter().copied())
        )
    }
}

/// The owner's type over its words, and the words' lists.
///
/// # Errors
///
/// It reaches a word of no register, or one no owner reaches yet.
pub fn render_owner(
    output: &mut String,
    plan: &TypePlan<'_>,
    owner: &Owner<'_>,
) -> Result<(), Error> {
    let name = owner.name;
    let entity = owner.entity.as_str();
    let default = owner
        .place
        .as_ref()
        .map_or_else(String::new, |place| format!(" = {place}"));
    let words = format!("{name}Words");
    let copy = owner.copy();
    let registers = owner.division.as_ref().unwrap_or(&words);
    let copies = copy && owner.shared();
    let inner = match (&owner.division, copy) {
        (Some(_), true) => {
            return Err(Error::new(
                entity,
                "a copied part of a divided block is never given back, so the block is never joined again; a part that only observes is held as the others are",
            ));
        }
        _ if copies => format!("oer_portable_machine_mmio::Copies<P, {words}>"),
        (None, true) => format!("oer_portable_machine_mmio::Reader<P, {registers}, {words}>"),
        (None, false) => format!("oer_portable_machine_mmio::Block<P, {words}>"),
        (Some(_), false) => format!("oer_portable_machine_mmio::Part<P, {registers}, {words}>"),
    };
    // Every word the part reaches is a 32-bit word its block lists.
    for offset in owner
        .listed()
        .iter()
        .chain(&owner.words.observed)
        .chain(&owner.words.observed_shared)
        .chain(owner.words.triggers.keys())
    {
        let Some((template, element)) = plan.element(*offset) else {
            return Err(Error::new(
                entity,
                format!("no register lies at 0x{offset:x}"),
            ));
        };
        // A byte register is reached by its own byte accesses; a 16-bit
        // register by none yet: nothing uses one.
        if template.narrow()
            && (bits(template.width) != 8 || owner.words.triggers.contains_key(offset))
        {
            return Err(Error::new(
                entity,
                format!(
                    "it reaches the {}-bit word {}; an owner reaches 32-bit words and whole byte registers",
                    bits(template.width),
                    element.name
                ),
            ));
        }
    }
    line(
        output,
        format_args!("/// The `{}` part of `{}`.", name, owner.of),
    );
    if let Some(description) = owner.description {
        output.push_str("///\n");
        push_doc(output, &clean(description), "");
    }
    if !owner.sources.is_empty() {
        line(
            output,
            format_args!("///\n/// SOURCE: {}.", owner.sources.join(", ")),
        );
    }
    let must_use = if copy {
        ""
    } else {
        "#[must_use = \"dropping a register owner permanently loses its register authority\"]\n"
    };
    let (hart, hart_use) = owner.hart();
    line(
        output,
        format_args!(
            "{must_use}pub struct {name}<{hart}P: oer_portable_machine_mmio::Placement{default}>({inner});\n"
        ),
    );
    // A reader orders nothing: it asks no write to be seen.
    if !copy || copies {
        line(
            output,
            format_args!(
                "impl<{hart}P: oer_portable_machine_mmio::Placement> {name}<{hart_use}P> {{\n\
                 /// Order the accesses before this call against those after it.\n\
                 #[inline(always)]\npub fn order(&self, fence: oer_portable_machine_mmio::Fence) {{\nself.0.order(fence);\n}}\n}}\n"
            ),
        );
    }
    line(
        output,
        format_args!(
            "impl<{hart}P: oer_portable_machine_mmio::Placement> oer_portable_machine_mmio::RegisterOwner for {name}<{hart_use}P> {{\n\
             type Place = P;\n\
             type At<Q: oer_portable_machine_mmio::Placement> = {name}<{hart_use}Q>;\n\n\
             #[inline(always)]\n\
             fn lent<'c>(&'c mut self) -> {name}<{hart_use}oer_portable_machine_mmio::On<'c, P>> {{\n{name}(self.0.lent())\n}}\n}}\n"
        ),
    );
    if copy {
        line(
            output,
            format_args!(
                "impl<{hart}P: oer_portable_machine_mmio::Placement> Clone for {name}<{hart_use}P> {{\nfn clone(&self) -> Self {{\n*self\n}}\n}}\n\n\
             impl<{hart}P: oer_portable_machine_mmio::Placement> Copy for {name}<{hart_use}P> {{}}\n"
            ),
        );
    }
    // The word lists and the policy marker that derives their sharing.
    let sharing = match owner.held {
        Held::Shared { .. } => "Shared",
        Held::Lent => "Lent",
        Held::Owned | Held::Read { .. } => "Owned",
    };
    let listed = owner.listed();
    match &owner.division {
        None => {
            line(
                output,
                format_args!(
                    "/// The words [`{name}`] holds, as byte offsets from its instance's base.\n\
                 pub struct {words};\n\n\
                 impl oer_portable_machine_mmio::Registers for {words} {{\ntype Sharing = oer_portable_machine_mmio::sharing::{sharing};\nconst WORDS: &'static [usize] = &[{}];\n{bytes}{shared_bytes}}}\n\n\
                 impl oer_portable_machine_mmio::Words for {words} {{\nconst OWNED: &'static [usize] = &[{}];\nconst OBSERVED: &'static [usize] = &[];\n{owned_bytes}{shared_bytes}}}\n",
                    list(listed.difference(&owner.words.bytes).copied()),
                    list(listed.difference(&owner.words.bytes).copied()),
                    bytes = byte_list("BYTES", &owner.words.owned_bytes()),
                    owned_bytes = byte_list("OWNED_BYTES", &owner.words.owned_bytes()),
                    shared_bytes = byte_list("OBSERVED_SHARED_BYTES", &owner.words.observed_shared)
                ),
            );
            if owner.mode() == Mode::Shared {
                line(
                    output,
                    format_args!(
                        "// SOURCE: {}. The shared part's words are side-effect-free reads,\n\
                     // write-trigger strobes, clears by ones and one-field words stored whole.\n\
                     // The sharing marker grants SharedRegisters and derives Sync.\n",
                        owner.sources.join(", ")
                    ),
                );
            }
            if let Some(place) = &owner.place {
                line(
                    output,
                    format_args!(
                        "/// The part's device registers, as the PAC root claims them.\n\
                 pub type {name}Claim = oer_portable_machine_mmio::Block<{place}, {words}>;\n"
                    ),
                );
            }
            let (wrap, wrap_host) = if copies {
                (
                    "Self(block.into_copies())".to_owned(),
                    "oer_portable_machine_mmio::Block::host(words).map(|block| Self(block.into_copies()))",
                )
            } else if copy {
                (
                    "Self(block.into_reader())".to_owned(),
                    "oer_portable_machine_mmio::Block::host(words).map(|block| Self(block.into_reader()))",
                )
            } else {
                (
                    "Self(block)".to_owned(),
                    "oer_portable_machine_mmio::Block::host(words).map(Self)",
                )
            };
            line(
                output,
                format_args!(
                    "impl<{hart}P: oer_portable_machine_mmio::Placement> {name}<{hart_use}P> {{\n\
                 /// The owner of the part's words: the PAC root's claim of its device\n\
                 /// registers, or a block over a test's memory.\n\
                 #[inline]\npub fn new(block: oer_portable_machine_mmio::Block<P, {words}>) -> Self {{\n{wrap}\n}}\n}}\n\n\
                 impl<'a, {hart}> {name}<{hart_use}oer_portable_machine_mmio::Host<'a>> {{\n\
                 /// The part over host memory, for tests of its accessors.\n\
                 pub fn host(words: &'a mut [u32]) -> Result<Self, oer_portable_machine_mmio::HostTooSmall> {{\n{wrap_host}\n}}\n}}\n"
                ),
            );
        }
        Some(_) => {
            let triggers = owner
                .words
                .triggers
                .keys()
                .map(|offset| {
                    let mask = plan.element(*offset).map_or(0, |(template, _)| {
                        owner.words.trigger_mask(template, *offset)
                    });
                    format!("(0x{offset:x}, 0x{mask:08x})")
                })
                .collect::<Vec<_>>();
            let triggers = if triggers.is_empty() {
                String::new()
            } else {
                format!(
                    "const TRIGGERS: &'static [(usize, u32)] = &[{}];\n",
                    triggers.join(", ")
                )
            };
            line(
                output,
                format_args!(
                    "/// The words [`{name}`] holds, observes and shares by field.\n\
                 pub struct {words};\n\n\
                 impl oer_portable_machine_mmio::Words for {words} {{\n\
                 const OWNED: &'static [usize] = &[{}];\n\
                 const OBSERVED: &'static [usize] = &[{}];\n{triggers}{owned_bytes}{observed_bytes}{shared_bytes}}}\n",
                    list(owner.words.owned_words().into_iter()),
                    list(owner.words.observed_words().into_iter()),
                    owned_bytes = byte_list("OWNED_BYTES", &owner.words.owned_bytes()),
                    observed_bytes = byte_list("OBSERVED_BYTES", &owner.words.observed_bytes()),
                    shared_bytes = byte_list("OBSERVED_SHARED_BYTES", &owner.words.observed_shared)
                ),
            );
        }
    }
    Ok(())
}

/// The accessors the classes of the owner's words give it, one method each,
/// in `body`: none for an owner whose stores take a hart's proof.
///
/// # Errors
///
/// A class whose accessor the word's other lanes forbid.
pub fn render_accessors(
    body: &mut String,
    plan: &TypePlan<'_>,
    owner: &Owner<'_>,
) -> Result<(), Error> {
    if owner.hart_proof() {
        return Ok(());
    }
    // The accessors.
    let mode = owner.mode();
    let acknowledged = &owner.acknowledged;
    for template in &plan.templates {
        let offsets = template
            .elements
            .iter()
            .map(|element| element.offset)
            .collect::<BTreeSet<_>>();
        for (reached, mode) in [
            (&owner.words.owned, mode),
            (&owner.words.observed, Mode::Read),
            (&owner.words.observed_shared, Mode::Read),
        ] {
            let held = offsets
                .iter()
                .filter(|offset| reached.contains(offset))
                .collect::<Vec<_>>();
            if held.is_empty() {
                continue;
            }
            let whole = held.len() == offsets.len()
                && !held.iter().any(|offset| acknowledged.contains(*offset));
            match (template.array, whole, template.templated()) {
                (Some((offset, stride, count)), true, _) => render_methods(
                    body,
                    template,
                    &template.stem,
                    Call::Indexed {
                        offset,
                        stride,
                        count,
                    },
                    mode,
                )?,
                (_, true, false) => {
                    if let Some(offset) = held.first() {
                        render_methods(
                            body,
                            template,
                            &template.stem,
                            Call::Fixed(**offset),
                            mode,
                        )?;
                    }
                }
                _ => {
                    for element in template
                        .elements
                        .iter()
                        .filter(|element| reached.contains(&element.offset))
                    {
                        render_methods(
                            body,
                            template,
                            &element.stem,
                            Call::Fixed(element.offset),
                            if acknowledged.contains(&element.offset) {
                                Mode::Read
                            } else {
                                mode
                            },
                        )?;
                    }
                }
            }
        }
        for element in &template.elements {
            if let Some(fields) = owner.words.triggers.get(&element.offset)
                && !acknowledged.contains(&element.offset)
            {
                let stem = if template.templated() {
                    &element.stem
                } else {
                    &template.stem
                };
                if mode == Mode::Owned {
                    render_split_triggers(
                        body,
                        template,
                        stem,
                        element.offset,
                        fields,
                        owner.division.is_some(),
                    );
                }
            }
        }
    }
    Ok(())
}

/// The owner's methods: `body` as its type's block, nothing when it has
/// none.
pub fn render_impl(output: &mut String, owner: &Owner<'_>, body: &str) {
    let (hart, hart_use) = owner.hart();
    let name = owner.name;
    if !body.is_empty() {
        line(
            output,
            format_args!(
                "impl<{hart}P: oer_portable_machine_mmio::Placement> {name}<{hart_use}P> {{\n{body}}}\n"
            ),
        );
    }
}

/// The divided block: its words, its division into its members and the
/// members over a test's memory.
pub fn render_division(output: &mut String, division: &Division<'_>) {
    let division_bytes = division.bytes();
    let bytes = format!(
        "{}{}",
        byte_list("BYTES", &division_bytes),
        byte_list("OBSERVED_SHARED_BYTES", &division.observed_shared())
    );
    let name = &division.name;
    let snake = &division.stem;
    let members = &division.members;
    let claim = division.place.as_ref().map_or_else(String::new, |place| {
        format!(
            "/// The divided words' device registers, as the PAC root claims them.\n\
             pub type {name}Claim = oer_portable_machine_mmio::Block<{place}, {name}>;\n\n"
        )
    });
    // One block is one hart's: each of its members says the same hart.
    let (hart, hart_use) = members.first().map_or(("", ""), Owner::hart);
    let parts = members
        .iter()
        .map(|owner| format!("{}<{hart_use}P>", owner.name))
        .collect::<Vec<_>>()
        .join(", ");
    let words = members
        .iter()
        .map(|owner| format!("{}Words", owner.name))
        .collect::<Vec<_>>()
        .join(", ");
    let bindings = members
        .iter()
        .map(|owner| names::camel_snake(owner.name))
        .collect::<Vec<_>>();
    let wrapped = members
        .iter()
        .zip(&bindings)
        .map(|(owner, binding)| format!("{}({binding})", owner.name))
        .collect::<Vec<_>>()
        .join(", ");
    let bindings = bindings.join(", ");
    line(
        output,
        format_args!(
            "/// The words of `{}` its parts {} hold, which one block divides:\n\
         /// the parts observe or split each other's words.\n\
         pub struct {name};\n\n\
         impl oer_portable_machine_mmio::Registers for {name} {{\ntype Sharing = oer_portable_machine_mmio::sharing::Owned;\nconst WORDS: &'static [usize] = &[{}];\n{bytes}}}\n\n\
         impl oer_portable_machine_mmio::Divided for {name} {{\ntype Division = ({words},);\n}}\n\n\
         {claim}\
         /// Divide the block into its parts.\n\
         #[inline]\npub fn {snake}_divide<{hart}P: oer_portable_machine_mmio::Placement>(block: oer_portable_machine_mmio::Block<P, {name}>) -> ({parts},) {{\n\
         let ({bindings},) = block.divide();\n\
         ({wrapped},)\n}}\n\n\
         /// Join the block again from every part of it: the reverse of [`{snake}_divide`].\n\
         #[inline]\npub fn {snake}_join<{hart}P: oer_portable_machine_mmio::Placement>(({wrapped},): ({parts},)) -> oer_portable_machine_mmio::Block<P, {name}> {{\n\
         oer_portable_machine_mmio::Block::join(({bindings},))\n}}\n\n\
         /// The parts over host memory: one owner per part.\n\
         pub type {name}HostParts<'w, {hart}> = ({},);\n\n\
         /// The parts over host memory, for tests of their accessors.\n\
         pub fn {snake}_host<{hart}>(words: &mut [u32]) -> Result<{name}HostParts<'_, {hart_use}>, oer_portable_machine_mmio::HostTooSmall> {{\n\
         oer_portable_machine_mmio::Block::host(words).map({snake}_divide)\n}}\n",
            division.of,
            members
                .iter()
                .map(|owner| format!("[`{}`]", owner.name))
                .collect::<Vec<_>>()
                .join(", "),
            list(
                division
                    .words()
                    .into_iter()
                    .filter(|offset| !division_bytes.contains(offset))
            ),
            members
                .iter()
                .map(|owner| format!(
                    "{}<{hart_use}oer_portable_machine_mmio::Host<'w>>",
                    owner.name
                ))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    );
}
