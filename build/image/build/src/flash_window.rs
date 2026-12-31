//! What an image's program has of the flash's window, in `[package.metadata.open-radio]`:
//! `flash-window = "open"` leaves it the whole window. The program lies in the PSRAM and has
//! nothing there, so without the key the window is closed to it on every hart
//! (`oer_build_chip_facts::Pma`). A probe that measures the window asks for it, and nothing else.

use oer_build_chip_facts::FlashWindow;
use serde_json::Value;

use crate::Result;

pub(crate) const KEY: &str = "flash-window";

/// What `package` declares: closed where it says nothing.
///
/// # Errors
///
/// The key says anything but `open`, or `package` is no probe.
pub(crate) fn read(package: &str, declared: Option<&Value>) -> Result<FlashWindow> {
    let Some(value) = declared else {
        return Ok(FlashWindow::Closed);
    };
    if !package.starts_with(crate::probe::PROBE_PACKAGE_PREFIX) {
        return Err(format!("{package}: `{KEY}` is for a package of hil/probes alone").into());
    }
    match value.as_str().and_then(FlashWindow::named) {
        Some(FlashWindow::Open) => Ok(FlashWindow::Open),
        Some(FlashWindow::Closed) | None => Err(format!(
            "{package}: `{KEY}` says `{}` or is left out, and not {value}",
            FlashWindow::Open.name()
        )
        .into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_probe_alone_opens_the_flash_s_window_to_its_program() {
        let open = serde_json::json!("open");
        let probe = "oer-hil-probes-chip-flash";
        assert_eq!(read(probe, Some(&open)).unwrap(), FlashWindow::Open);
        assert_eq!(read(probe, None).unwrap(), FlashWindow::Closed);
        for image in ["oer-hil-images-station", "oer-examples-station"] {
            let refused = read(image, Some(&open)).expect_err("no probe").to_string();
            assert!(refused.contains("hil/probes alone"), "{refused}");
            assert_eq!(read(image, None).unwrap(), FlashWindow::Closed);
        }
        for wrong in [serde_json::json!("closed"), serde_json::json!(true)] {
            assert!(read(probe, Some(&wrong)).is_err());
        }
    }
}
