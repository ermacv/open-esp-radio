//! Typed HIL diagnostic notes: a topic and its values, with no target
//! formatting. The producer builds a [`Note`] with its topic's constructor
//! (argument count and kinds are checked by the compiler); the host looks the
//! topic up in the `render` feature's layout and prints the text.

use crate::Name;

/// Most 32-bit words one note carries.
pub const MAX_WORDS: usize = 8;
/// Most names (static text such as a register or a variant) in one note.
pub const MAX_NAMES: usize = 6;
/// Longest name in one note.
pub const MAX_NAME: usize = 64;
/// Most name bytes in one note, all names together.
pub const MAX_NAME_BYTES: usize = 96;

// Counts are encoded as bytes; the top name-count bit marks path overflow.
const _: () = {
    if MAX_WORDS > u8::MAX as usize
        || MAX_NAMES > 0x7f
        || MAX_NAME_BYTES > u8::MAX as usize
        || MAX_NAME > u8::MAX as usize
    {
        panic!("note capacities fit their wire counters");
    }
};

/// A topic's value, as the host prints it.
#[cfg(feature = "render")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Field {
    /// Decimal.
    Dec,
    /// Lower-case hexadecimal, zero-padded to the width.
    Hex(u8),
    /// The note's next name.
    Name,
}

/// One note: its topic, and the 32-bit words and names its topic's layout
/// asks for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Note<'a> {
    pub topic: Topic,
    pub(crate) words: [u32; MAX_WORDS],
    pub(crate) count: u8,
    pub(crate) names: [&'a str; MAX_NAMES],
    pub(crate) name_count: u8,
    pub(crate) name_bytes: u8,
    pub(crate) overflow: bool,
}

impl<'a> Note<'a> {
    pub(crate) fn new(topic: Topic) -> Self {
        Self {
            topic,
            words: [0; MAX_WORDS],
            count: 0,
            names: [""; MAX_NAMES],
            name_count: 0,
            name_bytes: 0,
            overflow: false,
        }
    }

    /// The words, in the topic's field order.
    pub fn words(&self) -> &[u32] {
        self.words.get(..usize::from(self.count)).unwrap_or(&[])
    }

    /// The names, in the topic's field order.
    pub fn names(&self) -> &[&'a str] {
        self.names
            .get(..usize::from(self.name_count))
            .unwrap_or(&[])
    }

    /// Appends the path's names and numbers. What does not fit the note's
    /// name budget makes the note say it overflowed; nothing else is lost.
    pub(crate) fn pathed(mut self, path: &crate::DiagPath) -> Self {
        self.overflow |= path.overflowed();
        for &name in path.names() {
            let Some(bytes) = usize::from(self.name_bytes).checked_add(name.len()) else {
                self.overflow = true;
                break;
            };
            let Some(slot) = self.names.get_mut(usize::from(self.name_count)) else {
                self.overflow = true;
                break;
            };
            if name.len() > MAX_NAME || bytes > MAX_NAME_BYTES {
                self.overflow = true;
                break;
            }
            *slot = name;
            // The slot and byte-budget checks bound both counters below 256.
            self.name_count = self.name_count.wrapping_add(1);
            self.name_bytes = bytes as u8;
        }
        for &word in path.words() {
            let Some(slot) = self.words.get_mut(usize::from(self.count)) else {
                self.overflow = true;
                break;
            };
            *slot = word;
            // A successful slot lookup bounds count by MAX_WORDS.
            self.count = self.count.wrapping_add(1);
        }
        self
    }

    /// Whether the topic's path lost something that did not fit.
    pub const fn overflowed(&self) -> bool {
        self.overflow
    }
}

macro_rules! argument {
    (dec) => {
        u32
    };
    (hex8) => {
        u32
    };
}

// Each fixed field supplies an array of its exact word count. The topic's
// const geometry check proves the chained arrays fit before we zip them into
// the note; no fallible insertion or runtime assertion is needed.
macro_rules! field_words {
    ($value:ident, name) => {
        [] as [u32; 0]
    };
    ($value:ident, $kind:ident) => {
        [$value]
    };
}

// Filter the text fields into const generics, leaving each public argument in
// its original position. Their summed budgets are checked at monomorphization.
macro_rules! constructor {
    (@scan [$($meta:tt)*] $ctor:ident $variant:ident
        [$($original:tt)*] [$($args:tt)*] [$($bounds:ident)*]
        [$($names:ident)*] [$($paths:ident)*] [$($supply:ident)*] ;) => {
        $(#[$meta])*
        #[allow(clippy::too_many_arguments)]
        pub fn $ctor<$(const $bounds: usize),*>($($args)*) -> Note<'a> {
            const { let bytes: usize = 0 $(+ $bounds)*; if bytes > MAX_NAME_BYTES {
                panic!("a note's name budgets fit MAX_NAME_BYTES");
            } }
            constructor!(@build $variant [$($original)*] [$($names)*] [$($paths)*])
        }
    };
    (@scan [$($meta:tt)*] $ctor:ident $variant:ident
        [$($original:tt)*] [$($args:tt)*] [$($bounds:ident)*]
        [$($names:ident)*] [$($paths:ident)*] [$head:ident $($tail:ident)*]
        ; $field:ident: name, $($rest:tt)*) => {
        constructor!(@scan [$($meta)*] $ctor $variant [$($original)*]
            [$($args)* $field: Name<$head>,] [$($bounds)* $head]
            [$($names)* $field] [$($paths)*] [$($tail)*]; $($rest)*);
    };
    (@scan [$($meta:tt)*] $ctor:ident $variant:ident
        [$($original:tt)*] [$($args:tt)*] [$($bounds:ident)*]
        [$($names:ident)*] [$($paths:ident)*] [$($supply:ident)*]
        ; $field:ident: $kind:ident, $($rest:tt)*) => {
        constructor!(@scan [$($meta)*] $ctor $variant [$($original)*]
            [$($args)* $field: argument!($kind),] [$($bounds)*]
            [$($names)*] [$($paths)*] [$($supply)*]; $($rest)*);
    };
    (@build $variant:ident [$($field:ident: $kind:ident,)*] [$($name:ident)*] [$($path:ident)*]) => {{
        let mut note = Note::new(Topic::$variant);
        let words = core::iter::empty::<u32>()$(.chain({
            let field: [u32; words_of!($kind)] = field_words!($field, $kind);
            field
        }))*;
        for (slot, value) in note.words.iter_mut().zip(words) { *slot = value; }
        note.count = Topic::$variant.word_count() as u8;
        let names: [&str; Topic::$variant.name_count()] = [$($name.as_str()),*];
        for (slot, value) in note.names.iter_mut().zip(names) { *slot = value; }
        note.name_count = Topic::$variant.name_count() as u8;
        // The const sum above bounds this sum by MAX_NAME_BYTES (96).
        note.name_bytes = 0_u8$(.wrapping_add($name.as_str().len() as u8))*;
        $(let note = note.pathed($path);)*
        note
    }};
}

macro_rules! words_of {
    (name) => {
        0
    };
    ($other:ident) => {
        1
    };
}

macro_rules! names_of {
    (name) => {
        1
    };
    ($other:ident) => {
        0
    };
}

#[cfg(feature = "render")]
macro_rules! field_of {
    (dec) => {
        Field::Dec
    };
    (hex8) => {
        Field::Hex(8)
    };
    (name) => {
        Field::Name
    };
}

macro_rules! topics {
    (
        $(#[$line_meta:meta])*
        line $line:ident = $line_code:literal;
        $(
        $(#[$meta:meta])*
        $variant:ident = $code:literal, $constructor:ident, $prefix:literal
            ($($key:literal $field:ident: $kind:ident),* $(,)?);
    )*) => {
        /// The kind of a note: the line shape the host prints for it.
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        #[repr(u16)]
        pub enum Topic {
            $(#[$line_meta])* $line = $line_code,
            $($(#[$meta])* $variant = $code,)*
        }

        impl Topic {
            pub const fn from_raw(raw: u16) -> Option<Self> {
                match raw {
                    $line_code => Some(Self::$line),
                    $($code => Some(Self::$variant),)*
                    _ => None,
                }
            }

            /// Whether the note is an application's line ([`crate::Line`]):
            /// its first word describes its own text pieces and values.
            pub const fn is_line(self) -> bool {
                matches!(self, Self::$line)
            }

            pub const fn raw(self) -> u16 {
                self as u16
            }

            /// How many 32-bit words a note of this topic carries.
            pub const fn word_count(self) -> usize {
                match self {
                    Self::$line => 1,
                    $(Self::$variant => 0 $(+ words_of!($kind))*,)*
                }
            }


            /// How many names a note of this topic carries.
            pub const fn name_count(self) -> usize {
                match self {
                    Self::$line => 0,
                    $(Self::$variant => 0 $(+ names_of!($kind))*,)*
                }
            }

            /// The text before the first field, and the fields: key and kind.
            #[cfg(feature = "render")]
            pub const fn layout(self) -> (&'static str, &'static [(&'static str, Field)]) {
                match self {
                    Self::$line => ("", &[]),
                    $(Self::$variant => ($prefix, &[$(($key, field_of!($kind))),*]),)*
                }
            }
        }

        impl<'a> Note<'a> {
            $(
                constructor!(@scan [$($meta)*] $constructor $variant
                    [$($field: $kind,)*] [] [] [] [] [A B C D E F]; $($field: $kind,)*);
            )*
        }

        // The fixed part of every topic fits a note; a path fills what is
        // left, and the decoder refuses a count past the arrays.
        $(const _: () = {
            let words: usize = 0 $(+ words_of!($kind))*;
            let names: usize = 0 $(+ names_of!($kind))*;
            if words > MAX_WORDS { panic!("a topic's words fit MAX_WORDS"); }
            if names > MAX_NAMES { panic!("a topic's names fit MAX_NAMES"); }
        };)*

        #[cfg(test)]
        pub(crate) const ALL_TOPICS: &[Topic] = &[$(Topic::$variant),*];
    };
}

topics! {
    /// An application's line: static text pieces and values, and at most
    /// one error path at its end ([`crate::Line`]). The fixed counts are
    /// its shape word only; the shape gives the rest.
    line Line = 90;
    /// The stack watchpoint the runtime armed.
    StackGuard = 1, stack_guard, "OPEN_RADIO_HIL stack_guard"
        ("hart" hart: dec, "control" control: hex8, "address" address: hex8);
    /// The previous boot's fatal exception.
    FatalException = 2, fatal_exception, "OPEN_RADIO_HIL runtime=EXCEPTION boot=previous"
        ("hart" hart: dec, "mcause" mcause: hex8, "mepc" mepc: hex8, "mtval" mtval: hex8,
         "ra" ra: hex8, "mscratch" mscratch: hex8);
    /// The previous boot's panic.
    FatalPanic = 3, fatal_panic, "OPEN_RADIO_HIL runtime=PANIC boot=previous"
        ("hart" hart: dec, "stage" stage: dec, "mcause" mcause: hex8, "mepc" mepc: hex8,
         "mtval" mtval: hex8);
    /// The previous boot's failed boot check, kept while the console's
    /// driver held the USB block.
    FatalFail = 17, fatal_fail, "OPEN_RADIO_HIL runtime=FAIL boot=previous"
        ("hart" hart: dec, "reason" reason: name);
    FatalIrqVector = 4, fatal_irq_vector, "fatal irq_vector"
        ("vector" vector: dec, "line" line: hex8, "mtvec" mtvec: hex8, "mtvt" mtvt: hex8,
         "slot" slot: hex8);
    FatalIrqPending = 5, fatal_irq_pending, "fatal irq_pending words="
        ("" w0: hex8, "" w1: hex8, "" w2: hex8, "" w3: hex8, "" w4: hex8, "" w5: hex8);
    FatalIrqRouted = 6, fatal_irq_routed, "fatal irq_routed words="
        ("" w0: hex8, "" w1: hex8, "" w2: hex8, "" w3: hex8, "" w4: hex8, "" w5: hex8);
    /// Bytes the synchronous USB writer had to drop because the FIFO was full.
    DiagLost = 9, diag_lost, "OPEN_RADIO_HIL diag-lost"
        ("bytes" bytes: dec);
    /// A HIL runtime stopped at a failed boot check.
    RuntimeFail = 12, runtime_fail, "OPEN_RADIO_HIL runtime=FAIL"
        ("reason" reason: name);
    /// The trap vector registers an exception hook read after the trap of
    /// `terminal` (its `fatal_terminal`), whose `mepc` it repeats; the
    /// hook's other observations follow it.
    FatalTrapVectors = 80, fatal_trap_vectors, "fatal trap_vectors"
        ("terminal" terminal: dec, "mepc" mepc: hex8, "mtvec" mtvec: hex8,
         "mtvt" mtvt: hex8);
    /// The terminal number of the previous boot's fatal exception, which
    /// the image's own notes of that trap repeat: notes of an earlier trap
    /// with the same registers carry an earlier number.
    FatalTerminal = 81, fatal_terminal, "fatal terminal"
        ("hart" hart: dec, "number" number: dec);
}

#[cfg(test)]
mod tests;
