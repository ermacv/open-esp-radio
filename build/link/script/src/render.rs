//! A script's text.

use alloc::{string::String, vec::Vec};

use crate::{
    Contents, Directive, Entry, Expr, Insert, Item, Kind, Output, Place, Range, Region, Script,
    Sections, Source, Statement, check,
};

/// The latest thing a script put in each region, as the expression of its
/// end, and the latest output of the script's own order.
#[derive(Default)]
struct Cursor {
    ends: Vec<(String, Expr)>,
    /// The latest output: its region and whether it carries a load offset
    /// (a copied range's member), which the linker gives the next section
    /// of the same region that names no load address.
    previous: Option<(String, bool)>,
    /// The load region of the copied range the latest output is a member
    /// of.
    range: Option<String>,
}

impl Cursor {
    fn end(&self, region: &str) -> Expr {
        self.ends
            .iter()
            .rev()
            .find(|(name, _)| name == region)
            .map_or_else(|| Expr::origin(region), |(_, end)| end.clone())
    }

    fn put(&mut self, region: &str, end: Expr) {
        self.ends.retain(|(name, _)| name != region);
        self.ends.push((region.into(), end));
    }
}

struct Writer {
    text: String,
}

impl Writer {
    fn line(&mut self, indent: usize, line: &str) {
        for _ in 0..indent {
            self.text.push_str("  ");
        }
        self.text.push_str(line);
        self.text.push('\n');
    }

    fn comment(&mut self, indent: usize, source: &Source) {
        self.line(
            indent,
            &alloc::format!("/* {} ({}) */", source.fact, source.file),
        );
    }

    /// `source`'s comment, unless it is the one written last at this level.
    fn note<'a>(&mut self, indent: usize, source: &'a Source, last: &mut Option<&'a Source>) {
        if *last != Some(source) {
            self.comment(indent, source);
            *last = Some(source);
        }
    }
}

/// The text of `script`, after its own checks. A link's checks across its
/// scripts are [`check`](crate::check)'s.
pub fn render(script: &Script) -> Result<String, check::Error> {
    check::local(script)?;
    let mut out = Writer {
        text: String::new(),
    };
    out.line(0, &alloc::format!("/* {} */", script.header));
    let mut cursor = Cursor::default();
    for item in &script.items {
        match item {
            Item::Directive(directive, source) => {
                out.comment(0, source);
                out.line(
                    0,
                    &match directive {
                        Directive::Arch(arch) => alloc::format!("OUTPUT_ARCH({arch})"),
                        Directive::Entry(symbol) => alloc::format!("ENTRY({symbol})"),
                        Directive::Extern(symbol) => alloc::format!("EXTERN({symbol});"),
                        Directive::Include(file) => alloc::format!("INCLUDE \"{file}\""),
                    },
                );
            }
            Item::Memory(regions) => memory(&mut out, regions),
            Item::Sections(block) => sections(&mut out, block, &mut cursor),
            Item::Symbol(symbol) => {
                out.comment(0, &symbol.source);
                out.line(
                    0,
                    &alloc::format!("{} = {};", symbol.name, symbol.value.text()),
                );
            }
            Item::Assert(assert) => {
                out.comment(0, &assert.source);
                out.line(
                    0,
                    &alloc::format!(
                        "ASSERT({}, \"{}\");",
                        assert.condition.text(),
                        assert.message
                    ),
                );
            }
        }
    }
    if script.kind == Kind::Entry {
        sections(&mut out, &crate::fixed::sections(), &mut cursor);
    }
    Ok(out.text)
}

fn memory(out: &mut Writer, regions: &[Region]) {
    out.line(0, "MEMORY");
    out.line(0, "{");
    for region in regions {
        out.comment(1, &region.source);
        out.line(
            1,
            &alloc::format!(
                "{} ({}) : ORIGIN = {}, LENGTH = {}",
                region.name,
                region.access.letters(),
                Expr::Number(region.origin).text(),
                Expr::Number(region.length).text()
            ),
        );
    }
    out.line(0, "}");
}

fn sections(out: &mut Writer, block: &Sections, cursor: &mut Cursor) {
    out.line(0, "SECTIONS");
    out.line(0, "{");
    let mut last = None;
    for entry in &block.entries {
        match entry {
            Entry::Output(output) => {
                out.comment(1, &output.source);
                last = Some(&output.source);
                section(out, output, block.insert.is_some(), cursor);
            }
            Entry::Info {
                name,
                begins,
                source,
            } => {
                out.note(1, source, &mut last);
                let before = "BYTE(0) ".repeat(*begins as usize);
                out.line(
                    1,
                    &alloc::format!("{name} 0 (INFO) : {{ {before}*({name}) }}"),
                );
            }
            Entry::Unallocated { name, source } => {
                out.note(1, source, &mut last);
                out.line(1, &alloc::format!("{name} 0 : {{ *({name}) }}"));
            }
            Entry::Discard { inputs, source } => {
                out.note(1, source, &mut last);
                out.line(
                    1,
                    &alloc::format!("/DISCARD/ : {{ *({}); }}", inputs.join(" ")),
                );
            }
            Entry::Symbol(symbol) => {
                out.note(1, &symbol.source, &mut last);
                out.line(
                    1,
                    &alloc::format!("{} = {};", symbol.name, symbol.value.text()),
                );
            }
        }
    }
    match &block.insert {
        None => out.line(0, "}"),
        Some(Insert::After(anchor)) => out.line(0, &alloc::format!("}} INSERT AFTER {anchor};")),
        Some(Insert::Before(anchor)) => {
            out.line(0, &alloc::format!("}} INSERT BEFORE {anchor};"));
        }
    }
}

/// The alignment of `output`'s address: its owners' and its inputs' own.
fn alignment(output: &Output) -> Expr {
    let mut all = output.align.clone();
    all.push(Expr::align_of(output.name.as_str()));
    Expr::Max(all)
}

fn section(out: &mut Writer, output: &Output, inserted: bool, cursor: &mut Cursor) {
    let name = output.name.as_str();
    // Its address: a range's later member takes the location counter, on
    // its owners' alignments.
    let (address, attribute) = match (&output.place, &output.contents) {
        (Place::Follows, Contents::Continues(_)) => (
            None,
            (!output.align.is_empty()).then(|| Expr::Max(output.align.clone())),
        ),
        (Place::Follows, _) => (
            Some(cursor.end(&output.region).align(alignment(output))),
            None,
        ),
        (Place::Origin, _) => (Some(Expr::origin(output.region.as_str())), None),
        (Place::At(address), _) => (Some(address.clone()), None),
    };
    // Its load address: a copied range's first member after the latest
    // thing loaded into its load region; a section that names none after
    // a range's member of its region, at its own address, so that the
    // linker does not carry the range's load offset into it.
    let carried = cursor
        .previous
        .as_ref()
        .is_some_and(|(region, offset)| *offset && *region == output.region);
    let load = match &output.contents {
        Contents::Copied { into, step } => Some(cursor.end(into).align(step.clone())),
        Contents::Continues(_) => None,
        Contents::InPlace | Contents::Zeroed => address.clone().filter(|_| carried),
    };
    let mut head = String::from(name);
    if let Some(address) = &address {
        head.push(' ');
        head.push_str(&address.text());
    }
    if output.contents.range() == Some(Range::Zeroed) {
        head.push_str(" (NOLOAD)");
    }
    head.push_str(" :");
    if let Some(load) = &load {
        head.push_str(" AT(");
        head.push_str(&load.text());
        head.push(')');
    }
    if let Some(attribute) = &attribute {
        head.push_str(" ALIGN(");
        head.push_str(&attribute.text());
        head.push(')');
    }
    out.line(1, &head);
    out.line(1, "{");
    let mut last = Some(&output.source);
    for statement in &output.body {
        match statement {
            Statement::Inputs(inputs) => {
                out.line(2, &alloc::format!("*({});", inputs.join(" ")));
            }
            Statement::Selected { file, section } => {
                out.line(2, &alloc::format!("\"{file}\"(\"{section}\");"));
            }
            Statement::Include(file, source) => {
                out.note(2, source, &mut last);
                out.line(2, &alloc::format!("INCLUDE \"{file}\""));
            }
            Statement::Symbol(symbol) => {
                out.note(2, &symbol.source, &mut last);
                out.line(
                    2,
                    &alloc::format!("{} = {};", symbol.name, symbol.value.text()),
                );
            }
            Statement::Align(alignment, source) => {
                out.note(2, source, &mut last);
                out.line(2, &alloc::format!(". = ALIGN({});", alignment.text()));
            }
            Statement::Dot(value, source) => {
                out.note(2, source, &mut last);
                out.line(2, &alloc::format!(". = {};", value.text()));
            }
            Statement::Word(value, source) => {
                out.note(2, source, &mut last);
                out.line(2, &alloc::format!("LONG({});", value.text()));
            }
            Statement::Byte(value, source) => {
                out.note(2, source, &mut last);
                out.line(2, &alloc::format!("BYTE({});", value.text()));
            }
        }
    }
    out.line(1, &alloc::format!("}} > {}", output.region));
    if inserted {
        return;
    }
    cursor.put(&output.region, Expr::end(name));
    cursor.range = match &output.contents {
        Contents::Copied { into, .. } => Some(into.clone()),
        Contents::Continues(Range::Copied) => cursor.range.take(),
        Contents::InPlace | Contents::Zeroed | Contents::Continues(Range::Zeroed) => None,
    };
    if let Some(into) = cursor.range.clone() {
        cursor.put(&into, Expr::load_end(name));
    }
    cursor.previous = Some((
        output.region.clone(),
        output.contents.range() == Some(Range::Copied),
    ));
}
