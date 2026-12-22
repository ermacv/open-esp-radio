//! What the family's application entry (`oer`) shares across its chips:
//! the boot's identity and the lowest permitted channel ([`boot`]), the
//! typed channel between an image's task groups ([`channel`]), the
//! network core's switchable
//! diagnostics ([`diagnostics`]). A chip's application
//! crate (`soc/<vendor>/<soc>/entry`) builds on them; `oer` re-exports what an image
//! uses.
#![expect(
    clippy::cast_possible_truncation,
    reason = "the pump, the entry and the images"
)]
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

pub mod boot;
pub mod channel;
pub mod diagnostics;
