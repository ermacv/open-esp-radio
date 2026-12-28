//! What an image says of where its standard sections lie as the program runs
//! (`[package.metadata.open-radio.sections]`): of each by itself. What it leaves
//! out is the chip's (`[memory] sections`).

use oer_build_chip_facts::{RuntimeRegion, StandardSection};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ImageSections {
    #[serde(default)]
    pub text: Option<RuntimeRegion>,
    #[serde(default)]
    pub rodata: Option<RuntimeRegion>,
    #[serde(default)]
    pub data: Option<RuntimeRegion>,
    #[serde(default)]
    pub bss: Option<RuntimeRegion>,
}

impl ImageSections {
    /// The image's word of `section`.
    pub const fn of(&self, section: StandardSection) -> Option<RuntimeRegion> {
        match section {
            StandardSection::Text => self.text,
            StandardSection::Rodata => self.rodata,
            StandardSection::Data => self.data,
            StandardSection::Bss => self.bss,
        }
    }

    /// The place of the image's word of `section`.
    pub const fn of_mut(&mut self, section: StandardSection) -> &mut Option<RuntimeRegion> {
        match section {
            StandardSection::Text => &mut self.text,
            StandardSection::Rodata => &mut self.rodata,
            StandardSection::Data => &mut self.data,
            StandardSection::Bss => &mut self.bss,
        }
    }
}
