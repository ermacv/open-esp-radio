//! The expressions a script writes: numbers, symbols, the location counter,
//! a region's or an output section's attributes and the operators of the
//! linker's expression language.

use alloc::{boxed::Box, string::String, vec::Vec};

/// An operator of two operands, as the linker writes it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Op {
    Add,
    Sub,
    Rem,
    BitAnd,
    BitOr,
    Shl,
    Shr,
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
    And,
    Or,
}

impl Op {
    pub(crate) fn token(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Sub => "-",
            Self::Rem => "%",
            Self::BitAnd => "&",
            Self::BitOr => "|",
            Self::Shl => "<<",
            Self::Shr => ">>",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::And => "&&",
            Self::Or => "||",
        }
    }
}

/// An expression. Every operation is written in parentheses, so the
/// linker's precedence never decides what one means.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Expr {
    Number(u64),
    Symbol(String),
    /// `DEFINED(symbol)`: one where the link has it, zero else.
    Defined(String),
    /// The location counter, `.`.
    Dot,
    Origin(String),
    Length(String),
    Addr(String),
    Size(String),
    LoadAddr(String),
    AlignOf(String),
    Absolute(Box<Expr>),
    /// `ALIGN(value, alignment)`.
    Align(Box<Expr>, Box<Expr>),
    /// The greatest of two or more.
    Max(Vec<Expr>),
    Binary(Op, Box<Expr>, Box<Expr>),
    /// `condition ? then : otherwise`.
    Choose(Box<Expr>, Box<Expr>, Box<Expr>),
}

impl Expr {
    pub fn symbol(name: impl Into<String>) -> Self {
        Self::Symbol(name.into())
    }

    /// Whether the link has the symbol, for one that not every image holds.
    pub fn defined(name: impl Into<String>) -> Self {
        Self::Defined(name.into())
    }

    pub fn origin(region: impl Into<String>) -> Self {
        Self::Origin(region.into())
    }

    pub fn length(region: impl Into<String>) -> Self {
        Self::Length(region.into())
    }

    /// The region's end: its origin plus its length.
    pub fn region_end(region: &str) -> Self {
        Self::origin(region).plus(Self::length(region))
    }

    pub fn addr(section: impl Into<String>) -> Self {
        Self::Addr(section.into())
    }

    pub fn size(section: impl Into<String>) -> Self {
        Self::Size(section.into())
    }

    pub fn load_addr(section: impl Into<String>) -> Self {
        Self::LoadAddr(section.into())
    }

    pub fn align_of(section: impl Into<String>) -> Self {
        Self::AlignOf(section.into())
    }

    /// The section's end: its address plus its size.
    pub fn end(section: &str) -> Self {
        Self::addr(section).plus(Self::size(section))
    }

    /// The section's load end: its load address plus its size.
    pub fn load_end(section: &str) -> Self {
        Self::load_addr(section).plus(Self::size(section))
    }

    #[must_use]
    pub fn absolute(self) -> Self {
        Self::Absolute(Box::new(self))
    }

    #[must_use]
    pub fn align(self, alignment: Self) -> Self {
        Self::Align(Box::new(self), Box::new(alignment))
    }

    #[must_use]
    pub fn choose(self, then: Self, otherwise: Self) -> Self {
        Self::Choose(Box::new(self), Box::new(then), Box::new(otherwise))
    }

    #[must_use]
    pub fn op(self, op: Op, other: Self) -> Self {
        Self::Binary(op, Box::new(self), Box::new(other))
    }

    #[must_use]
    pub fn plus(self, other: Self) -> Self {
        self.op(Op::Add, other)
    }

    #[must_use]
    pub fn minus(self, other: Self) -> Self {
        self.op(Op::Sub, other)
    }

    #[must_use]
    pub fn modulo(self, other: Self) -> Self {
        self.op(Op::Rem, other)
    }

    #[must_use]
    pub fn eq(self, other: Self) -> Self {
        self.op(Op::Eq, other)
    }

    #[must_use]
    pub fn le(self, other: Self) -> Self {
        self.op(Op::Le, other)
    }

    #[must_use]
    pub fn lt(self, other: Self) -> Self {
        self.op(Op::Lt, other)
    }

    #[must_use]
    pub fn ge(self, other: Self) -> Self {
        self.op(Op::Ge, other)
    }

    #[must_use]
    pub fn gt(self, other: Self) -> Self {
        self.op(Op::Gt, other)
    }

    #[must_use]
    pub fn and(self, other: Self) -> Self {
        self.op(Op::And, other)
    }

    #[must_use]
    pub fn or(self, other: Self) -> Self {
        self.op(Op::Or, other)
    }

    /// The output sections it names, in the order it names them.
    pub(crate) fn sections<'a>(&'a self, out: &mut Vec<&'a str>) {
        match self {
            Self::Addr(name) | Self::Size(name) | Self::LoadAddr(name) | Self::AlignOf(name) => {
                out.push(name);
            }
            Self::Absolute(inner) => inner.sections(out),
            Self::Align(value, alignment) | Self::Binary(_, value, alignment) => {
                value.sections(out);
                alignment.sections(out);
            }
            Self::Max(all) => all.iter().for_each(|one| one.sections(out)),
            Self::Choose(condition, then, otherwise) => {
                condition.sections(out);
                then.sections(out);
                otherwise.sections(out);
            }
            Self::Number(_)
            | Self::Symbol(_)
            | Self::Defined(_)
            | Self::Dot
            | Self::Origin(_)
            | Self::Length(_) => {}
        }
    }

    /// The regions it names, in the order it names them.
    pub(crate) fn regions<'a>(&'a self, out: &mut Vec<&'a str>) {
        match self {
            Self::Origin(name) | Self::Length(name) => out.push(name),
            Self::Absolute(inner) => inner.regions(out),
            Self::Align(value, alignment) | Self::Binary(_, value, alignment) => {
                value.regions(out);
                alignment.regions(out);
            }
            Self::Max(all) => all.iter().for_each(|one| one.regions(out)),
            Self::Choose(condition, then, otherwise) => {
                condition.regions(out);
                then.regions(out);
                otherwise.regions(out);
            }
            Self::Number(_)
            | Self::Symbol(_)
            | Self::Defined(_)
            | Self::Dot
            | Self::Addr(_)
            | Self::Size(_)
            | Self::LoadAddr(_)
            | Self::AlignOf(_) => {}
        }
    }

    /// Its text.
    pub(crate) fn write(&self, out: &mut String) {
        match self {
            Self::Number(value) => {
                if *value < 10 {
                    out.push_str(&alloc::format!("{value}"));
                } else {
                    out.push_str(&alloc::format!("{value:#x}"));
                }
            }
            Self::Symbol(name) => out.push_str(name),
            Self::Defined(name) => call(out, "DEFINED", name),
            Self::Dot => out.push('.'),
            Self::Origin(name) => call(out, "ORIGIN", name),
            Self::Length(name) => call(out, "LENGTH", name),
            Self::Addr(name) => call(out, "ADDR", name),
            Self::Size(name) => call(out, "SIZEOF", name),
            Self::LoadAddr(name) => call(out, "LOADADDR", name),
            Self::AlignOf(name) => call(out, "ALIGNOF", name),
            Self::Absolute(inner) => {
                out.push_str("ABSOLUTE(");
                inner.write(out);
                out.push(')');
            }
            Self::Align(value, alignment) => {
                out.push_str("ALIGN(");
                value.write(out);
                out.push_str(", ");
                alignment.write(out);
                out.push(')');
            }
            Self::Max(all) => max(out, all),
            Self::Binary(op, left, right) => {
                out.push('(');
                left.write(out);
                out.push(' ');
                out.push_str(op.token());
                out.push(' ');
                right.write(out);
                out.push(')');
            }
            Self::Choose(condition, then, otherwise) => {
                out.push('(');
                condition.write(out);
                out.push_str(" ? ");
                then.write(out);
                out.push_str(" : ");
                otherwise.write(out);
                out.push(')');
            }
        }
    }

    /// Its text, as a new string.
    pub fn text(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }
}

fn call(out: &mut String, function: &str, name: &str) {
    out.push_str(function);
    out.push('(');
    out.push_str(name);
    out.push(')');
}

/// `MAX` takes two operands: more nest, the first outermost.
fn max(out: &mut String, all: &[Expr]) {
    match all {
        [] => out.push('0'),
        [one] => one.write(out),
        [first, rest @ ..] => {
            out.push_str("MAX(");
            first.write(out);
            out.push_str(", ");
            max(out, rest);
            out.push(')');
        }
    }
}
