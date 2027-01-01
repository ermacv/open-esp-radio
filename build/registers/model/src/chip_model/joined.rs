//! What joins an instance to the chip, as a root writes it: rows, or why there is none.

use std::{fmt, marker::PhantomData, ops::Deref};

use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, SeqAccess, Visitor, value},
};

/// Why an instance has no row of a join.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub enum Absent {
    /// These sources show that there is none.
    None(Vec<String>),
    /// No source says it: what was searched.
    Unknown(String),
}

/// The rows of one join of an instance, `[{ .. }]`, or why there is none: `{ none = [sources] }`,
/// `{ unknown = "what was searched" }`.
#[derive(Clone, Debug)]
pub enum Joined<T> {
    Rows(Vec<T>),
    Absent(Absent),
}

impl<T> Default for Joined<T> {
    fn default() -> Self {
        Self::Rows(Vec::new())
    }
}

/// The rows; none where the join is absent.
impl<T> Deref for Joined<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        match self {
            Self::Rows(rows) => rows,
            Self::Absent(_) => &[],
        }
    }
}

impl<'a, T> IntoIterator for &'a Joined<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// A list is the rows and a table the reason, so that a row that is wrong is told as a row.
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Joined<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Of<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for Of<T> {
            type Value = Joined<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("rows, `{ none = [sources] }` or `{ unknown = \"..\" }`")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, rows: A) -> Result<Self::Value, A::Error> {
                Vec::deserialize(value::SeqAccessDeserializer::new(rows)).map(Joined::Rows)
            }

            fn visit_map<A: MapAccess<'de>>(self, reason: A) -> Result<Self::Value, A::Error> {
                Absent::deserialize(value::MapAccessDeserializer::new(reason)).map(Joined::Absent)
            }
        }

        deserializer.deserialize_any(Of(PhantomData))
    }
}

/// A name of the root, `"X"`, or why it is not told, `{ <key> = ".." }`.
macro_rules! named_or {
    ($(#[$doc:meta])* $name:ident, $(#[$of:meta])* $known:ident, $(#[$why:meta])* $not:ident, $key:literal) => {
        $(#[$doc])*
        #[derive(Clone, Debug, Eq, PartialEq)]
        pub enum $name {
            $(#[$of])*
            $known(String),
            $(#[$why])*
            $not(String),
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                struct Of;

                impl<'de> Visitor<'de> for Of {
                    type Value = $name;

                    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                        formatter.write_str(concat!("a name or `{ ", $key, " = \"..\" }`"))
                    }

                    fn visit_str<E>(self, name: &str) -> Result<Self::Value, E> {
                        Ok($name::$known(name.to_owned()))
                    }

                    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                        #[derive(Deserialize)]
                        #[serde(deny_unknown_fields)]
                        struct Why {
                            #[serde(rename = $key)]
                            why: String,
                        }
                        Why::deserialize(value::MapAccessDeserializer::new(map))
                            .map(|Why { why }| $name::$not(why))
                    }
                }

                deserializer.deserialize_any(Of)
            }
        }
    };
}

named_or!(
    /// The registers of an instance.
    Block,
    /// Of this type.
    Type,
    /// No type describes them, for this reason.
    Unread,
    "unread"
);

named_or!(
    /// What a gate lets through.
    Feed,
    /// This clock source.
    Clock,
    /// No source says it: what was searched.
    Unknown,
    "unknown"
);

impl Block {
    /// The type, where one describes the registers.
    pub fn type_name(&self) -> Option<&str> {
        match self {
            Self::Type(name) => Some(name),
            Self::Unread(_) => None,
        }
    }
}
