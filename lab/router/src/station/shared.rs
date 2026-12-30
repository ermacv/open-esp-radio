//! How many of the radio's PPDUs were of several users, counted for as long as an operation runs.
//!
//! The driver counts while its file `muru_debug` says so. The word is the driver's and outlives the radio's interfaces, so
//! the end of a lease says [`stops`] by itself. Its counts only grow while it runs, so what an operation tells is the
//! difference of two reads.
//!
//! SOURCE: mt76 39c960c3, `mt7915/debugfs.c`: `mt7915_muru_debug_set`, `mt7915_muru_stats_show`; `mt7915/mcu.c`:
//! `mt7915_mcu_muru_debug_get`, whose firmware's counts are cleared by the read and added to the driver's.

use oer_lab_capture::quote;
use oer_lab_records::router::{SharedPpdus, SharedWay};

use crate::ssh::{Remote, Result};

fn step(what: &str) -> impl FnOnce(String) -> String + '_ {
    move |error| format!("the router, {what}: {error}")
}

/// `then` in the directory of the driver's files of `radio`, whether or not it has an interface.
fn script(radio: &str, then: &str) -> Result<String> {
    Ok(format!(
        "set -e\nphy=$(iwinfo nl80211 phyname {})\ncd \"/sys/kernel/debug/ieee80211/$phy/mt76\"\n{then}\n",
        quote(radio)?
    ))
}

/// The driver counts, and what it has counted since it runs.
///
/// # Errors
/// The router does not have such counts, or does not say them; it was told to stop again, for a script that failed may
/// have done its work.
pub fn begins(remote: &mut dyn Remote, radio: &str) -> Result<SharedPpdus> {
    let begun = remote
        .run(&script(radio, "echo 1 > muru_debug\ncat muru_stats")?)
        .and_then(|told| parse(&told))
        .map_err(step("counting the PPDUs of several users"));
    match begun {
        Ok(before) => Ok(before),
        Err(why) => match stops(remote, radio) {
            Ok(()) => Err(why),
            Err(also) => Err(format!("{why}; {also}")),
        },
    }
}

/// The driver counts no more: what it counted since `before`.
///
/// # Errors
/// The router did not say it, or counts on.
pub fn ends(remote: &mut dyn Remote, radio: &str, before: SharedPpdus) -> Result<SharedPpdus> {
    let told = remote
        .run(&script(radio, "cat muru_stats")?)
        .and_then(|told| parse(&told));
    stops(remote, radio)?;
    told.and_then(|behind| {
        since(before, behind).ok_or_else(|| "the driver began to count anew".to_owned())
    })
    .map_err(step("reading the PPDUs of several users"))
}

/// The driver does not count, whether or not it did.
///
/// # Errors
/// The router did not confirm it.
pub fn stops(remote: &mut dyn Remote, radio: &str) -> Result<()> {
    let told = remote
        .run(&script(radio, "echo 0 > muru_debug\ncat muru_debug")?)
        .map_err(step("ending the count of PPDUs of several users"))?;
    if told.trim() == "0" {
        Ok(())
    } else {
        Err("the router still counts the PPDUs of several users".to_owned())
    }
}

/// The lines of the file that have a sum, by the words before their colon.
fn parse(text: &str) -> Result<SharedPpdus> {
    let sum = |name: &str| -> Result<u64> {
        text.lines()
            .find_map(|line| line.trim().strip_prefix(name)?.strip_prefix(':'))
            .and_then(|sum| sum.trim().parse().ok())
            .ok_or_else(|| format!("no `{name}` is among its counts"))
    };
    Ok(SharedPpdus {
        sent: SharedWay {
            all: sum("All HE DL PPDU count")?,
            by_streams: sum("Total HE MU-MIMO DL PPDU count")?,
            by_units: sum("Total HE OFDMA DL PPDU count")?,
        },
        triggered: SharedWay {
            all: sum("All HE UL TB PPDU count")?,
            by_streams: sum("Total HE MU-MIMO UL TB PPDU count")?,
            by_units: sum("Total HE OFDMA UL TB PPDU count")?,
        },
    })
}

fn since(before: SharedPpdus, behind: SharedPpdus) -> Option<SharedPpdus> {
    let way = |before: SharedWay, behind: SharedWay| {
        Some(SharedWay {
            all: behind.all.checked_sub(before.all)?,
            by_streams: behind.by_streams.checked_sub(before.by_streams)?,
            by_units: behind.by_units.checked_sub(before.by_units)?,
        })
    };
    Some(SharedPpdus {
        sent: way(before.sent, behind.sent)?,
        triggered: way(before.triggered, behind.triggered)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A driver whose counts grow by one, by two and so on at each read, and that says none while it does not count.
    #[derive(Default)]
    struct Driver {
        counts: bool,
        reads: u64,
        deaf: bool,
        anew: bool,
        mute: bool,
    }

    impl Remote for Driver {
        fn run(&mut self, script: &str) -> Result<String> {
            let script = script.replace('\'', "");
            let commands = script
                .strip_prefix("set -e\nphy=$(iwinfo nl80211 phyname radio9)\ncd \"/sys/kernel/debug/ieee80211/$phy/mt76\"\n")
                .unwrap();
            let mut told = String::new();
            for command in commands.lines() {
                match command {
                    "echo 1 > muru_debug" => self.counts = true,
                    "echo 0 > muru_debug" => self.counts = self.deaf,
                    "cat muru_debug" => told += if self.counts { "1\n" } else { "0\n" },
                    "cat muru_stats" if self.counts && !self.mute => {
                        self.reads = if self.anew { 0 } else { self.reads + 1 };
                        told += &stats(self.reads);
                    }
                    "cat muru_stats" => told += "Please enable muru_debug first.\n",
                    other => panic!("{other}"),
                }
            }
            Ok(told)
        }
    }

    /// The driver's file, cut to a table and the sums, each of them another multiple of `of`.
    fn stats(of: u64) -> String {
        format!(
            "[Non-HE]\nDownlink\nAll non-HE DL PPDU count: 77\n\n[HE]\nDownlink\n\
             Data Type:     HE SU |   HE EXT | \nTotal Count:       {of} |        0 | \n\
             Total HE MU-MIMO DL PPDU count: {}\nTotal HE OFDMA DL PPDU count: {}\n\
             All HE DL PPDU count: {}\n\nUplink\n\
             Total HE MU-MIMO UL TB PPDU count: {}\nTotal HE OFDMA UL TB PPDU count: {}\n\
             All HE UL TB PPDU count: {}\n",
            2 * of,
            3 * of,
            60 * of,
            5 * of,
            6 * of,
            70 * of
        )
    }

    const fn way(all: u64, by_streams: u64, by_units: u64) -> SharedWay {
        SharedWay {
            all,
            by_streams,
            by_units,
        }
    }

    #[test]
    fn what_was_counted_is_the_difference_and_the_driver_counts_no_more() {
        let mut driver = Driver {
            reads: 40,
            ..Driver::default()
        };
        let before = begins(&mut driver, "radio9").unwrap();
        assert!(driver.counts);
        assert_eq!(
            ends(&mut driver, "radio9", before).unwrap(),
            SharedPpdus {
                sent: way(60, 2, 3),
                triggered: way(70, 5, 6),
            }
        );
        assert!(!driver.counts);
    }

    /// The counts were read and are no word: the driver is told to stop all the same.
    #[test]
    fn a_count_that_began_anew_is_refused_and_the_driver_counts_no_more() {
        let mut driver = Driver::default();
        let before = begins(&mut driver, "radio9").unwrap();
        driver.anew = true;
        assert!(ends(&mut driver, "radio9", before).is_err());
        assert!(!driver.counts);
    }

    #[test]
    fn a_driver_that_says_no_counts_is_told_to_stop_again() {
        let mut driver = Driver {
            mute: true,
            ..Driver::default()
        };
        assert!(begins(&mut driver, "radio9").is_err());
        assert!(!driver.counts);
    }

    #[test]
    fn a_driver_that_counts_on_is_told() {
        let mut driver = Driver {
            deaf: true,
            ..Driver::default()
        };
        let before = begins(&mut driver, "radio9").unwrap();
        assert!(ends(&mut driver, "radio9", before).is_err());
        assert!(stops(&mut driver, "radio9").is_err());
    }

    #[test]
    fn a_file_without_a_sum_is_none() {
        let whole = stats(1);
        assert!(parse(&whole).is_ok());
        assert!(parse("Please enable muru_debug first.\n").is_err());
        for sum in ["All HE UL TB", "Total HE OFDMA DL", "All HE DL"] {
            assert!(parse(&whole.replace(sum, "Another")).is_err(), "{sum}");
        }
    }
}
