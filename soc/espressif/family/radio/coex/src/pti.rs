//! The coexistence event priority table every supported Espressif chip
//! shares.
//!
//! No code of this tree changes the table: every protocol programs its own
//! MAC priority fields from the vendor's values.
//! A priority is a request to the hardware arbiter, never a grant.

use oer_portable_values_bounded::Index;

/// Number of coexistence events, event zero included.
pub const COEX_EVENT_COUNT: usize = 49;

macro_rules! priorities {
    ($($value:literal),+ $(,)?) => {
        [$(CoexPti(Index::constant::<$value>())),+]
    };
}

/// Complete `coex_pti_tab` of esp-coex-lib
/// `fa152b3b6b2e3c5e3a57e55fcf4b005a4e28cef9`, `coexist_core.o` section
/// `.dram1.2`, 49 bytes. The bytes are equal in the pinned
/// `esp32s31/libcoexist.a` sha256
/// `01c1b4f2b86cbc3024a2b51f3f104ea7937fc721a4ee57b53146fea6608836bb`
/// (`soc/espressif/esp32s31/vendor/artifacts.toml`) and the ESP32-C5
/// `esp32c5/libcoexist.a` sha256
/// (esp-coex-lib `c758e7b56e0fa22177a0539796e1df59978dc322`)
/// `de883d649e4e2e9407a6ab0dc28d5d2aa4cd8d30d0071abfe5a9183348ceb627`.
/// Index is the event number.
/// Events 1, 3, 10 and 15 are the cold Wi-Fi MAC priorities (5, 7, 3 and 1);
/// event 48 is the PHY grant-protect request (15).
///
/// An event known at run time is an `Index<COEX_EVENT_COUNT>`, which reads the table; one known at
/// the build is [`priority`]'s.
pub const PRIORITIES: [CoexPti; COEX_EVENT_COUNT] = priorities![
    0x0a, 0x05, 0x07, 0x07, 0x0a, 0x01, 0x01, 0x01, 0x01, 0x07, 0x03, 0x02, 0x01, 0x01, 0x01, 0x01,
    0x04, 0x09, 0x04, 0x04, 0x09, 0x04, 0x09, 0x04, 0x04, 0x05, 0x05, 0x05, 0x05, 0x04, 0x04, 0x04,
    0x04, 0x02, 0x02, 0x02, 0x0f, 0x0a, 0x04, 0x0e, 0x00, 0x0c, 0x08, 0x03, 0x01, 0x0a, 0x0a, 0x0f,
    0x0f,
];

/// The vendor's priority of event `EVENT`, at the build. A number that no event has does not build:
///
/// ```compile_fail,E0080
/// let priority = oer_soc_espressif_family_radio_coex::priority::<49>();
/// # let _ = priority;
/// ```
pub const fn priority<const EVENT: usize>() -> CoexPti {
    const {
        match PRIORITIES.split_at_checked(EVENT) {
            Some((_, [priority, ..])) => *priority,
            _ => panic!("no coexistence event has this number"),
        }
    }
}

/// One four-bit coexistence priority, the shared-table domain every
/// supported chip's MAC PTI fields accept.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct CoexPti(Index<16>);

impl CoexPti {
    /// The priority as a number below sixteen, for a field that holds every
    /// one.
    pub const fn index(self) -> Index<16> {
        self.0
    }
}

#[cfg(test)]
mod tests;
