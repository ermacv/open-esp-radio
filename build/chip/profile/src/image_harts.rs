//! What an image says of the harts it runs, one declaration a hart: the region
//! of its task stack, and of each of its two stacks the size and the guard. A
//! figure of one hart says nothing of another's.
//!
//! What it leaves out is the policy's (`stack.toml`) or the chip's
//! (`[memory] stacks`).

use oer_build_chip_facts::RuntimeRegion;
use serde::{Deserialize, Serialize};

/// One hart that an image runs.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ImageHart {
    pub hart: u32,
    /// The region its task stack lies in; absent, the chip's (`[memory] stacks`).
    #[serde(default)]
    pub region: Option<RuntimeRegion>,
    /// Its task stack.
    #[serde(default)]
    pub stack: ImageStack,
    /// Its interrupt stack.
    #[serde(default)]
    pub isr_stack: ImageStack,
}

impl ImageHart {
    /// `hart`, of which the image says nothing more.
    pub const fn plain(hart: u32) -> Self {
        let plain = ImageStack {
            size: StackSize::Proven {
                margin_percent: None,
            },
            guard: StackGuard::Placed,
        };
        Self {
            hart,
            region: None,
            stack: plain,
            isr_stack: plain,
        }
    }
}

/// One stack of a hart.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ImageStack {
    #[serde(default)]
    pub guard: StackGuard,
    #[serde(default)]
    pub size: StackSize,
}

/// What gives a stack its size: the one source of it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum StackSize {
    /// Its proven bound with a margin, the image's (zero included) or the policy's.
    Proven {
        #[serde(default)]
        margin_percent: Option<u32>,
    },
    /// The image, of a stack whose bound is not proven: the octets above its guard.
    Declared { bytes: u32 },
}

impl StackSize {
    /// The octets the image declares, of a stack whose size is its word.
    pub const fn declared(self) -> Option<u32> {
        match self {
            Self::Proven { .. } => None,
            Self::Declared { bytes } => Some(bytes),
        }
    }
}

impl Default for StackSize {
    fn default() -> Self {
        Self::Proven {
            margin_percent: None,
        }
    }
}

/// Whether an image places a stack's guard.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum StackGuard {
    /// The policy's guard below the stack, watched by its trigger.
    #[default]
    Placed,
    /// No guard bytes, no rounding and no arming code: an overflow runs
    /// into what lies below the stack.
    Declined,
}
