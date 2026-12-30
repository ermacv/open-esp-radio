//! Whether a device's clock goes as this computer's does.
//!
//! The time of a chip is a count of its system timer, and of two sister chips it is told that the count loses its upper
//! bits with the radio on, once in minutes or in weeks, with nothing else to be seen
//! (<https://github.com/espressif/esp-idf/issues/19036>, <https://github.com/espressif/esp-idf/issues/18899>). So every
//! case asks its devices for their time as it begins, as it ends and before each reset that it makes. Between two answers
//! of one boot as much has to pass there as here.

use std::time::Duration;

use oer_board_host_link::{Boot, Link};
use oer_os_clock::WaitClock;
use oer_portable_time_values::Instant;
use oer_protocols_hil_protocol::{DeviceTime, GetTime};

const ANSWER: Duration = Duration::from_secs(2);

/// By how much, in microseconds, the two may part: two crystals do so by some hundredths of a second in ten minutes, and
/// the least step of the count's upper bits is [`STEP`].
const APART: i128 = 1_000_000;

/// The lowest bit of the count that was seen to be lost, and what it is in microseconds: the count makes sixteen steps in
/// one.
///
/// SOURCE: ESP-IDF #19036, bits 26 to 51 of the count at 16 MHz; the S31's has that rate too
/// (`ip/espressif/systimer`).
const LOWEST_LOST: u32 = 26;
const STEP: u128 = 1 << (LOWEST_LOST - 4);

/// An answer of a device: its time, which it read somewhere between the two of this computer.
#[derive(Clone, Copy, Debug)]
struct Look {
    asked: Instant,
    came: Instant,
    device: DeviceTime,
}

/// The last answer of a device, and the boot that gave it.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Clocks(Option<(u64, Look)>);

/// Two answers of one boot beside each other.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Passed {
    /// What passed there, and here at the least and at the most, for the run's results.
    pub(crate) told: serde_json::Value,
    /// The device's clock stepped, and so its case fails.
    pub(crate) stepped: Option<String>,
}

impl Clocks {
    /// Ask the device of `link`, on `boot`, beside this computer's `clock`. A device that does not answer says nothing of
    /// its clock.
    pub(crate) fn ask(
        &mut self,
        link: &Link,
        boot: &Boot,
        clock: &dyn WaitClock,
    ) -> Option<Passed> {
        let asked = clock.now();
        let device = link.call(boot, GetTime, ANSWER).ok()?;
        let look = Look {
            asked,
            came: clock.now(),
            device,
        };
        self.take(boot.boot_id, look)
    }

    /// `look` beside the one before it, if `boot` gave that too.
    fn take(&mut self, boot: u64, look: Look) -> Option<Passed> {
        let (_, before) = self.0.replace((boot, look)).filter(|(of, _)| *of == boot)?;
        let here =
            |from: Instant, to: Instant| i128::from(to.saturating_duration_since(from).as_micros());
        let least = here(before.came, look.asked);
        let most = here(before.asked, look.came);
        let there = i128::from(look.device.micros).saturating_sub(before.device.micros.into());
        // Each answer was on its way for a time that nobody knows, and the clock is only wrong past all of it.
        let early = least.saturating_sub(there);
        let late = there.saturating_sub(most);
        let stepped = if early > APART {
            Some(("back", early, most.saturating_sub(there)))
        } else if late > APART {
            Some(("ahead", late, there.saturating_sub(least)))
        } else {
            None
        };
        Some(Passed {
            told: serde_json::json!({
                "device_us": i64::try_from(there).ok(),
                "here_us": [i64::try_from(least).ok(), i64::try_from(most).ok()],
            }),
            stepped: stepped
                .map(|(way, least, most)| told(way, (least.unsigned_abs(), most.unsigned_abs()))),
        })
    }
}

/// A step `way` by `least` to `most` microseconds, and the bits of the count that make it, where some do.
fn told(way: &str, (least, most): (u128, u128)) -> String {
    let seconds = |micros: u128| Duration::from_micros(u64::try_from(micros).unwrap_or(u64::MAX));
    let steps = most.checked_div(STEP).unwrap_or(0);
    // Two crystals do not agree to the last microsecond.
    let near = |steps: u128| {
        let whole = steps.saturating_mul(STEP);
        steps > 0
            && whole.saturating_add(APART.unsigned_abs() / 2) >= least
            && whole <= most.saturating_add(APART.unsigned_abs() / 2)
    };
    let of = [steps, steps.saturating_add(1)]
        .into_iter()
        .find(|steps| near(*steps));
    let bits = match of {
        Some(steps) => {
            let bits = (0..u128::BITS)
                .filter(|bit| steps.checked_shr(*bit).is_some_and(|rest| rest & 1 == 1))
                .map(|bit| bit.saturating_add(LOWEST_LOST).to_string())
                .collect::<Vec<_>>();
            format!(
                "{steps} times 4.194304 s, bits {} of a count of 16 MHz",
                bits.join(", ")
            )
        }
        None => "no sum of bits 26 and up of a count of 16 MHz".to_owned(),
    };
    format!(
        "the device's clock went {way} by {:.3?} to {:.3?}: {bits}",
        seconds(least),
        seconds(most)
    )
}

#[cfg(test)]
mod tests;
