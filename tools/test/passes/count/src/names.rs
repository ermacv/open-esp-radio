//! Who wrote a function, by its name.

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

/// Who wrote the function of `path`.
pub(crate) fn writer(path: &str) -> Writer {
    const AROUND: [&str; 7] = [
        "oer_protocols_ieee80211_testing_model",
        "oer_tools_test_passes_program",
        "oer_tools_test_passes_chip",
        "oer_tools_test_passes_bridge",
        "oer_tools_test_passes_station",
        "oer_tools_test_passes_access_point",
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

#[cfg(test)]
mod tests {
    use oer_analysis_profile::names::path;

    use super::*;

    #[test]
    fn a_function_is_its_own_packages() {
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
    }
}
