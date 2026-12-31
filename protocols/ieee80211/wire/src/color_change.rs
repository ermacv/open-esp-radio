//! The announcement of another BSS color (IEEE Std 802.11-2024, 9.4.2.253, 9.6.32.2, 26.17.3.4).
//!
//! An access point that takes another color counts down to it, by an element in its beacons and by an Action frame.
//! This module reads one such announcement and owns no timing: when the count ends, its caller schedules.
//!
//! Received bytes reach this module; nothing here panics on them.

use oer_portable_time_values::{Deadlines, DomainDuration};

use crate::action::{ActionCategory, ProtectedHeAction};
use crate::element::{ElementId, ElementIdExtension, Elements};
use crate::he::BssColor;
use crate::tsf::BeaconInterval;

oer_portable_values_wire::bitfield! {
    /// The New BSS Color Information field; its other two bits are reserved.
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.253, Figure 9-917.
    struct NewBssColorInformation[1] (little) {
        color, with_color: (u8) = 0..6;
    }
}

/// One announcement: the color, and how many target beacon transmission times are left until the BSS has it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ColorChange {
    countdown: u8,
    color: BssColor,
}

impl ColorChange {
    /// Of the element's `body`, whose first octet names its extension. The element may be longer than what is known of
    /// it; a shorter one says nothing.
    pub(crate) const fn of(body: &[u8]) -> Option<Self> {
        match *body {
            [extension, countdown, color, ..]
                if extension == ElementIdExtension::BSS_COLOR_CHANGE_ANNOUNCEMENT.value() =>
            {
                Some(Self {
                    countdown,
                    color: BssColor::from_field(
                        NewBssColorInformation::from_bytes([color]).color(),
                    ),
                })
            }
            _ => None,
        }
    }

    /// What an Action frame's `body` announces: a Protected HE one, of this action. Whether the frame was protected is
    /// its caller's to know.
    pub fn of_action(body: &[u8]) -> Option<Self> {
        let [category, action, elements @ ..] = body else {
            return None;
        };
        if ActionCategory::new(*category) != ActionCategory::PROTECTED_HE
            || ProtectedHeAction::new(*action) != ProtectedHeAction::BSS_COLOR_CHANGE_ANNOUNCEMENT
        {
            return None;
        }
        Elements::new(elements)
            .filter(|element| element.id == ElementId::EXTENSION)
            .find_map(|element| Self::of(element.body))
    }

    /// The color that the BSS goes to.
    pub const fn color(self) -> BssColor {
        self.color
    }

    /// How long behind the beacon that says so the BSS has it, whose beacons go every `interval`: a count of 1 is the
    /// next beacon's time, and one of 0 has ended.
    pub const fn ends_in<D: Deadlines>(self, interval: BeaconInterval) -> DomainDuration<D> {
        interval.span().saturating_mul(self.countdown as u64)
    }
}

#[cfg(test)]
mod tests;
