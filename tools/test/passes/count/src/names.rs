//! Functions by their names: the path without what a generic was made with, who wrote it, and the
//! end of the path that a table has room for.

/// Who wrote a function.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Writer {
    /// The engine and what it stands on.
    Engine,
    /// The model of the port, the network and the frames of the cases.
    Around,
    /// `core`, `alloc` and the compiler's: whoever called it.
    Language,
}

/// Whose work an instruction over the chip's port is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Group {
    /// The data engine's, and its protocol's.
    Engine,
    /// The driver's, with the block, the ring's order, the book, the HAL and the interrupt's entry.
    Driver,
    /// The bridge's between the engine and the network.
    Bridge,
    /// The network's: its core and its service.
    Network,
}

/// The group of the function of `path`; none of what is used by both, whose caller has it.
pub(crate) fn group(path: &str) -> Option<Group> {
    if path.starts_with("oer_soc_") || path.starts_with("oer_ip_") {
        Some(Group::Driver)
    } else if path.starts_with("oer_protocols_bridges_") {
        Some(Group::Bridge)
    } else if ["core", "runtime", "wire"].iter().any(|part| {
        let of = path.strip_prefix("oer_protocols_network_");
        of.is_some_and(|of| of.starts_with(part))
    }) {
        Some(Group::Network)
    } else if path.starts_with("oer_protocols_network_") {
        // A contract is of whoever uses it.
        None
    } else if path.starts_with("oer_protocols_") {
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
pub(crate) fn path(name: &str) -> String {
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

/// Who wrote the function of `path`.
pub(crate) fn writer(path: &str) -> Writer {
    const AROUND: [&str; 6] = [
        "oer_protocols_ieee80211_testing_model",
        "oer_tools_test_passes_program",
        "oer_tools_test_passes_chip",
        "oer_tools_test_passes_bridge",
        "oer_tools_test_passes_station",
        "emballoc",
    ];
    let package = path.split("::").next().unwrap_or("");
    if AROUND.contains(&package) {
        Writer::Around
    } else if package.starts_with("oer_") {
        Writer::Engine
    } else {
        Writer::Language
    }
}

/// The last three names of `path`, without the numbers of its `impl` blocks; a closure is its
/// function's.
pub(crate) fn short(path: &str) -> String {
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
    fn what_both_use_is_of_whoever_called_it() {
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
            ("oer_portable_memory_hand_over::queue::take", None),
            ("core::ptr::read_volatile", None),
        ] {
            assert_eq!(group(path), of, "{path}");
        }
    }

    #[test]
    fn a_name_is_its_types_path_and_function() {
        for (name, expected, by) in [
            (
                "oer_a::engine::Engine<oer_protocols_ieee80211_testing_model::Port, 4>::intake",
                "oer_a::engine::Engine::intake",
                Writer::Engine,
            ),
            (
                "<oer_a::engine::part::Part<P, fn(u8) -> u8> as oer_a::Parts<Q>>::look",
                "oer_a::engine::part::Part::look",
                Writer::Engine,
            ),
            (
                "<(oer_a::part::Part<P, 2>, oer_a::group::Group<P>) as oer_a::Parts<P>>::look",
                "oer_a::part::Part::look",
                Writer::Engine,
            ),
            (
                "<&mut oer_protocols_ieee80211_testing_model::ModelPort<L> as oer_b::TxPort>::queue",
                "oer_protocols_ieee80211_testing_model::ModelPort::queue",
                Writer::Around,
            ),
            (
                "<core::slice::iter::Iter<oer_a::Line> as core::iter::Iterator>::next",
                "core::slice::iter::Iter::next",
                Writer::Language,
            ),
        ] {
            assert_eq!(path(name), expected);
            assert_eq!(writer(expected), by, "{expected}");
        }
        assert_eq!(
            short("oer_a::engine::{impl#3}::intake::{closure#0}"),
            "oer_a::engine::intake"
        );
    }
}
