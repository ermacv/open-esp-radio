//! Which hart runs the staged boot. ROM releases a core other than hart 0 only
//! through an explicit boot address. SOURCE: pinned S31 rev0 ROM
//! normal_boot @0x2f801790 and main @0x2f804652. A stale address can hand it to the
//! bootstrap or the runtime, so both entries admit only the boot hart and stop
//! any other before it touches memory. A secondary hart enters only through
//! its own generated entry (`handoff::SecondaryEntry`), which the runtime's
//! launch writes to its boot word.
//!
//! SOURCE: soc/espressif/esp32s31/facts/README.md#secondary-hart-launch-and-containment.

/// The bootstrap's admitted boot hart. Every facts-generated layout const-checks
/// this value against its boot-hart fact; a disagreement fails compilation.
/// The bootstrap takes `OnHart::<BOOT_HART>` of the running hart, whose parameter's type it has, while runtime entry
/// uses the same checked fact through its generated `BOOT_HART`.
pub const BOOT_HART: u8 = 0;
