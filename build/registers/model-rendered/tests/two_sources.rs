//! A second source of `RADIO0`, served by its handler's part.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/two_sources.rs"));
}
use pac::*;

#[test]
fn a_part_of_several_sources_names_them_all_and_no_single_one() {
    assert_eq!(
        <radio::Irq as oer_portable_machine_mmio::InterruptSources>::SOURCES,
        [0, 3].map(oer_portable_machine_mmio::SourceNumber::new)
    );
}
