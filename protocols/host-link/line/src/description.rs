//! What a text's number stands for, and a line as text. It is the host's to use: nothing here
//! is reached by a program on a chip.

use core::fmt::{self, Write};

use oer_portable_values_bounded::bits::U8;
use oer_portable_values_wire::Reader;
use oer_protocols_host_link_wire::{Image, Level, Speaking, Table, Text};

use crate::path::PathField;
use crate::value::{Code, HalfField, KindsField, ValueKind, WideField, WordField, kinds_octets};

/// The description of one line.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Description<'a> {
    pub level: Level,
    /// The source file, its path within the repository, and the line in it.
    pub file: &'a str,
    pub line: u32,
    /// The format as it was written: a `{}` for each value.
    pub format: &'a str,
}

/// What a number stands for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Entry<'a> {
    Line(Description<'a>),
    /// A word: the name of an error's variant or of a lane, a value of a closed set.
    Word(&'a str),
}

/// The texts of one image.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Texts<'a> {
    pub name: Table,
    /// In the order of their numbers.
    pub entries: &'a [(Text, Entry<'a>)],
}

/// Why no table says what the numbers mean. A line is shown as its numbers then, and never by a
/// table of another name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoTexts {
    /// Nobody said yet which image speaks.
    Unsaid,
    /// It is an image whose table is not among those held.
    NotHeld(Image),
}

/// The table of `held` that the image which is speaking has.
///
/// # Errors
///
/// There is none.
pub fn texts_of<'t, 'a>(
    held: &'t [Texts<'a>],
    speaking: &Speaking,
) -> Result<&'t Texts<'a>, NoTexts> {
    let image = match speaking {
        Speaking::Unknown => return Err(NoTexts::Unsaid),
        Speaking::Image(image) => *image,
    };
    held.iter()
        .find(|texts| texts.name == image.table)
        .ok_or(NoTexts::NotHeld(image))
}

/// Why a line of the right table cannot be shown: a defect of ours.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unreadable {
    /// The number is none of the table's, or a word stands where a line is meant or the reverse.
    Text(Text),
    /// The octets are not the kinds and the values that they say.
    Values,
    /// The format has not one `{}` for each value.
    Format,
}

impl<'a> Texts<'a> {
    fn entry(&self, text: Text) -> Option<&Entry<'a>> {
        let at = self
            .entries
            .binary_search_by_key(&text, |(text, _)| *text)
            .ok()?;
        self.entries.get(at).map(|(_, entry)| entry)
    }

    /// The word that `text` stands for.
    ///
    /// # Errors
    ///
    /// It stands for none.
    pub fn word(&self, text: Text) -> Result<&'a str, Unreadable> {
        match self.entry(text) {
            Some(Entry::Word(word)) => Ok(word),
            Some(Entry::Line(_)) | None => Err(Unreadable::Text(text)),
        }
    }

    /// The line of `text` with the octets `values`, to be written.
    ///
    /// # Errors
    ///
    /// The table does not say what they are. All of it is read here, so what is given can be
    /// written whole.
    pub fn show<'l>(&'l self, text: Text, values: &'l [u8]) -> Result<Shown<'l>, Unreadable> {
        let Some(Entry::Line(description)) = self.entry(text) else {
            return Err(Unreadable::Text(text));
        };
        let shown = Shown {
            texts: self,
            description,
            values,
        };
        shown.write(&mut Nowhere, &mut nothing).map(|()| shown)
    }
}

/// A line that can be shown.
#[derive(Clone, Copy, Debug)]
pub struct Shown<'l> {
    texts: &'l Texts<'l>,
    pub description: &'l Description<'l>,
    values: &'l [u8],
}

/// What is written behind an address of code, by whoever has more than the address.
trait Behind<W>: FnMut(Code, &mut W) -> fmt::Result {}
impl<W, F: FnMut(Code, &mut W) -> fmt::Result> Behind<W> for F {}

/// Nothing: the address is all there is.
const fn nothing<W>(_: Code, _: &mut W) -> fmt::Result {
    Ok(())
}

struct Nowhere;

impl Write for Nowhere {
    fn write_str(&mut self, _: &str) -> fmt::Result {
        Ok(())
    }
}

impl fmt::Display for Shown<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.write(formatter, &mut nothing).map_err(|_| fmt::Error)
    }
}

/// A value of a line as it was said.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Value<'l> {
    Unsigned(u64),
    Signed(i64),
    Flag(bool),
    Hex(u32),
    Code(Code),
    Ipv4([u8; 4]),
    Text(Text),
    /// An error's path, which is only shown.
    Path,
    Octets(&'l [u8]),
}

impl<'l> Shown<'l> {
    /// Give `each` value in its order.
    ///
    /// # Errors
    ///
    /// None: [`Texts::show`] has read them all.
    pub fn values(&self, each: &mut impl FnMut(Value<'l>)) -> Result<(), Unreadable> {
        let mut values = Values::of(self.values, Named::By(self.texts))?;
        while let Some(kind) = values.kinds.next()? {
            let value = values.read(kind)?;
            if value == Value::Path {
                values.path(&mut Nowhere)?;
            }
            each(value);
        }
        Ok(())
    }

    /// The line, and behind each address of code what `behind` writes of it.
    ///
    /// # Errors
    ///
    /// Where it goes refuses it.
    pub fn write_with<W: Write>(
        &self,
        to: &mut W,
        behind: &mut impl FnMut(Code, &mut W) -> fmt::Result,
    ) -> fmt::Result {
        self.write(to, behind).map_err(|_| fmt::Error)
    }

    fn write<W: Write>(&self, to: &mut W, behind: &mut impl Behind<W>) -> Result<(), Unreadable> {
        let mut values = Values::of(self.values, Named::By(self.texts))?;
        let mut format = self.description.format;
        while let Some(kind) = values.kinds.next()? {
            let (before, rest) = format.split_once("{}").ok_or(Unreadable::Format)?;
            plain(to, before)?;
            values.write(kind, to, behind)?;
            format = rest;
        }
        plain(to, format)?;
        values.end()
    }
}

/// The values of a line whose table is not at hand: each as what it is, and a text as its
/// number.
#[derive(Clone, Copy, Debug)]
pub struct Bare<'l>(&'l [u8]);

impl<'l> Bare<'l> {
    /// The line with the octets `values`, to be written.
    ///
    /// # Errors
    ///
    /// They are not the kinds and the values that they say.
    pub fn new(values: &'l [u8]) -> Result<Self, Unreadable> {
        let bare = Self(values);
        bare.write(&mut Nowhere, &mut nothing).map(|()| bare)
    }

    fn write<W: Write>(&self, to: &mut W, behind: &mut impl Behind<W>) -> Result<(), Unreadable> {
        let mut values = Values::of(self.0, Named::Nowhere)?;
        let mut before = "";
        while let Some(kind) = values.kinds.next()? {
            put(to, format_args!("{before}"))?;
            values.write(kind, to, behind)?;
            before = " ";
        }
        values.end()
    }
}

impl fmt::Display for Bare<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.write(formatter, &mut nothing).map_err(|_| fmt::Error)
    }
}

/// Where the words are that the numbers of texts stand for.
#[derive(Clone, Copy)]
enum Named<'l> {
    By(&'l Texts<'l>),
    Nowhere,
}

/// The kinds that stand before a line's values, a half octet each, up to the empty one.
#[derive(Clone, Copy)]
struct Kinds<'l> {
    from: Reader<'l>,
    next: Half,
}

/// Where the next kind stands.
#[derive(Clone, Copy)]
enum Half {
    /// In the next octet.
    First,
    /// In the octet that was read last, whose second half this is.
    Second(U8<4>),
    /// Nowhere: the kinds have ended.
    Ended,
}

impl Kinds<'_> {
    fn next(&mut self) -> Result<Option<ValueKind>, Unreadable> {
        let (code, then) = match self.next {
            Half::Ended => return Ok(None),
            Half::Second(second) => (second, Half::First),
            Half::First => {
                let field = KindsField::from_bytes([octet(&mut self.from)?]);
                (field.first(), Half::Second(field.second()))
            }
        };
        if code.get() == 0 {
            self.next = Half::Ended;
            // The other half of the octet is empty too.
            return match then {
                Half::Second(second) if second.get() != 0 => Err(Unreadable::Values),
                Half::First | Half::Second(_) | Half::Ended => Ok(None),
            };
        }
        self.next = then;
        ValueKind::of(code).map(Some).ok_or(Unreadable::Values)
    }
}

/// A line's values as they are read, each behind its kind.
struct Values<'l> {
    kinds: Kinds<'l>,
    from: Reader<'l>,
    named: Named<'l>,
}

impl<'l> Values<'l> {
    fn of(octets: &'l [u8], named: Named<'l>) -> Result<Self, Unreadable> {
        let kinds = Kinds {
            from: Reader::new(octets),
            next: if octets.is_empty() {
                Half::Ended
            } else {
                Half::First
            },
        };
        // The values begin behind the octet that ends the kinds.
        let mut ahead = kinds;
        let mut count = 0_usize;
        while ahead.next()?.is_some() {
            count = count.saturating_add(1);
        }
        let mut from = Reader::new(octets);
        from.take(kinds_octets(count))
            .map_err(|_| Unreadable::Values)?;
        Ok(Self { kinds, from, named })
    }

    fn end(&self) -> Result<(), Unreadable> {
        if self.from.is_empty() {
            Ok(())
        } else {
            Err(Unreadable::Values)
        }
    }

    /// The next value, of the kind `kind`. A path is only named: [`path`](Self::path) reads it.
    fn read(&mut self, kind: ValueKind) -> Result<Value<'l>, Unreadable> {
        let from = &mut self.from;
        Ok(match kind {
            ValueKind::U8 => Value::Unsigned(octet(from)?.into()),
            ValueKind::U16 => Value::Unsigned(half(from)?.into()),
            ValueKind::U32 => Value::Unsigned(word(from)?.into()),
            ValueKind::U64 => Value::Unsigned(wide(from)?),
            ValueKind::I8 => Value::Signed(octet(from)?.cast_signed().into()),
            ValueKind::I16 => Value::Signed(half(from)?.cast_signed().into()),
            ValueKind::I32 => Value::Signed(word(from)?.cast_signed().into()),
            ValueKind::Flag => match octet(from)? {
                0 => Value::Flag(false),
                1 => Value::Flag(true),
                _ => return Err(Unreadable::Values),
            },
            ValueKind::Hex => Value::Hex(word(from)?),
            ValueKind::Code => {
                let which = octet(from)?;
                let address = word(from)?;
                Value::Code(match which {
                    0 => Code::At(address),
                    1 => Code::Return(address),
                    _ => return Err(Unreadable::Values),
                })
            }
            ValueKind::Ipv4 => Value::Ipv4(read(from)?),
            ValueKind::Text => Value::Text(Text::read(from).map_err(|_| Unreadable::Values)?),
            ValueKind::Path => Value::Path,
            ValueKind::Octets => {
                let length = octet(from)?;
                let octets = from.take(usize::from(length));
                Value::Octets(octets.map_err(|_| Unreadable::Values)?)
            }
        })
    }

    fn write<W: Write>(
        &mut self,
        kind: ValueKind,
        to: &mut W,
        behind: &mut impl Behind<W>,
    ) -> Result<(), Unreadable> {
        match self.read(kind)? {
            Value::Unsigned(number) => put(to, format_args!("{number}")),
            Value::Signed(number) => put(to, format_args!("{number}")),
            Value::Flag(flag) => put(to, format_args!("{flag}")),
            Value::Hex(word) => put(to, format_args!("{word:#x}")),
            Value::Code(code) => {
                put(to, format_args!("{:#x}", code.address()))?;
                behind(code, to).map_err(|_| Unreadable::Values)
            }
            Value::Ipv4([a, b, c, d]) => put(to, format_args!("{a}.{b}.{c}.{d}")),
            Value::Text(text) => self.word(text, to),
            Value::Path => self.path(to),
            Value::Octets(octets) => put(to, format_args!("{}", octets.escape_ascii())),
        }
    }

    /// The word of `text`, or its number.
    fn word(&self, text: Text, to: &mut impl Write) -> Result<(), Unreadable> {
        match self.named {
            Named::By(texts) => put(to, format_args!("{}", texts.word(text)?)),
            Named::Nowhere => put(to, format_args!("text {}", text.number())),
        }
    }

    /// The names nested as in a value's own `Debug`, `Failed(Run(Late))`, the numbers behind
    /// them, and a mark where something was left out.
    fn path(&mut self, to: &mut impl Write) -> Result<(), Unreadable> {
        let field = PathField::from_bytes(read(&mut self.from)?);
        let names = field.names().get();
        for index in 0..names {
            if index > 0 {
                put(to, format_args!("("))?;
            }
            let name = Text::read(&mut self.from).map_err(|_| Unreadable::Values)?;
            self.word(name, to)?;
        }
        for _ in 1..names {
            put(to, format_args!(")"))?;
        }
        for index in 0..field.words().get() {
            let before = if index == 0 { " numbers=" } else { "," };
            put(to, format_args!("{before}{}", word(&mut self.from)?))?;
        }
        if field.cut() {
            put(to, format_args!(" line-truncated"))?;
        }
        Ok(())
    }
}

/// A piece of a format, which holds no brace.
fn plain(to: &mut impl Write, piece: &str) -> Result<(), Unreadable> {
    if piece.contains(['{', '}']) {
        return Err(Unreadable::Format);
    }
    put(to, format_args!("{piece}"))
}

/// What refuses the text is where it goes, and says so itself.
fn put(to: &mut impl Write, text: fmt::Arguments<'_>) -> Result<(), Unreadable> {
    to.write_fmt(text).map_err(|_| Unreadable::Values)
}

fn octet(from: &mut Reader<'_>) -> Result<u8, Unreadable> {
    from.u8().map_err(|_| Unreadable::Values)
}

fn half(from: &mut Reader<'_>) -> Result<u16, Unreadable> {
    read(from).map(|octets| HalfField::from_bytes(octets).value())
}

fn word(from: &mut Reader<'_>) -> Result<u32, Unreadable> {
    read(from).map(|octets| WordField::from_bytes(octets).value())
}

fn wide(from: &mut Reader<'_>) -> Result<u64, Unreadable> {
    read(from).map(|octets| WideField::from_bytes(octets).value())
}

fn read<const N: usize>(from: &mut Reader<'_>) -> Result<[u8; N], Unreadable> {
    from.read().map_err(|_| Unreadable::Values)
}
