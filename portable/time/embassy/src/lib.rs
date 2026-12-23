#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

//! The image's monotonic time on the `embassy-time` driver.
//!
//! [`EmbassyClock`] implements [`oer_portable_time_contracts_clock::Clock`] and [`oer_portable_time_contracts_clock::Timer`]
//! over the one time driver the final image links, and [`now_micros`] reads
//! the same time for owners that take a plain function, such as a trace
//! record stamp. The resolution is the driver's tick; instants
//! convert through `embassy_time::Instant::as_micros`, so any tick rate is
//! accepted.
//!
//! The image's time is the driver's time plus [`CLOCK_EPOCH_OFFSET`]: the
//! driver's zero reads as 2^31 µs, so code at the boundary with 32-bit
//! hardware counters meets the wrap at once.

use core::{
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};
use oer_portable_time_contracts_clock::{CLOCK_EPOCH_OFFSET, Clock, Timer};
use oer_portable_time_values::Instant;

/// An owned, movable timer wait for manually polled driver operations.
pub struct WaitUntil {
    timer: Option<embassy_time::Timer>,
    elapsed: bool,
}

impl WaitUntil {
    pub fn new(deadline: Instant) -> Self {
        let Some(deadline) = driver_micros(deadline) else {
            return Self {
                timer: None,
                elapsed: true,
            };
        };
        match embassy_time::Instant::try_from_micros(deadline) {
            Some(deadline) if deadline <= embassy_time::Instant::now() => Self {
                timer: None,
                elapsed: true,
            },
            Some(deadline) => Self {
                timer: Some(embassy_time::Timer::at(deadline)),
                elapsed: false,
            },
            None => Self {
                timer: None,
                elapsed: false,
            },
        }
    }
}

impl Future for WaitUntil {
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        if this.elapsed {
            return Poll::Ready(());
        }
        match this.timer.as_mut() {
            Some(timer) => Pin::new(timer).poll(cx),
            None => Poll::Pending,
        }
    }
}

/// The image's monotonic time in microseconds: the driver's time plus
/// [`CLOCK_EPOCH_OFFSET`].
pub fn now_micros() -> u64 {
    image_micros(embassy_time::Instant::now().as_micros())
}

/// The image's microseconds for the driver's. The sum reaches the end of
/// `u64` only after some 584 000 years of uptime; it saturates there so
/// that time never decreases.
const fn image_micros(driver_micros: u64) -> u64 {
    driver_micros.saturating_add(CLOCK_EPOCH_OFFSET.as_micros())
}

/// The driver's microseconds for an image instant, `None` before the
/// driver's epoch: such an instant has already passed.
const fn driver_micros(image: Instant) -> Option<u64> {
    image
        .as_micros()
        .checked_sub(CLOCK_EPOCH_OFFSET.as_micros())
}

/// The `embassy-time` driver as the image's [`Clock`] and [`Timer`].
#[derive(Clone, Copy, Debug, Default)]
pub struct EmbassyClock;

impl Clock for EmbassyClock {
    fn now(&self) -> Instant {
        Instant::from_micros(now_micros())
    }
}

impl Timer for EmbassyClock {
    async fn wait_until(&self, deadline: Instant) {
        WaitUntil::new(deadline).await;
    }
}

#[cfg(test)]
mod tests;
