//! One connection against a peer whose every segment the test writes: the
//! rows of what a connection does with each event in each state.

mod bench;
mod closing;
mod listening;
mod living;
mod losing;
mod opening;
mod receiving;
mod sending;
mod strangers;
mod surroundings;
pub(super) mod troubled;
