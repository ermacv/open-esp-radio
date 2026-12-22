//! The hot code an image takes: its `hot` level.
//!
//! A function marked `#[hot(N)]` (`oer-portable-machine-hot`) has its own input
//! section `.hot.<N>.text.<module path>::<name>`. The image names the highest
//! level it takes (`[package.metadata.open-radio] hot`); the image's part of
//! the link (`oer_build_chip_render::parts::image`) gives each level it takes
//! an output section `.hot.<N>.text` after the runtime script's `.hot.text`.
//! The levels it does not take fall into ordinary `.text` by the rule the
//! script places there.

use serde::{Deserialize, Serialize};

/// The greatest level, as `oer-portable-machine-hot`'s attribute takes it.
pub const GREATEST_LEVEL: u8 = 3;

/// A hot level an image takes: from 1 to [`GREATEST_LEVEL`].
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct Level(u8);

impl TryFrom<u8> for Level {
    type Error = String;

    fn try_from(level: u8) -> Result<Self, Self::Error> {
        if (1..=GREATEST_LEVEL).contains(&level) {
            Ok(Self(level))
        } else {
            Err(format!(
                "a hot level is from 1 to {GREATEST_LEVEL}, not {level}"
            ))
        }
    }
}

impl From<Level> for u8 {
    fn from(level: Level) -> Self {
        level.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_level_outside_the_attributes_range_is_refused() {
        for level in [0, GREATEST_LEVEL + 1] {
            assert!(Level::try_from(level).is_err(), "{level}");
        }
        assert_eq!(u8::from(Level::try_from(GREATEST_LEVEL).unwrap()), 3);
    }

    /// The attribute takes the greatest level this module does.
    #[oer_portable_machine_hot::hot(3)]
    fn greatest() {}

    #[test]
    fn the_attribute_takes_the_greatest_level() {
        assert_eq!(GREATEST_LEVEL, 3);
        greatest();
    }
}
