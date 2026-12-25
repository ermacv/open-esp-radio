//! What every program over the link serves, whatever else it does: who it is, what it answers,
//! how its side of the link fares, and which lines of its log it lets through.

mod image_keys;

pub use image_keys::{
    IMAGE_KEYS_PER_PAGE, ImageKeyPage, ImageKeySet, ImageKeySetError, ImageKeysCheck,
    ImageKeysError, KeysSaid, concat_keys, digest, distinct_keys, distinct_len, keys_len,
    sorted_keys,
};

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

use crate::{Level, Service};

crate::messages! {
    topic GetHello = "base/hello/get";
    endpoint GetImageKeys = "base/image-keys/get" => ImageKeyPage;
    topic ImageKeyPage = "base/image-keys";
    endpoint SetLevels = "base/lanes/set-levels" => LevelsSet;
    topic LevelsSet = "base/lanes/levels-set";
    endpoint GetLinkHealth = "base/link-health/get" => LinkHealth;
    topic LinkHealth = "base/link-health";
}

/// What a program serves by itself.
pub enum Base {}

impl Service for Base {
    const KEYS: &'static [crate::Key] = KEYS;
    const REQUESTS: &'static [crate::Key] = &[
        <GetHello as crate::Message>::KEY,
        <GetImageKeys as crate::Message>::KEY,
        <GetLinkHealth as crate::Message>::KEY,
        <SetLevels as crate::Message>::KEY,
    ];
}

/// Ask a running program for its [`Hello`](crate::Hello) again: for a host that joins it, or lost
/// the one of its start. The answer is that frame and no other, and the request is the one that
/// may name no boot.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct GetHello;

/// Page `first..` of the keys the image serves.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct GetImageKeys {
    pub first: u16,
}

/// Let the lines of some lanes through down to a level, until the program ends or is asked again.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct SetLevels {
    /// The lanes by their bits: the lowest is the first that the Hello names.
    pub lanes: u16,
    /// The last level that they let through; with none they say nothing.
    pub least: Option<Level>,
}

/// The lanes that let through what was asked: those of the asked that the program has.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct LevelsSet {
    pub lanes: u16,
}

/// Ask what the program's side of the link counted since its start.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct GetLinkHealth;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct LinkHealth {
    /// The host's whole frames.
    pub rx_frames: u32,
    /// What came between two zeros and was no whole frame.
    pub rx_torn: u32,
    /// What had another check.
    pub rx_corrupt: u32,
    pub rx_overlong: u32,
    /// Whole frames that said nothing a program can be asked: another version, another kind, a
    /// payload that is not its key's.
    pub rx_undecoded: u32,
    pub tx_frames: u32,
    /// Answers that did not go out: they fit no frame, or their command gave none.
    pub tx_dropped: u32,
}
