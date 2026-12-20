//! The analog bus as the bootstrap lends it: a device with two types, off
//! and on. The bootstrap's composition owns it, switches it on and lends
//! the on type to each of its users by `&mut`; no user switches it on, and
//! the bus switches off when the on type ends.

use crate::wait::BoundedWait;
use oer_portable_clock::Clock;

/// The analog bus, on, as its users take it: one field written to its end,
/// every wait of its commands a poll of `wait` under its deadline.
pub trait FieldBus {
    /// A field's value in its place.
    type Value: Copy;
    /// A write that did not end, with the byte it stopped at.
    type Fault;
    /// Write `value` to its end: the byte read, the field replaced, the byte
    /// written. Each of the write's waits is one use of `wait`
    /// ([`BootDeadline::poll`](crate::wait::BootDeadline::poll)), its bound
    /// counted from its own start, under the one deadline.
    ///
    /// # Errors
    ///
    /// A wait passed its bound or the deadline before the write ended.
    fn write_field<C: Clock + ?Sized>(
        &mut self,
        value: Self::Value,
        wait: BoundedWait<'_, '_, C>,
    ) -> Result<(), Self::Fault>;
}

/// The analog bus, off: the device the bootstrap's composition owns.
pub trait AnalogBus {
    /// A field's value in its place.
    type Value: Copy;
    /// A write that did not end.
    type Fault;
    /// The bus, on, while it is lent.
    type On<'a>: FieldBus<Value = Self::Value, Fault = Self::Fault>
    where
        Self: 'a;
    /// Switch the bus on; it switches off when the result ends.
    fn on(&mut self) -> Self::On<'_>;
}
