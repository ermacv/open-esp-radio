#![expect(
    clippy::fn_params_excessive_bools,
    reason = "the PHY's procedures as programs"
)]
#![cfg_attr(
    test,
    expect(
        clippy::struct_excessive_bools,
        reason = "the PHY's procedures as programs"
    )
)]
//! PHY analog and PBus operations over chip-owned register ports.
#![expect(
    clippy::cast_possible_truncation,
    reason = "the PHY's procedures as programs"
)]
#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::disallowed_types,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        clippy::panic_in_result_fn,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

#[cfg(test)]
extern crate std;

pub mod analog_i2c;
pub mod i2c;
pub mod serial;
pub mod pbus {
    //! PBus mode and completion sequencing. SOURCE: ROM_REV0_PHY_PBUS.

    /// Owned PBus register atoms.
    pub trait PbusAccess {
        fn set_work_mode(&mut self, enabled: bool);
        fn set_debug_mode(&mut self, enabled: bool);
    }

    /// Work mode's semantic observation, supplied by the same PHY context.
    pub trait PbusContext: PbusAccess {
        fn wifi_baseband_enabled(&self) -> bool;
    }

    /// Clear work mode before setting debug mode, preserving both fresh writes.
    pub fn configure_debug_mode(registers: &mut impl PbusAccess) {
        registers.set_work_mode(false);
        registers.set_debug_mode(true);
    }

    /// Publish both mode writes before observing whether the caller must settle.
    pub fn configure_work_mode(registers: &mut impl PbusContext) -> bool {
        registers.set_debug_mode(false);
        registers.set_work_mode(true);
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
            fn set_work_mode(&mut self, enabled: bool) {
                self.events.borrow_mut().push(Edge::Work(enabled));
            }
            fn set_debug_mode(&mut self, enabled: bool) {
                self.events.borrow_mut().push(Edge::Debug(enabled));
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
