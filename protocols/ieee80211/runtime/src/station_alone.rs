//! A radio with a station alone, as the two tasks of a program that has one.
//!
//! [`level`] is the task of the radio's level: a pass over the port, the engine and the lanes, and the wait
//! for the next one. [`application`] is the task that has the radio's controller, on the application's
//! level, and what an application asks it by.
//!
//! **One installation behind the other.** The lanes lie in places of the program, which are split once in
//! its life, so their ends and tickets outlive an installation. A stop of the application's brings each
//! ticket home: the controller gives them back as it retires ([`AtRest`](application::AtRest)), the radio's
//! level has its units' in its desk. The next installation begins with all of them. What makes it is its
//! level's: the radio's installs its port anew and lends the first block, which the controller waits for.

pub mod application;
pub mod chains;
pub mod level;
