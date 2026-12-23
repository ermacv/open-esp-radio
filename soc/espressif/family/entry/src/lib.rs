//! What the family's application entry (`oer`) shares across its chips:
//! the boot's identity and the lowest permitted channel ([`boot`]), the
//! typed channel between an image's task groups ([`channel`]). A chip's
//! application crate (`soc/<vendor>/<soc>/entry`) builds on them; `oer`
//! re-exports what an image uses.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod boot;
pub mod channel;
