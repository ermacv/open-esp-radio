//! Whose work a function of an image is, by its path: the engine's, the driver's, the bridge's, the network's, the platform's
//! or the program's.

#![forbid(unsafe_code)]

/// Where the executor waits for an interrupt.
const WAIT: &str = "oer_soc_espressif_family_platform_executor::executor::wait_for_work";

/// What a hart does in a function that is somebody's.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Owner {
    /// It waits for an interrupt: no work.
    Wait,
    Of(Group),
}

/// Who has the function of `path`; none of what is used by several, whose caller has it.
pub fn owner(path: &str) -> Option<Owner> {
    if path == WAIT {
        Some(Owner::Wait)
    } else {
        group(path).map(Owner::Of)
    }
}

/// Whose work a function is.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Group {
    /// The data engine's, and its protocol's.
    Engine,
    /// The driver's, with the block, the ring's order, the book, the blocks and the interrupt's entry.
    Driver,
    /// The bridge's between the engine and the network.
    Bridge,
    /// The network's: its core and its service.
    Network,
    /// The platform's: the executor with its timer, and the runtime.
    Platform,
    /// The program's: a HIL image's and its agent's, and the link's to its host.
    Program,
}

/// The group of the function of `path`; none of what is used by several, whose caller has it.
pub fn group(path: &str) -> Option<Group> {
    let of = |beginnings: &[&str]| beginnings.iter().any(|of| path.starts_with(of));
    if of(&["oer_soc_espressif_family_platform_"]) {
        Some(Group::Platform)
    } else if of(&[
        "oer_soc_",
        "oer_ip_",
        // What every port keeps, on the port's side.
        "oer_protocols_ieee80211_transmit_book",
    ]) {
        Some(Group::Driver)
    } else if of(&["oer_protocols_bridges_"]) {
        Some(Group::Bridge)
    } else if of(&[
        "oer_protocols_network_core",
        "oer_protocols_network_runtime",
        "oer_protocols_network_wire",
    ]) {
        Some(Group::Network)
    } else if of(&["oer_protocols_network_"]) {
        // A contract is of whoever uses it.
        None
    } else if of(&["oer_hil_", "oer_protocols_hil_", "oer_protocols_host_link_"]) {
        Some(Group::Program)
    } else if of(&["oer_protocols_"]) {
        Some(Group::Engine)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_several_use_is_of_whoever_called_it() {
        for (path, of) in [
            (
                "oer_protocols_ieee80211_transmit_book::Book::take",
                Some(Group::Driver),
            ),
            (
                "oer_ip_espressif_wifi_mac_block::receive::RxRing::service",
                Some(Group::Driver),
            ),
            (
                "oer_protocols_ieee80211_core_datapath::engine::Engine::intake",
                Some(Group::Engine),
            ),
            (
                "oer_protocols_bridges_ieee80211_ethernet::radio::Radio::grant",
                Some(Group::Bridge),
            ),
            (
                "oer_protocols_network_core::machine::Core::input_view",
                Some(Group::Network),
            ),
            (
                "oer_protocols_network_contracts_ethernet::slot::Slot::filled",
                None,
            ),
            (
                "oer_soc_espressif_family_platform_executor::own::Served::settle",
                Some(Group::Platform),
            ),
            (
                "oer_protocols_host_link_device::link::Link::serve",
                Some(Group::Program),
            ),
            ("oer_portable_memory_hand_over::queue::take", None),
            ("core::ptr::read_volatile", None),
        ] {
            assert_eq!(group(path), of, "{path}");
        }
    }

    #[test]
    fn the_wait_for_an_interrupt_is_no_work_of_the_platforms() {
        assert_eq!(owner(WAIT), Some(Owner::Wait));
        assert_eq!(
            owner("oer_soc_espressif_family_platform_executor::executor::Executor::run"),
            Some(Owner::Of(Group::Platform))
        );
        assert_eq!(owner("memcpy"), None);
    }
}
