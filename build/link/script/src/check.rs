//! The checks of a script and of a link's scripts together.

use alloc::{boxed::Box, string::String, vec::Vec};
use core::fmt;

use crate::{
    Contents, Entry, Expr, Insert, Item, Output, Place, Range, Region, Script, Source, Statement,
};

/// A refusal of a script or a link.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Error(Box<Refusal>);

impl Error {
    /// What was refused.
    pub fn refusal(&self) -> &Refusal {
        &self.0
    }
}

impl From<Refusal> for Error {
    fn from(refusal: Refusal) -> Self {
        Self(Box::new(refusal))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// What a check refuses, naming the facts it compares.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Refusal {
    /// A source's fact or file would end its comment or span lines.
    Source(Source),
    /// A region with no bytes, or one past the address space.
    Bounds(String, Source),
    /// A name defined twice: what it names, the two rows.
    Duplicate {
        name: String,
        first: Source,
        second: Source,
    },
    /// An input section pattern two rows place: the pattern, the two
    /// sections.
    Placed {
        pattern: String,
        first: String,
        second: String,
    },
    /// A region a row names that no script of the link defines.
    UnknownRegion { region: String, by: Source },
    /// An output section a row names that no script of the link defines.
    UnknownSection { section: String, by: Source },
    /// A section's requirement its region does not meet: the section, the
    /// requirement's row, the region, its row and what is missing.
    Unmet {
        section: String,
        requirement: Source,
        region: String,
        attributes: Source,
        missing: String,
    },
    /// A section's place or load that its order does not allow.
    Order {
        section: String,
        reason: &'static str,
        source: Source,
    },
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let row = |source: &Source| alloc::format!("{} ({})", source.fact, source.file);
        match self {
            Self::Source(source) => write!(
                f,
                "a row's source `{}` in `{}` holds a comment's end or a line break",
                source.fact, source.file
            ),
            Self::Bounds(region, source) => write!(
                f,
                "region {region} is empty or ends past the address space: {}",
                row(source)
            ),
            Self::Duplicate {
                name,
                first,
                second,
            } => write!(
                f,
                "{name} is defined twice: {} and {}",
                row(first),
                row(second)
            ),
            Self::Placed {
                pattern,
                first,
                second,
            } => write!(
                f,
                "input sections `{pattern}` are placed in {first} and in {second}"
            ),
            Self::UnknownRegion { region, by } => {
                write!(f, "region {region} is not defined: named by {}", row(by))
            }
            Self::UnknownSection { section, by } => {
                write!(
                    f,
                    "output section {section} is not defined: named by {}",
                    row(by)
                )
            }
            Self::Unmet {
                section,
                requirement,
                region,
                attributes,
                missing,
            } => write!(
                f,
                "{section} requires {missing} ({}), which region {region} does not give ({})",
                row(requirement),
                row(attributes)
            ),
            Self::Order {
                section,
                reason,
                source,
            } => write!(f, "{section}: {reason}: {}", row(source)),
        }
    }
}

type Result<T> = core::result::Result<T, Error>;

fn refused<T>(refusal: Refusal) -> Result<T> {
    Err(refusal.into())
}

fn source(source: &Source) -> Result<()> {
    let bad = |text: &str| text.contains("*/") || text.contains('\n');
    if bad(&source.fact) || bad(&source.file) {
        return refused(Refusal::Source(source.clone()));
    }
    Ok(())
}

/// One script's own checks: its sources, its regions' bounds, its names
/// defined once, every input pattern placed once and every section's place
/// and load allowed by its order.
pub(crate) fn local(script: &Script) -> Result<()> {
    let mut names: Vec<(&str, &Source)> = Vec::new();
    let mut patterns: Vec<(String, &str)> = Vec::new();
    // The latest output of the script's own order: its region and whether
    // it opens or continues a copied range.
    let mut previous: Option<(&str, Option<Range>)> = None;
    for item in &script.items {
        match item {
            Item::Directive(_, row) => source(row)?,
            Item::Symbol(symbol) => source(&symbol.source)?,
            Item::Assert(assert) => source(&assert.source)?,
            Item::Memory(regions) => {
                for region in regions {
                    bounds(region)?;
                    define(&mut names, &region.name, &region.source)?;
                }
            }
            Item::Sections(block) => {
                for entry in &block.entries {
                    match entry {
                        Entry::Output(output) => {
                            output_sources(output)?;
                            define(&mut names, &output.name, &output.source)?;
                            for statement in &output.body {
                                match statement {
                                    Statement::Inputs(inputs) => {
                                        for pattern in inputs {
                                            place(&mut patterns, pattern, &output.name)?;
                                        }
                                    }
                                    Statement::Selected { file, section } => place(
                                        &mut patterns,
                                        &alloc::format!("\"{file}\"(\"{section}\")"),
                                        &output.name,
                                    )?,
                                    _ => {}
                                }
                            }
                            match &block.insert {
                                None => {
                                    order(output, previous)?;
                                    previous = Some((&output.region, output.contents.range()));
                                }
                                Some(_) => inserted(output)?,
                            }
                        }
                        Entry::Info {
                            name, source: row, ..
                        }
                        | Entry::Unallocated { name, source: row } => {
                            source(row)?;
                            define(&mut names, name, row)?;
                            place(&mut patterns, name, name)?;
                        }
                        Entry::Discard {
                            inputs,
                            source: row,
                        } => {
                            source(row)?;
                            for pattern in inputs {
                                place(&mut patterns, pattern, "/DISCARD/")?;
                            }
                        }
                        Entry::Symbol(symbol) => source(&symbol.source)?,
                    }
                }
            }
        }
    }
    Ok(())
}

fn define<'a>(names: &mut Vec<(&'a str, &'a Source)>, name: &'a str, by: &'a Source) -> Result<()> {
    if let Some((_, first)) = names.iter().find(|(known, _)| *known == name) {
        return refused(Refusal::Duplicate {
            name: name.into(),
            first: (*first).clone(),
            second: by.clone(),
        });
    }
    names.push((name, by));
    Ok(())
}

fn place<'a>(patterns: &mut Vec<(String, &'a str)>, pattern: &str, section: &'a str) -> Result<()> {
    if let Some((_, first)) = patterns.iter().find(|(known, _)| known == pattern) {
        return refused(Refusal::Placed {
            pattern: pattern.into(),
            first: (*first).into(),
            second: section.into(),
        });
    }
    patterns.push((pattern.into(), section));
    Ok(())
}

fn bounds(region: &Region) -> Result<()> {
    source(&region.source)?;
    if region.length == 0 || region.origin.checked_add(region.length).is_none() {
        return refused(Refusal::Bounds(region.name.clone(), region.source.clone()));
    }
    Ok(())
}

fn output_sources(output: &Output) -> Result<()> {
    source(&output.source)?;
    source(&output.requirement.source)?;
    for statement in &output.body {
        match statement {
            Statement::Inputs(_) | Statement::Selected { .. } => {}
            Statement::Symbol(symbol) => source(&symbol.source)?,
            Statement::Align(_, row)
            | Statement::Dot(_, row)
            | Statement::Include(_, row)
            | Statement::Word(_, row)
            | Statement::Byte(_, row) => source(row)?,
        }
    }
    Ok(())
}

fn refuse(output: &Output, reason: &'static str) -> Result<()> {
    refused(Refusal::Order {
        section: output.name.clone(),
        reason,
        source: output.source.clone(),
    })
}

/// A section of the script's own order, after `previous`.
fn order(output: &Output, previous: Option<(&str, Option<Range>)>) -> Result<()> {
    if !matches!(output.place, Place::Follows) && !output.align.is_empty() {
        return refuse(
            output,
            "a section at a fixed address takes no alignment: the address is the fact",
        );
    }
    match &output.contents {
        Contents::Continues(range) => {
            if !matches!(output.place, Place::Follows) {
                return refuse(
                    output,
                    "a copied range's later member follows the member before it",
                );
            }
            if previous != Some((output.region.as_str(), Some(*range))) {
                return refuse(
                    output,
                    "a copied range's later member follows a member of the range in its region",
                );
            }
        }
        Contents::Copied { into, .. } if *into == output.region => {
            return refuse(
                output,
                "a section copied into its own region is a section loaded in place",
            );
        }
        Contents::Copied { .. } | Contents::InPlace | Contents::Zeroed => {}
    }
    Ok(())
}

/// A section of a block the linker inserts into another script's order.
fn inserted(output: &Output) -> Result<()> {
    if !matches!(output.contents, Contents::Continues(_)) || !matches!(output.place, Place::Follows)
    {
        return refuse(
            output,
            "an inserted section is a later member of the copied range it is inserted in",
        );
    }
    Ok(())
}

/// Every output section of the link, with its script's own order: the
/// sections of each script's blocks of its own order, in order, then the
/// inserted ones.
struct Link<'a> {
    regions: Vec<&'a Region>,
    /// Each script's own order, its outputs in order.
    orders: Vec<Vec<&'a Output>>,
    inserted: Vec<(&'a Insert, &'a Output)>,
    others: Vec<(&'a str, &'a Source)>,
}

impl<'a> Link<'a> {
    fn of(scripts: &[&'a Script]) -> Self {
        let mut link = Self {
            regions: Vec::new(),
            orders: Vec::new(),
            inserted: Vec::new(),
            others: Vec::new(),
        };
        for script in scripts {
            let mut order = Vec::new();
            for item in &script.items {
                match item {
                    Item::Memory(regions) => link.regions.extend(regions),
                    Item::Sections(block) => {
                        for entry in &block.entries {
                            match (entry, &block.insert) {
                                (Entry::Output(output), None) => order.push(output.as_ref()),
                                (Entry::Output(output), Some(insert)) => {
                                    link.inserted.push((insert, output.as_ref()));
                                }
                                (
                                    Entry::Info { name, source, .. }
                                    | Entry::Unallocated { name, source },
                                    _,
                                ) => link.others.push((name, source)),
                                (Entry::Discard { .. } | Entry::Symbol(_), _) => {}
                            }
                        }
                    }
                    Item::Directive(..) | Item::Symbol(_) | Item::Assert(_) => {}
                }
            }
            link.orders.push(order);
        }
        link
    }

    fn outputs(&self) -> impl Iterator<Item = &'a Output> + '_ {
        self.orders
            .iter()
            .flatten()
            .copied()
            .chain(self.inserted.iter().map(|(_, output)| *output))
    }

    fn region(&self, name: &str, by: &Source) -> Result<&'a Region> {
        self.regions
            .iter()
            .copied()
            .find(|region| region.name == name)
            .ok_or_else(|| {
                Refusal::UnknownRegion {
                    region: name.into(),
                    by: by.clone(),
                }
                .into()
            })
    }

    fn section(&self, name: &str, by: &Source) -> Result<()> {
        if self.outputs().any(|output| output.name == name)
            || self.others.iter().any(|(other, _)| *other == name)
        {
            return Ok(());
        }
        refused(Refusal::UnknownSection {
            section: name.into(),
            by: by.clone(),
        })
    }

    fn expr(&self, expr: &Expr, by: &Source) -> Result<()> {
        let mut sections = Vec::new();
        expr.sections(&mut sections);
        for section in sections {
            self.section(section, by)?;
        }
        let mut regions = Vec::new();
        expr.regions(&mut regions);
        for region in regions {
            self.region(region, by)?;
        }
        Ok(())
    }

    /// The anchor `name` in its script's own order: the sections before
    /// and after it.
    fn anchor(&self, name: &str) -> Option<(Option<&'a Output>, &'a Output, Option<&'a Output>)> {
        self.orders.iter().find_map(|order| {
            let at = order.iter().position(|output| output.name == name)?;
            let before = at
                .checked_sub(1)
                .and_then(|before| order.get(before))
                .copied();
            let after = at
                .checked_add(1)
                .and_then(|after| order.get(after))
                .copied();
            Some((before, *order.get(at)?, after))
        })
    }
}

/// The checks of a link's scripts together, each also checked alone: every
/// name defined once, every region and section a row names defined, every
/// section's region meeting its requirement, and every inserted block
/// inside a copied range of its anchor's script.
pub fn check(scripts: &[&Script]) -> Result<()> {
    for script in scripts {
        local(script)?;
    }
    let link = Link::of(scripts);
    let mut names: Vec<(&str, &Source)> = Vec::new();
    for (name, by) in link
        .regions
        .iter()
        .map(|region| (region.name.as_str(), &region.source))
        .chain(
            link.outputs()
                .map(|output| (output.name.as_str(), &output.source)),
        )
        .chain(link.others.iter().copied())
    {
        define(&mut names, name, by)?;
    }
    for output in link.outputs() {
        let region = link.region(&output.region, &output.source)?;
        meets(output, region)?;
        if let Contents::Copied { into, step } = &output.contents {
            link.region(into, &output.source)?;
            link.expr(step, &output.source)?;
        }
        if let Place::At(address) = &output.place {
            link.expr(address, &output.source)?;
        }
        for align in &output.align {
            link.expr(align, &output.source)?;
        }
        for statement in &output.body {
            match statement {
                Statement::Inputs(_) | Statement::Selected { .. } | Statement::Include(..) => {}
                Statement::Symbol(symbol) => link.expr(&symbol.value, &symbol.source)?,
                Statement::Align(expr, by)
                | Statement::Dot(expr, by)
                | Statement::Word(expr, by)
                | Statement::Byte(expr, by) => link.expr(expr, by)?,
            }
        }
    }
    for script in scripts {
        for item in &script.items {
            match item {
                Item::Symbol(symbol) => link.expr(&symbol.value, &symbol.source)?,
                Item::Assert(assert) => link.expr(&assert.condition, &assert.source)?,
                Item::Sections(block) => {
                    for entry in &block.entries {
                        if let Entry::Symbol(symbol) = entry {
                            link.expr(&symbol.value, &symbol.source)?;
                        }
                    }
                }
                Item::Directive(..) | Item::Memory(_) => {}
            }
        }
    }
    for (insert, output) in &link.inserted {
        anchored(&link, insert, output)?;
    }
    Ok(())
}

/// Whether `region` meets `output`'s requirement.
fn meets(output: &Output, region: &Region) -> Result<()> {
    let need = &output.requirement;
    let missing = if region.access.grants(need.access) {
        need.present
            .iter()
            .find(|property| !region.properties.contains(property))
            .map(|property| alloc::format!("`{property}`"))
            .or_else(|| {
                need.absent
                    .iter()
                    .find(|property| region.properties.contains(property))
                    .map(|property| alloc::format!("no `{property}`"))
            })
    } else {
        Some(alloc::format!("{} access", need.access.letters()))
    };
    match missing {
        None => Ok(()),
        Some(missing) => refused(Refusal::Unmet {
            section: output.name.clone(),
            requirement: need.source.clone(),
            region: region.name.clone(),
            attributes: region.source.clone(),
            missing,
        }),
    }
}

/// Whether an inserted `output` lies inside a copied range of its anchor's
/// script, in the range's region: after an opening or later member that a
/// later member of that script's order closes, or before a later member.
fn anchored(link: &Link<'_>, insert: &Insert, output: &Output) -> Result<()> {
    let ranged = |section: Option<&Output>| {
        section.is_some_and(|section| {
            section.region == output.region && section.contents.range() == output.contents.range()
        })
    };
    let closes = |section: Option<&Output>| {
        section.is_some_and(|section| {
            section.region == output.region
                && matches!(section.contents, Contents::Continues(_))
                && section.contents.range() == output.contents.range()
        })
    };
    let (name, inside) = match insert {
        Insert::After(name) => (
            name,
            link.anchor(name)
                .map(|(_, anchor, after)| ranged(Some(anchor)) && closes(after)),
        ),
        Insert::Before(name) => (
            name,
            link.anchor(name)
                .map(|(before, anchor, _)| closes(Some(anchor)) && ranged(before)),
        ),
    };
    match inside {
        None => refused(Refusal::UnknownSection {
            section: name.clone(),
            by: output.source.clone(),
        }),
        Some(true) => Ok(()),
        Some(false) => refuse(
            output,
            "an inserted block lies between an opening and a closing member of a copied range in its region",
        ),
    }
}
