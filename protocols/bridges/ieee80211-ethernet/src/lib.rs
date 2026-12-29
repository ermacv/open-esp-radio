#![no_std]
#![forbid(unsafe_code)]

//! The bridge between an Ethernet network and the IEEE 802.11 data engine: neither knows the
//! other, and this crate has an end for each.
//!
//! [`Radio`] is the network as the engine sees it, on the radio's level; [`Port`] is the engine as
//! the network sees it, a port that lends its buffers, on the application's. Between them lie
//! [`Lanes`], whose place the composition gives. [`Both`] joins the [`Radio`]s of a station and an access
//! point on one radio. [`qos`] says which user priority a packet has.

#[cfg(all(test, feature = "loom"))]
extern crate std;

mod both;
mod lanes;
mod port;
pub mod qos;
mod radio;

pub use both::{Both, RadioEnd};
pub use lanes::{Ends, Interface, Lanes, Marks, Places};
pub use port::{Kept, Port};
pub use radio::{Counted, Radio};

#[cfg(all(test, feature = "loom"))]
mod tests;

/// MEASURE: how long a unit lies in the lane, in cycles of two harts whose counters stand apart by a constant.
pub mod measure {
    use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
    static STAMPS: [AtomicU32; 16] = [const { AtomicU32::new(0) }; 16];
    static GIVEN: AtomicU32 = AtomicU32::new(0);
    static TAKEN: AtomicU32 = AtomicU32::new(0);
    static BASE: AtomicU32 = AtomicU32::new(0);
    static LEAST: AtomicU32 = AtomicU32::new(0);
    static MOST: AtomicU32 = AtomicU32::new(0);
    static SUM: AtomicU32 = AtomicU32::new(0);
    static COUNT: AtomicU32 = AtomicU32::new(0);
    fn now() -> u32 {
        #[cfg(target_arch = "riscv32")]
        return oer_portable_machine_riscv::cycle32().count();
        #[cfg(not(target_arch = "riscv32"))]
        0
    }
    pub fn given() {
        let at = GIVEN.fetch_add(1, Relaxed) as usize % 16;
        if let Some(stamp) = STAMPS.get(at) {
            stamp.store(now(), Relaxed);
        }
    }
    pub fn taken() {
        let at = TAKEN.fetch_add(1, Relaxed) as usize % 16;
        let Some(stamp) = STAMPS.get(at) else { return };
        let apart = now().wrapping_sub(stamp.load(Relaxed));
        if COUNT.fetch_add(1, Relaxed) == 0 {
            BASE.store(apart, Relaxed);
            LEAST.store(1 << 31, Relaxed);
            MOST.store(1 << 31, Relaxed);
            SUM.store(0, Relaxed);
        }
        // Around the first, which is the middle.
        let from = apart.wrapping_sub(BASE.load(Relaxed)).wrapping_add(1 << 31);
        LEAST.fetch_min(from, Relaxed);
        MOST.fetch_max(from, Relaxed);
        SUM.fetch_add((from.wrapping_sub((1 << 31) - (1 << 24))) / 1024, Relaxed);
    }
    /// The mean and the longest over the least, in microseconds.
    pub fn take() -> (u32, u32) {
        let count = COUNT.swap(0, Relaxed).max(1);
        let least = LEAST.load(Relaxed);
        let mean = (SUM.load(Relaxed) / count)
            .wrapping_mul(1024)
            .wrapping_add((1 << 31) - (1 << 24));
        (
            mean.wrapping_sub(least) as i32 as u32 / 320,
            MOST.load(Relaxed).wrapping_sub(least) / 320,
        )
    }
}
