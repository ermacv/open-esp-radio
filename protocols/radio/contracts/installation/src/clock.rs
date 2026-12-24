//! A port's radio clock and its relation to the image's monotonic time.

use oer_portable_time_values::{Monotonic, Stamp};

/// A radio instant with the generation of its clock's relation to the
/// image's monotonic time.
///
/// A port's generation changes whenever that relation breaks (a wake from
/// sleep), so stamps of two generations do not compare.
pub type RadioStamp<D> = Stamp<D, Monotonic>;
