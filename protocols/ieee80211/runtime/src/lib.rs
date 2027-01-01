#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::let_underscore_untyped, clippy::wildcard_enum_match_arm)
)]

//! The Wi-Fi runtime: the pumps that carry the sans-IO cores' steps out on
//! the lower-MAC port. It decides nothing: a pump is a loop over its core's
//! steps, holding no machine of its own.
//!
//! [`installation::drive`] carries a step of the installation machine
//! (`oer-protocols-ieee80211-core-installation`) out, for every role.
//! [`data::wait`] and [`data::turn`] are a pass over the data engine
//! (`oer-protocols-ieee80211-core-datapath`). [`level::serve`] is the task of the data's level, over the lanes of its
//! roles ([`level::RolesLanes`]): [`station`] has a station's, [`access_point`] an access point's. [`radio::pass`] is the pass of a level that serves the radio's own, with the move that
//! is under way. [`controller::turn`] is the turn of the application's level: the one place that says in
//! which order the lanes are read. [`heard`] is the lane by which received frames go up to either's controller. [`curve`] is the task that
//! serves those that ask the curve's engine, and [`secret`] makes the secret of a network of its password.
//! [`station_alone`] and [`access_point_alone`] have the task of the controller for a program with one role.

pub mod access_point;
pub mod access_point_alone;
mod asks;
pub mod controller;
pub mod curve;
pub mod data;
pub mod handles;
pub mod heard;
pub mod installation;
pub mod level;
mod mover;
pub mod program;
pub mod radio;
pub mod secret;
pub mod station;
pub mod station_alone;
pub mod station_and_access_point;
mod turns;
