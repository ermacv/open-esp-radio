#![forbid(unsafe_code)]

//! The host's end of what the HIL images with a network have in common (`hil/echo`): its echoes, its measurements of the
//! link, and what a hart did for a frame.

pub mod found;
pub mod groups;
pub mod hart;
pub mod link;
pub mod traffic;
