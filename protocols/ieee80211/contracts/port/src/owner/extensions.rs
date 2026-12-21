//! The A-MPDU values of a station's data.
//!
//! - [`AmpduRate`]: a rate the backend aggregates at, which an A-MPDU
//!   publication takes ([`AggregatePpdu`](crate::AggregatePpdu)) and only
//!   [`RadioPort::ampdu_rate`](crate::RadioPort::ampdu_rate) checks.

use super::PortRate;

/// A rate the backend aggregates at, checked by
/// [`RadioPort::ampdu_rate`](crate::RadioPort::ampdu_rate).
#[derive(Debug)]
pub struct AmpduRate<'p, K>(PortRate<'p, K>);
impl<K> Copy for AmpduRate<'_, K> {}
impl<K> Clone for AmpduRate<'_, K> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<'p, K> AmpduRate<'p, K> {
    /// A rate a port's arena checked; nothing outside this crate mints one.
    pub(crate) const fn checked(rate: PortRate<'p, K>) -> Self {
        Self(rate)
    }

    /// The rate.
    pub const fn rate(&self) -> &PortRate<'p, K> {
        &self.0
    }
}
