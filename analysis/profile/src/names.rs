//! Functions by their names: the path without what a generic was made with, whose work it is, and the end of the path that
//! a table has room for.

/// Whose work a function is.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Group {
    /// The data engine's, and its protocol's.
    Engine,
    /// The driver's, with the block, the ring's order, the book, the HAL and the interrupt's entry.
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
    } else if of(&["oer_soc_", "oer_ip_"]) {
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

/// `text` without its generic arguments.
fn bare(text: &str) -> String {
    let mut out = String::new();
    let mut depth = 0_usize;
    let mut before = ' ';
    for letter in text.chars() {
        match letter {
            '<' => depth = depth.saturating_add(1),
            '>' if before != '-' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(letter),
            _ => {}
        }
        before = letter;
    }
    out
}

/// Where the `<` that begins `text` ends, and where its ` as ` lies, if it has one.
fn of_brackets(text: &str) -> (usize, Option<usize>) {
    let (mut depth, mut before, mut cut) = (0_usize, ' ', None);
    for (at, letter) in text.char_indices() {
        match letter {
            '<' => depth = depth.saturating_add(1),
            '>' if before != '-' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return (at, cut);
                }
            }
            ' ' if depth == 1
                && cut.is_none()
                && text.get(at..).is_some_and(|rest| rest.starts_with(" as ")) =>
            {
                cut = Some(at);
            }
            _ => {}
        }
        before = letter;
    }
    (text.len(), cut)
}

/// The path of a demangled name without generic arguments; `<X as T>::f` and `<X>::f` are X's `f`.
pub fn path(name: &str) -> String {
    if !name.starts_with('<') {
        return bare(name);
    }
    let (end, cut) = of_brackets(name);
    let of = name.get(1..cut.unwrap_or(end)).unwrap_or("");
    // Of a tuple the first: who implements a trait for several of its own names one of them.
    let of = of.trim_start_matches(['&', '(']).trim_end_matches(')');
    let of = of.trim_start_matches("mut ").trim_start_matches("impl ");
    let behind = bare(name.get(end.saturating_add(1)..).unwrap_or(""));
    let first = path(of);
    format!("{}{behind}", first.split(',').next().unwrap_or(""))
}

/// The last three names of `path`, without the numbers of its `impl` blocks; a closure is its
/// function's.
pub fn short(path: &str) -> String {
    let parts: Vec<&str> = path
        .split("::")
        .filter(|part| !part.is_empty() && !part.starts_with('{'))
        .collect();
    let from = parts.len().saturating_sub(3);
    parts.get(from..).unwrap_or_default().join("::")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_several_use_is_of_whoever_called_it() {
        for (path, of) in [
            (
                "oer_soc_espressif_family_radio_ieee80211_transmit_book::Book::take",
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
    fn a_name_is_its_types_path_and_function() {
        for (name, expected) in [
            (
                "oer_a::engine::Engine<oer_protocols_ieee80211_testing_model::Port, 4>::intake",
                "oer_a::engine::Engine::intake",
            ),
            (
                "<oer_a::engine::part::Part<P, fn(u8) -> u8> as oer_a::Parts<Q>>::look",
                "oer_a::engine::part::Part::look",
            ),
            (
                "<(oer_a::part::Part<P, 2>, oer_a::group::Group<P>) as oer_a::Parts<P>>::look",
                "oer_a::part::Part::look",
            ),
            (
                "<&mut oer_protocols_ieee80211_testing_model::ModelPort<L> as oer_b::TxPort>::queue",
                "oer_protocols_ieee80211_testing_model::ModelPort::queue",
            ),
            (
                "<core::slice::iter::Iter<oer_a::Line> as core::iter::Iterator>::next",
                "core::slice::iter::Iter::next",
            ),
        ] {
            assert_eq!(path(name), expected);
        }
        assert_eq!(
            short("oer_a::engine::{impl#3}::intake::{closure#0}"),
            "oer_a::engine::intake"
        );
    }
}
