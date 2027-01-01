//! Who wrote a function, by its name.

use oer_analysis_profile::names::path;

/// Who wrote a function.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Writer {
    /// What is counted.
    Ours,
    /// What stands around it in a case: the program's own, and the packages that its words name.
    Around,
    /// `core`, `alloc` and the compiler's: whoever called it.
    Language,
}

/// Who wrote the function of `path`, where the packages `around` stand around what is counted.
pub(crate) fn writer(path: &str, around: &[String]) -> Writer {
    let package = path.split("::").next().unwrap_or("");
    if around.iter().any(|of| of == package) {
        Writer::Around
    } else if package.starts_with("oer_") {
        Writer::Ours
    } else {
        Writer::Language
    }
}

/// Whether one of `functions`, by their demangled names, is of the package `package`.
pub(crate) fn has_one_of<'f>(functions: impl IntoIterator<Item = &'f str>, package: &str) -> bool {
    functions
        .into_iter()
        .any(|name| path(name).split("::").next() == Some(package))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program is known by a function of its own; that another's is made with one of its types is none.
    #[test]
    fn a_program_is_known_by_its_own_functions() {
        let functions = [
            "core::fmt::write",
            "<oer_a::says::Mark as oer_b::Says>::mark",
        ];
        assert!(has_one_of(functions, "oer_a"));
        assert!(!has_one_of(functions, "oer_b"));
        assert!(!has_one_of(["oer_b::run::<oer_a::Case>"], "oer_a"));
    }

    #[test]
    fn a_function_is_its_own_packages() {
        let around = ["oer_protocols_ieee80211_testing_model".to_owned()];
        for (name, expected, by) in [
            (
                "oer_a::engine::Engine<oer_protocols_ieee80211_testing_model::Port, 4>::intake",
                "oer_a::engine::Engine::intake",
                Writer::Ours,
            ),
            (
                "<oer_a::engine::part::Part<P, fn(u8) -> u8> as oer_a::Parts<Q>>::look",
                "oer_a::engine::part::Part::look",
                Writer::Ours,
            ),
            (
                "<(oer_a::part::Part<P, 2>, oer_a::group::Group<P>) as oer_a::Parts<P>>::look",
                "oer_a::part::Part::look",
                Writer::Ours,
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
            assert_eq!(writer(expected, &around), by, "{expected}");
        }
    }
}
