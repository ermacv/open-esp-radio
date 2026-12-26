//! Message identity.
//!
//! Every message is its own type with a path such as `core/boot`. Its [`Key`]
//! hashes the path together with the type's complete wire schema, so two
//! builds give a message the same key exactly when they encode it the same
//! way. A frame carries the key of its payload's type instead of a position
//! in a shared enum: changing one message changes only that message's key.
//!
//! The schema describes the encoding, not the meaning. A change of meaning
//! that keeps the encoding (another unit in the same integer, a reused field)
//! must take a new path, and units belong in the type (a newtype per unit),
//! so that changing them changes the schema.

use postcard_schema::Schema;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

oer_portable_values_wire::bitfield! {
    /// The number a key's octets encode.
    /// SOURCE: postcard-schema 0.2.5, `key::hash::fnv1a64` (the hash's octets,
    /// least significant first).
    struct KeyNumber[8] (little) {
        value, with_value: {u64} = 0..64;
    }
}

/// A message's wire identity: FNV-1a 64 over its path and its schema.
/// Keys order as the number they encode.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, Schema)]
pub struct Key(pub [u8; 8]);

impl Ord for Key {
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        self.to_u64().cmp(&other.to_u64())
    }
}

impl PartialOrd for Key {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Key {
    /// The key of type `T` published at `path`, computed at compile time.
    pub const fn of<T: Schema + ?Sized>(path: &str) -> Self {
        Self(postcard_schema::key::hash::fnv1a64::hash_ty_path::<T>(path))
    }

    pub const fn to_u64(self) -> u64 {
        KeyNumber::from_bytes(self.0).value()
    }
}

impl core::fmt::Display for Key {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(formatter, "{:016x}", self.to_u64())
    }
}

/// One message: what a request or an answer carries. Its octets may be borrowed, by who sends
/// it from where they lie and by who hears it from the frame.
pub trait Message: Serialize + Schema {
    /// Where the message lives: its module is the first path segment.
    const PATH: &'static str;
    const KEY: Key = Key::of::<Self>(Self::PATH);
}

/// A message the host sends and the device answers with exactly one
/// [`Endpoint::Response`], or refuses ([`Refusal`](crate::Refusal)).
pub trait Endpoint: Message {
    type Response<'a>: Message;
}

/// An endpoint whose answer opens a stream: its events follow while the host has given credit
/// for them ([`Credit`](crate::Credit)).
pub trait Opens: Endpoint {
    type Event<'a>: Message;
}

/// An endpoint whose answer borrows nothing, so that who asks can have it by value.
pub trait Whole: Endpoint<Response<'static>: DeserializeOwned> {}
impl<E: Endpoint<Response<'static>: DeserializeOwned>> Whole for E {}

/// A payload that is none of the message it is to be: a defect of its sender, since equal keys
/// mean equal schemas.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Undecoded;

/// The message in `payload`, which it borrows.
///
/// # Errors
///
/// It is none.
pub fn read<'a, M: Message + Deserialize<'a>>(payload: &'a [u8]) -> Result<M, Undecoded> {
    postcard::from_bytes(payload).map_err(|_| Undecoded)
}

/// What a mounted service puts on the wire: the keys of the endpoints it
/// serves and of their responses. An image's key set is the union of its
/// services' keys, and a scenario requires the keys of the services it uses.
pub trait Service {
    const KEYS: &'static [Key];
    /// The keys of the endpoints it serves: no two services of an image
    /// serve the same one (the device's `image_keys!` checks it).
    const REQUESTS: &'static [Key];
}

/// Declares a module's messages: their paths, how they are used and the
/// module's `KEYS`.
///
/// ```ignore
/// messages! {
///     endpoint Take = "ethernet/take" => Taken<'a>;
///     topic Taken<'a> = "ethernet/taken";
///     stream Frames = "ethernet/frames" => Opened, Part<'a>;
///     topic Opened = "ethernet/opened";
///     topic Part<'a> = "ethernet/part";
/// }
/// ```
///
/// An endpoint, a stream and a topic name an existing type: an endpoint is a request
/// the host sends, a topic what the device answers it with, a stream an endpoint whose
/// answer opens it, with what each of its events is behind the answer. One that borrows
/// its octets names their lifetime, and an answer's is `'a`.
#[macro_export]
macro_rules! messages {
    ($(
        $(#[$meta:meta])* $kind:ident $name:ident $(<$life:lifetime>)? = $path:literal
        $(=> $response:ty $(, $event:ty)?)?;
    )*) => {
        $($crate::__message!(
            $(#[$meta])* $kind $name $(<$life>)? = $path $(=> $response $(, $event)?)?
        );)*

        /// The keys of this module's messages, in declaration order.
        pub const KEYS: &[$crate::Key] = &[$($crate::__key!($name $(<$life>)?),)*];
    };
}

#[macro_export]
#[doc(hidden)]
macro_rules! __key {
    ($name:ident) => {
        <$name as $crate::Message>::KEY
    };
    ($name:ident <$life:lifetime>) => {
        <$name<'static> as $crate::Message>::KEY
    };
}

#[macro_export]
#[doc(hidden)]
macro_rules! __message {
    (
        $(#[$meta:meta])* endpoint $name:ident $(<$life:lifetime>)? = $path:literal
        => $response:ty
    ) => {
        $crate::__message!($(#[$meta])* topic $name $(<$life>)? = $path);
        $(#[$meta])*
        impl $(<$life>)? $crate::Endpoint for $name $(<$life>)? {
            type Response<'a> = $response;
        }
    };
    (
        $(#[$meta:meta])* stream $name:ident $(<$life:lifetime>)? = $path:literal
        => $response:ty, $event:ty
    ) => {
        $crate::__message!(
            $(#[$meta])* endpoint $name $(<$life>)? = $path => $response
        );
        $(#[$meta])*
        impl $(<$life>)? $crate::Opens for $name $(<$life>)? {
            type Event<'a> = $event;
        }
    };
    ($(#[$meta:meta])* topic $name:ident $(<$life:lifetime>)? = $path:literal) => {
        $(#[$meta])*
        impl $(<$life>)? $crate::Message for $name $(<$life>)? {
            const PATH: &'static str = $path;
        }
    };
}

#[cfg(test)]
mod tests {
    use super::{Key, Message};

    /// A topic, declared through the crate's own paths.
    #[derive(
        Clone,
        Copy,
        Debug,
        Eq,
        PartialEq,
        serde::Serialize,
        serde::Deserialize,
        postcard_schema::Schema,
    )]
    struct Declared;

    crate::messages! {
        topic Declared = "test/declared";
    }

    #[test]
    fn a_topic_is_a_message_of_its_path() {
        assert_eq!(KEYS, [Declared::KEY]);
        assert_eq!(Declared::KEY, Key::of::<Declared>("test/declared"));
        assert_ne!(Declared::KEY, Key::of::<Declared>("test/other"));
    }

    #[test]
    fn a_key_s_number_takes_its_octets_least_significant_first() {
        assert_eq!(
            Key([1, 2, 0, 0, 0, 0, 0, 3]).to_u64(),
            0x0300_0000_0000_0201
        );
    }
}
