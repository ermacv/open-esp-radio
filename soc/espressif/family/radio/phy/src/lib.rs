//! PHY analog and PBus operations over chip-owned register ports.
#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

pub mod analog_i2c;
pub mod pbus {
    //! PBus mode and completion sequencing. SOURCE: ROM_REV0_PHY_PBUS.

    /// Owned PBus register atoms.
    pub trait PbusAccess {
        fn enable_work_mode(&mut self);
        fn disable_work_mode(&mut self);
        fn enable_debug_mode(&mut self);
        fn disable_debug_mode(&mut self);
    }

    /// Work mode's semantic observation, supplied by the same PHY context.
    pub trait PbusContext: PbusAccess {
        fn wifi_baseband_enabled(&self) -> bool;
    }

    /// Clear work mode before setting debug mode, preserving both fresh writes.
    pub fn configure_debug_mode(registers: &mut impl PbusAccess) {
        registers.disable_work_mode();
        registers.enable_debug_mode();
    }

    /// Publish both mode writes before observing whether the caller must settle.
    pub fn configure_work_mode(registers: &mut impl PbusContext) -> bool {
        registers.disable_debug_mode();
        registers.enable_work_mode();
        registers.wifi_baseband_enabled()
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::{cell::RefCell, vec::Vec};

        #[derive(Debug, PartialEq)]
        enum Edge {
            Work(bool),
            Debug(bool),
            Wifi,
        }
        struct Port {
            events: RefCell<Vec<Edge>>,
            enabled: bool,
        }
        impl PbusAccess for Port {
            fn enable_work_mode(&mut self) {
                self.events.borrow_mut().push(Edge::Work(true));
            }
            fn disable_work_mode(&mut self) {
                self.events.borrow_mut().push(Edge::Work(false));
            }
            fn enable_debug_mode(&mut self) {
                self.events.borrow_mut().push(Edge::Debug(true));
            }
            fn disable_debug_mode(&mut self) {
                self.events.borrow_mut().push(Edge::Debug(false));
            }
        }
        impl PbusContext for Port {
            fn wifi_baseband_enabled(&self) -> bool {
                self.events.borrow_mut().push(Edge::Wifi);
                self.enabled
            }
        }
        #[test]
        fn mode_writes_precede_the_same_single_semantic_observation() {
            for enabled in [false, true] {
                let mut port = Port {
                    events: RefCell::new(Vec::new()),
                    enabled,
                };
                configure_debug_mode(&mut port);
                assert_eq!(configure_work_mode(&mut port), enabled);
                assert_eq!(
                    *port.events.borrow(),
                    [
                        Edge::Work(false),
                        Edge::Debug(true),
                        Edge::Debug(false),
                        Edge::Work(true),
                        Edge::Wifi
                    ]
                );
            }
        }
    }
}
