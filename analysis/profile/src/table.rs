//! The samples counted by function, and the table's text.

use core::fmt;
use std::collections::BTreeMap;

use oer_analysis_elf::Result;
use oer_portable_address_space::Address;

use crate::{Account, Code, Sample};

/// The table of one session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Table {
    account: Account,
    /// The samples counted, all levels'.
    samples: u32,
    rows: Vec<Row>,
}

/// One function at one level.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Row {
    pub level: u8,
    /// The function the linker placed; `None` for addresses of no known code.
    pub function: Option<String>,
    /// The samples in it, with what was inlined into it.
    pub samples: u32,
    /// Those in its own source.
    pub own: u32,
    /// The functions inlined into it, the most samples first.
    pub inlined: Vec<Inlined>,
    /// Who called it, as far as the return address told, the most first.
    pub callers: Vec<(String, u32)>,
}

/// A chain of functions inlined into a row's, the outermost first.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Inlined {
    pub chain: Vec<String>,
    /// The samples whose source the last of the chain is.
    pub samples: u32,
}

/// Too many samples were missed for a share to say anything.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Missed(pub Account);

impl fmt::Display for Missed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} of {} samples were missed, more than one in a hundred: they fall into the \
             busiest stretches, so no share is given",
            self.0.missed, self.0.ticks
        )
    }
}

/// A session's shares.
#[derive(Clone, Copy, Debug)]
pub struct Shares {
    samples: u32,
}

impl Shares {
    /// `samples` in hundredths of the session's.
    pub fn percent(self, samples: u32) -> f64 {
        if self.samples == 0 {
            return 0.0;
        }
        100.0 * f64::from(samples) / f64::from(self.samples)
    }

    /// The standard error of `samples`' share, in hundredths.
    pub fn error(self, samples: u32) -> f64 {
        if self.samples == 0 {
            return 0.0;
        }
        let share = f64::from(samples) / f64::from(self.samples);
        100.0 * (share * (1.0 - share) / f64::from(self.samples)).sqrt()
    }
}

#[derive(Default)]
struct Count {
    samples: u32,
    own: u32,
    inlined: BTreeMap<Vec<String>, u32>,
    callers: BTreeMap<String, u32>,
}

fn bump(count: &mut u32) {
    *count = count.saturating_add(1);
}

/// The most first, and equal ones by their names.
fn most_first<K: Ord>(counts: BTreeMap<K, u32>) -> Vec<(K, u32)> {
    let mut counts: Vec<_> = counts.into_iter().collect();
    counts.sort_by_key(|(_, count)| core::cmp::Reverse(*count));
    counts
}

impl Table {
    /// Count `samples` of a session by the functions of `code`.
    ///
    /// # Errors
    ///
    /// [`Code::at`]'s.
    pub fn of(account: Account, samples: &[Sample], code: &impl Code) -> Result<Self> {
        let mut counts: BTreeMap<(u8, Option<String>), Count> = BTreeMap::new();
        for sample in samples {
            let site = code.at(sample.pc)?;
            let caller = match (&site, sample.caller) {
                (Some(site), Some(back)) => caller(site.function.as_str(), back, code)?,
                (None, _) | (_, None) => None,
            };
            let (function, inlined) = match site {
                Some(site) => (Some(site.function), site.inlined),
                None => (None, Vec::new()),
            };
            let count = counts.entry((sample.level, function)).or_default();
            bump(&mut count.samples);
            if inlined.is_empty() {
                bump(&mut count.own);
            } else {
                bump(count.inlined.entry(inlined).or_default());
            }
            if let Some(caller) = caller {
                bump(count.callers.entry(caller).or_default());
            }
        }
        let mut rows: Vec<_> = counts
            .into_iter()
            .map(|((level, function), count)| Row {
                level,
                function,
                samples: count.samples,
                own: count.own,
                inlined: most_first(count.inlined)
                    .into_iter()
                    .map(|(chain, samples)| Inlined { chain, samples })
                    .collect(),
                callers: most_first(count.callers),
            })
            .collect();
        rows.sort_by_key(|row| core::cmp::Reverse(row.samples));
        Ok(Self {
            account,
            samples: u32::try_from(samples.len()).unwrap_or(u32::MAX),
            rows,
        })
    }

    /// The rows, the most samples first.
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// The shares, or why there are none.
    ///
    /// # Errors
    ///
    /// More than one tick in a hundred has no sample.
    pub const fn shares(&self) -> core::result::Result<Shares, Missed> {
        if self.account.missed.saturating_mul(100) > self.account.ticks {
            return Err(Missed(self.account));
        }
        Ok(Shares {
            samples: self.samples,
        })
    }
}

/// The function that `back` returns into, unless it is `function` itself: the
/// register then holds the return from its own last call.
fn caller(
    function: &str,
    back: Address<oer_portable_address_space::Image>,
    code: &impl Code,
) -> Result<Option<String>> {
    // The call before it: a call that never returns may be its function's
    // last instruction.
    let Some(call) = back.get().checked_sub(2) else {
        return Ok(None);
    };
    Ok(code
        .at(Address::new(call))?
        .map(|site| site.function)
        .filter(|caller| caller != function))
}

/// The table as text: the missed samples first, then a row a function and
/// level, with what was inlined into it and its callers below it.
impl fmt::Display for Table {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Account { ticks, missed } = self.account;
        writeln!(
            f,
            "{ticks} ticks, {missed} missed, {} samples",
            self.samples
        )?;
        let shares = self.shares();
        match (&shares, self.rows.first()) {
            (Err(missed), _) => writeln!(f, "{missed}")?,
            (Ok(shares), Some(first)) => writeln!(
                f,
                "the first share is known within {:.1} points (one standard error)",
                shares.error(first.samples)
            )?,
            (Ok(_), None) => {}
        }
        let measure = |samples: u32| match &shares {
            Ok(shares) => format!("{:5.1} %", shares.percent(samples)),
            Err(_) => format!("{samples:7}"),
        };
        writeln!(f, "level     with      own  function")?;
        for row in &self.rows {
            writeln!(
                f,
                "{:5}  {}  {}  {}",
                row.level,
                measure(row.samples),
                measure(row.own),
                row.function.as_deref().unwrap_or("(no known code)")
            )?;
            for inlined in &row.inlined {
                writeln!(
                    f,
                    "                {}    inlined: {}",
                    measure(inlined.samples),
                    inlined.chain.join(" > ")
                )?;
            }
            for (caller, samples) in &row.callers {
                writeln!(f, "                {}    from: {caller}", measure(*samples))?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
