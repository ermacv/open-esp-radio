#![cfg_attr(target_arch = "riscv32", no_std)]
#![forbid(unsafe_code)]

//! What the HIL images of a Wi-Fi station are made of. A start alone names the chip: that of one hart is here, for
//! the images on one, and what every start gives the radio.

pub mod commands;
pub mod echo;
#[cfg(all(target_arch = "riscv32", feature = "one-hart"))]
pub mod one_hart {
    //! What the images on one hart begin with.
    pub mod start;
}
/// MEASURE: what the network drops of what came.
pub mod full {
    use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
    use oer::network::core::NetEvent;

    static DROPPED: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

    /// The two counts.
    pub fn read() -> [u32; 2] {
        DROPPED.each_ref().map(|count| count.load(Relaxed))
    }

    /// The sink of the core's drops.
    pub struct Counts;
    impl oer_portable_records_contracts_events::EventSink<NetEvent> for Counts {
        fn event(&mut self, event: NetEvent) {
            let at = match event {
                NetEvent::ReceiveFull => 0,
                NetEvent::NoBlock => 1,
                _ => return,
            };
            if let Some(count) = DROPPED.get(at) {
                count.store(count.load(Relaxed).wrapping_add(1), Relaxed);
            }
        }
    }
    impl oer_portable_records_contracts_events::EventSink<oer::network::runtime::ServiceEvent>
        for Counts
    {
        const ENABLED: bool = false;
        fn event(&mut self, _: oer::network::runtime::ServiceEvent) {}
    }
}
pub mod place;
pub mod services;
pub mod settings;
pub mod speed;
pub mod stands;
