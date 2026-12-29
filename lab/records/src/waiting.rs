//! What a waiting request waits for, as the service tells it to the one that waits.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{spans, status::format_duration};

/// All that keeps a request from its grant.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Waiting {
    /// Each thing that is waited for.
    pub waits: Vec<Wait>,
    /// How many requests are served before this one.
    pub ahead: usize,
}

impl Waiting {
    /// Whether `other` is waited for by the same things: how long they last tells no difference.
    pub fn is_for_the_same(&self, other: &Self) -> bool {
        self.ahead == other.ahead
            && self
                .waits
                .iter()
                .map(|wait| &wait.what)
                .eq(other.waits.iter().map(|wait| &wait.what))
    }

    /// The words for a person who has waited `waited`, `since` after this was told; what is short goes first, for a
    /// line may be cut.
    pub fn told(&self, waited: Duration, since: Duration) -> String {
        let ahead = match self.ahead {
            0 => String::new(),
            ahead => format!(", {ahead} before you"),
        };
        let each = self.waits.iter().map(|wait| wait.told(since));
        format!(
            "waiting {}{ahead}: {}",
            format_duration(waited),
            each.collect::<Vec<_>>().join("; ")
        )
    }
}

/// One thing that a request waits for.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Wait {
    /// What it is.
    pub what: String,
    /// How long it has lasted, where that is known.
    #[serde(default)]
    pub lasts: Option<Lasts>,
}

/// How long something has lasted, and how long such work has taken before.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Lasts {
    #[serde(rename = "so_far_ms", with = "spans::millis")]
    pub so_far: Duration,
    #[serde(rename = "usual_ms", with = "spans::millis")]
    pub usual: Duration,
}

impl Wait {
    fn told(&self, since: Duration) -> String {
        match self.lasts {
            Some(Lasts { so_far, usual }) => format!(
                "{}, {} of about {}",
                self.what,
                format_duration(so_far.saturating_add(since)),
                format_duration(usual)
            ),
            None => self.what.clone(),
        }
    }
}
