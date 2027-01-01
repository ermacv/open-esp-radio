//! What the access point's radio sends its stations by, held for as long as an operation runs: one rate in place of its
//! firmware's own choice, or a lower power of the whole radio, its beacons' too.
//!
//! Neither lies in the router's configuration. The driver keeps the rate for the interface alone, whose next start begins
//! with every rate allowed: the end of a lease, which takes the interface down, gives it back. The power is the radio's
//! and outlives its interfaces, so the end of a lease says [`own_power`] by itself.
//!
//! SOURCE: mt76 39c960c3, `mt7915/main.c`: `mt7915_init_bitrate_mask` at `mt7915_add_interface`,
//! `mt7915_set_bitrate_mask`; `mt7915/mcu.c`: `mt7915_mcu_add_rate_ctrl_fixed`, by which a mask of one rate is sent and
//! no other. Seen on the router, 2026-12-30: `iw phy <radio> set txpower` moves the power and the driver's table of it,
//! and `auto` gives both back; `iw dev <interface> set txpower` answers well and moves neither. The driver has a limit of
//! one station too, which is not used: with it `mt7915_sta_set_txpwr` lowers the least power of every frame of the radio
//! until the driver starts again, so the router would not be as it was.

use oer_lab_records::router::{HeGuard, HeldRate};
use oer_protocols_radio_regulatory::Mbm;

use oer_lab_capture::quote;

use crate::ssh::{Remote, Result};

/// The least and the most power that the radio can be limited to, in dBm.
const LIMITS: std::ops::RangeInclusive<u8> = 1..=20;

/// `iw`'s words for `rate`.
///
/// # Errors
/// The format has no such MCS at one spatial stream.
fn words(rate: HeldRate) -> Result<String> {
    match rate {
        HeldRate::Ht { mcs } if mcs <= 7 => Ok(format!("ht-mcs-2.4 {mcs}")),
        HeldRate::He { mcs, guard } if mcs <= 11 => {
            let guard = match guard {
                HeGuard::Ns800 => "0.8",
                HeGuard::Ns1600 => "1.6",
                HeGuard::Ns3200 => "3.2",
            };
            Ok(format!("he-mcs-2.4 1:{mcs} he-gi-2.4 {guard}"))
        }
        HeldRate::Ht { .. } | HeldRate::He { .. } => {
            Err(format!("no rate of one spatial stream is {rate:?}"))
        }
    }
}

fn step(what: &str) -> impl FnOnce(String) -> String + '_ {
    move |error| format!("the router, {what}: {error}")
}

/// What `interface` sends of `rate`'s format goes by `rate` alone: an access point's to every station, or a client's.
///
/// # Errors
/// There is no such rate, or the router refused it.
pub fn hold_rate(remote: &mut dyn Remote, interface: &str, rate: HeldRate) -> Result<()> {
    let script = format!("iw dev {} set bitrates {}", quote(interface)?, words(rate)?);
    remote
        .run(&script)
        .map(drop)
        .map_err(step("holding a rate"))
}

/// Every rate is allowed again.
///
/// # Errors
/// The router did not confirm it.
pub fn free_rate(remote: &mut dyn Remote, interface: &str) -> Result<()> {
    remote
        .run(&format!("iw dev {} set bitrates", quote(interface)?))
        .map(drop)
        .map_err(step("giving the rates back"))
}

/// The power of the access point's radio, as its driver says it.
///
/// # Errors
/// The router did not say it.
pub fn power(remote: &mut dyn Remote, interface: &str) -> Result<Mbm> {
    let info = remote
        .run(&format!("iw dev {} info", quote(interface)?))
        .map_err(step("reading its power"))?;
    info.lines()
        .find_map(|line| line.trim().strip_prefix("txpower "))
        .and_then(|power| hundredths(power.strip_suffix(" dBm")?))
        .map(Mbm::new)
        .ok_or_else(|| "the router does not say its power".to_owned())
}

/// `17.00` as 1700.
fn hundredths(text: &str) -> Option<i32> {
    let (whole, part) = text.split_once('.')?;
    let digits = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    (digits(whole) && digits(part) && part.len() == 2)
        .then(|| format!("{whole}{part}").parse().ok())
        .flatten()
}

/// The radio sends nothing above `dbm`, its beacons among it.
///
/// # Errors
/// The limit is out of range, or the radio does not have it behind the command.
pub fn limit_power(remote: &mut dyn Remote, radio: &str, interface: &str, dbm: u8) -> Result<()> {
    if !LIMITS.contains(&dbm) {
        return Err(format!(
            "the radio's power is limited to {} to {} dBm, not {dbm}",
            LIMITS.start(),
            LIMITS.end()
        ));
    }
    let wanted = Mbm::new(i32::from(dbm).saturating_mul(100));
    remote
        .run(&power_script(radio, &format!("fixed {}", wanted.get()))?)
        .map_err(step("limiting the radio's power"))?;
    has(remote, interface, wanted)
}

/// The radio has its own power, whether or not it has an interface.
///
/// # Errors
/// The router refused it.
pub fn own_power(remote: &mut dyn Remote, radio: &str) -> Result<()> {
    remote
        .run(&power_script(radio, "auto")?)
        .map(drop)
        .map_err(step("giving the radio's power back"))
}

fn power_script(radio: &str, power: &str) -> Result<String> {
    Ok(format!(
        "set -e\nphy=$(iwinfo nl80211 phyname {})\niw phy \"$phy\" set txpower {power}\n",
        quote(radio)?
    ))
}

/// The radio has the power again that it had `before` the limit.
///
/// # Errors
/// It does not say so.
pub fn free_power(
    remote: &mut dyn Remote,
    radio: &str,
    interface: &str,
    before: Mbm,
) -> Result<()> {
    own_power(remote, radio)?;
    has(remote, interface, before)
}

fn has(remote: &mut dyn Remote, interface: &str, wanted: Mbm) -> Result<()> {
    let now = power(remote, interface)?;
    if now == wanted {
        Ok(())
    } else {
        Err(format!(
            "the router's radio has {} hundredths of a dBm, not {}",
            now.get(),
            wanted.get()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The scripts that a router was given, which refuses each that has `refuses` in it.
    #[derive(Default)]
    struct Told {
        scripts: Vec<String>,
        refuses: Option<&'static str>,
    }

    impl Remote for Told {
        fn run(&mut self, script: &str) -> Result<String> {
            self.scripts.push(script.replace('\'', ""));
            match self.refuses {
                Some(word) if script.contains(word) => Err("command failed: -22".to_owned()),
                _ => Ok(String::new()),
            }
        }
    }

    fn held(rate: HeldRate) -> Result<String> {
        let mut router = Told::default();
        hold_rate(&mut router, "phy7-ap3", rate)?;
        Ok(router.scripts.concat())
    }

    #[test]
    fn one_rate_of_a_format_is_held_and_every_one_given_back() {
        let he = |mcs, guard| held(HeldRate::He { mcs, guard });
        assert_eq!(
            he(9, HeGuard::Ns1600).unwrap(),
            "iw dev phy7-ap3 set bitrates he-mcs-2.4 1:9 he-gi-2.4 1.6"
        );
        assert_eq!(
            held(HeldRate::Ht { mcs: 7 }).unwrap(),
            "iw dev phy7-ap3 set bitrates ht-mcs-2.4 7"
        );
        assert!(he(12, HeGuard::Ns800).is_err());
        assert!(held(HeldRate::Ht { mcs: 8 }).is_err());

        let mut router = Told::default();
        free_rate(&mut router, "phy7-ap3").unwrap();
        assert_eq!(router.scripts, ["iw dev phy7-ap3 set bitrates"]);
    }

    /// A radio that has its own 17 dBm, takes a limit where it `obeys`, and comes back to `back`.
    struct Radio {
        now: i32,
        obeys: bool,
        back: i32,
    }

    impl Remote for Radio {
        fn run(&mut self, script: &str) -> Result<String> {
            let script = script.replace('\'', "");
            if let Some((of, power)) = script.split_once("iw phy \"$phy\" set txpower ") {
                assert_eq!(of, "set -e\nphy=$(iwinfo nl80211 phyname radio9)\n");
                match power.trim().strip_prefix("fixed ") {
                    Some(limit) if self.obeys => self.now = limit.parse().unwrap(),
                    Some(_) => {}
                    None => self.now = self.back,
                }
            } else {
                assert_eq!(script, "iw dev phy7-ap3 info");
                let (whole, part) = (self.now / 100, self.now % 100);
                return Ok(format!(
                    "Interface phy7-ap3\n\ttype AP\n\ttxpower {whole}.{part:02} dBm\n"
                ));
            }
            Ok(String::new())
        }
    }

    #[test]
    fn a_limit_stands_only_where_the_radio_has_it_and_is_gone_where_its_power_is_back() {
        let of = |obeys, back| {
            let mut radio = Radio {
                now: 1_700,
                obeys,
                back,
            };
            let before = power(&mut radio, "phy7-ap3").unwrap();
            let limited = limit_power(&mut radio, "radio9", "phy7-ap3", 5).is_ok();
            (
                limited,
                free_power(&mut radio, "radio9", "phy7-ap3", before).is_ok(),
            )
        };
        assert_eq!(of(true, 1_700), (true, true));
        assert_eq!(of(false, 1_700), (false, true));
        assert_eq!(of(true, 500), (true, false));
    }

    #[test]
    fn a_limit_out_of_range_is_not_asked_for_and_a_power_of_no_form_is_none() {
        let mut router = Told::default();
        for dbm in [0, 21] {
            assert!(limit_power(&mut router, "radio9", "phy7-ap3", dbm).is_err());
        }
        assert!(router.scripts.is_empty());
        assert!(power(&mut router, "phy7-ap3").is_err(), "it said nothing");
        for text in ["17", "17.0", "-1.00", "1x.00", ""] {
            assert_eq!(hundredths(text), None, "{text}");
        }
    }

    /// What the router refuses is no success, on the way there and back.
    #[test]
    fn a_refusal_of_the_router_is_told() {
        let mut router = Told {
            refuses: Some("iw "),
            ..Told::default()
        };
        let rate = HeldRate::Ht { mcs: 0 };
        assert!(hold_rate(&mut router, "phy7-ap3", rate).is_err());
        assert!(free_rate(&mut router, "phy7-ap3").is_err());
        assert!(limit_power(&mut router, "radio9", "phy7-ap3", 5).is_err());
        assert!(free_power(&mut router, "radio9", "phy7-ap3", Mbm::new(1_700)).is_err());
    }
}
