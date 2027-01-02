//! Where the pinned ESP-IDF trees and their tools lie on this computer.

use oer_host_os_files::{
    Result,
    xdg::{Base, overridable_in},
};
use std::{ffi::OsString, path::PathBuf};

/// Overrides the cache's directory.
const CACHE_ENV: &str = "OER_IDF_CACHE";

/// The variables that place [`cache`], in the order it reads them.
pub const CACHE_VARIABLES: [&str; 3] = [CACHE_ENV, Base::Cache.variable(), "HOME"];

/// The host-wide cache of ESP-IDF trees and tools (OpenOCD included).
pub fn cache() -> Result<PathBuf> {
    cache_in(|name| std::env::var_os(name))
}

fn cache_in(variable: impl Fn(&str) -> Option<OsString>) -> Result<PathBuf> {
    overridable_in(CACHE_ENV, Base::Cache, "esp-idf", variable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_variable_named_as_placing_the_cache_moves_it() {
        for name in CACHE_VARIABLES {
            let moved = cache_in(|asked| (asked == name).then(|| "/moved".into())).unwrap();
            assert!(moved.starts_with("/moved"), "{name}");
        }
    }
}
