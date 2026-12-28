#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::let_underscore_untyped))]

//! Espressif IEEE 802.11 transmit policy data.
//!
//! The portable algorithms above the lower-MAC port
//! (`oer-protocols-ieee80211-core-upper-mac`, `oer-protocols-ieee80211-wire`) take the
//! controller of a peer's rates, limits and estimates as parameters. This package holds the values the
//! Espressif stack uses, recovered from the pinned vendor libraries with
//! their provenance, for every chip of the family that runs that policy:
//!
//! - [`rate_schedule`]: the `libpp.a` rate-schedule arenas, their record
//!   walk and the rate-to-record maps;
//! - [`rate_control`]: the per-association rate control over those
//!   schedules, its selection and adaptation, as values;
//! - [`rate_code`]: the `wifi_phy_rate_t` codes of those records as portable
//!   rates;
//! - [`retry_ladder`]: the ordinary-MPDU retry ladder over the schedules;
//! - [`lmac`]: the lifetime of an aggregate's MSDU and the RTS threshold;
//! - [`access_point`]: the HT capabilities and the WMM set that an access point
//!   announces;
//! - [`block_ack`]: how long a receive window waits for a missing MPDU;
//! - [`station`]: what a station announces, made of its port and of its receive
//!   side;
//! - [`station_link`]: how long a station waits for a silent access point.
//!
//! Where an algorithm is inseparable from the vendor bytes it walks (the
//! schedule walk and the retry ladder), it lives here beside them.

pub mod access_point;
pub mod block_ack;
pub mod lmac;
pub mod rate_code;
pub mod rate_control;
pub mod rate_record;
pub mod rate_schedule;
pub mod retry_ladder;
pub mod station;
pub mod station_link;
