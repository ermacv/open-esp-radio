#![cfg_attr(
    test,
    allow(
        clippy::multiple_unsafe_ops_per_block,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
// Exercise the exact platform scanner without an ESP target or a shadow model.
#[path = "../../../../soc/espressif/family/platform/runtime/src/stacks/watermark.rs"]
mod watermark;
