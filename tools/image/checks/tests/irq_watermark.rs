#![cfg_attr(test, allow(clippy::multiple_unsafe_ops_per_block))]
// Exercise the exact platform scanner without an ESP target or a shadow model.
#[path = "../../../../chips/family/platform/runtime/src/stacks/watermark.rs"]
mod watermark;
