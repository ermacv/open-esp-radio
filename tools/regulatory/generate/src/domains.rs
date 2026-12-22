//! The data file: the revision of wireless-regdb it is a subset of, and each
//! country's rules in kHz and mBm.

use std::fmt::Write as _;

use serde::Deserialize;

use crate::regdb::{self, Rule};

/// The countries' rules and the revision of `db.txt` they are.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Domains {
    pub revision: String,
    pub countries: Vec<Country>,
}

/// One country's rules, sorted by frequency.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Country {
    pub code: String,
    pub rules: Vec<Rule>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    revision: String,
    countries: Vec<CountryRow>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CountryRow {
    code: String,
    #[serde(default)]
    rules: Vec<RuleRow>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct RuleRow {
    khz: [u32; 2],
    bandwidth_khz: u32,
    eirp_mbm: i32,
    #[serde(default)]
    flags: Vec<Flag>,
}

/// A rule's flag, by its name in `db.txt`.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "SCREAMING-KEBAB-CASE")]
enum Flag {
    NoIr,
    Dfs,
    NoOutdoor,
}

/// The head of the file: what it is, for whoever opens it.
const HEAD: &str = "\
# The regulatory domains the radio knows: a subset of wireless-regdb's
# `db.txt`, frequencies in kHz and powers in mBm. The crate's recipe renders
# them. `cargo regdb <db.txt> <revision>` compares this file with a `db.txt`,
# and with `--write` takes the listed countries' rules from it: a country is
# added by its code alone, then written.
#
# SOURCE: https://git.kernel.org/pub/scm/linux/kernel/git/wens/wireless-regdb.git
# `db.txt` at `revision` (see the repository's NOTICE).
";

impl Domains {
    /// The data of the file's `text`: each country once, each flag of a rule
    /// once.
    ///
    /// # Errors
    ///
    /// What the file does not say as the format asks.
    pub fn parse(text: &str) -> Result<Self, String> {
        let file: File = toml::from_str(text).map_err(|error| error.to_string())?;
        let mut countries: Vec<Country> = Vec::new();
        for row in file.countries {
            if countries.iter().any(|country| country.code == row.code) {
                return Err(format!("country {} is there twice", row.code));
            }
            let mut rules = Vec::new();
            for rule in row.rules {
                let [low_khz, high_khz] = rule.khz;
                let has = |flag| rule.flags.iter().filter(|other| **other == flag).count();
                if [Flag::NoIr, Flag::Dfs, Flag::NoOutdoor]
                    .into_iter()
                    .any(|flag| has(flag) > 1)
                {
                    return Err(format!(
                        "country {}: the rule at {low_khz} kHz names a flag twice",
                        row.code
                    ));
                }
                rules.push(Rule {
                    low_khz,
                    high_khz,
                    max_bandwidth_khz: rule.bandwidth_khz,
                    max_eirp_mbm: rule.eirp_mbm,
                    no_ir: has(Flag::NoIr) == 1,
                    dfs: has(Flag::Dfs) == 1,
                    no_outdoor: has(Flag::NoOutdoor) == 1,
                });
            }
            countries.push(Country {
                code: row.code,
                rules,
            });
        }
        Ok(Self {
            revision: file.revision,
            countries,
        })
    }

    /// The same countries with the rules `db`, a `db.txt` at `revision`,
    /// gives them.
    ///
    /// # Errors
    ///
    /// `db` does not parse or lacks a country.
    pub fn taken_from(&self, db: &str, revision: &str) -> Result<Self, String> {
        let codes: Vec<&str> = self
            .countries
            .iter()
            .map(|country| country.code.as_str())
            .collect();
        let mut read = regdb::parse(db, &codes)?;
        let countries = codes
            .into_iter()
            .map(|code| {
                Ok(Country {
                    code: code.to_owned(),
                    rules: read
                        .remove(code)
                        .ok_or_else(|| format!("country {code} is not in the database"))?,
                })
            })
            .collect::<Result<_, String>>()?;
        Ok(Self {
            revision: revision.to_owned(),
            countries,
        })
    }

    /// The file's text.
    ///
    /// # Errors
    ///
    /// Never for text in memory.
    pub fn print(&self) -> Result<String, std::fmt::Error> {
        let mut text = String::from(HEAD);
        writeln!(text, "revision = {}", quoted(&self.revision))?;
        for country in &self.countries {
            writeln!(
                text,
                "\n[[countries]]\ncode = {}\nrules = [",
                quoted(&country.code)
            )?;
            for rule in &country.rules {
                write!(
                    text,
                    "    {{ khz = [{}, {}], bandwidth-khz = {}, eirp-mbm = {}",
                    rule.low_khz, rule.high_khz, rule.max_bandwidth_khz, rule.max_eirp_mbm
                )?;
                let flags: Vec<&str> = [
                    (rule.no_ir, "\"NO-IR\""),
                    (rule.dfs, "\"DFS\""),
                    (rule.no_outdoor, "\"NO-OUTDOOR\""),
                ]
                .into_iter()
                .filter_map(|(set, name)| set.then_some(name))
                .collect();
                if !flags.is_empty() {
                    write!(text, ", flags = [{}]", flags.join(", "))?;
                }
                text.push_str(" },\n");
            }
            text.push_str("]\n");
        }
        Ok(text)
    }
}

/// `text` as a TOML string.
fn quoted(text: &str) -> toml::Value {
    toml::Value::String(text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DB: &str = "country DE: DFS-ETSI\n\t(5250 - 5350 @ 80), (100 mW), NO-OUTDOOR, DFS\n\t(2400 - 2483.5 @ 40), (100 mW)\ncountry XX:\n\t(5000 - 5100 @ 20), (10), NO-IR\n";

    fn asked(codes: &[&str]) -> Domains {
        Domains {
            revision: String::new(),
            countries: codes
                .iter()
                .map(|code| Country {
                    code: (*code).to_owned(),
                    rules: Vec::new(),
                })
                .collect(),
        }
    }

    #[test]
    fn what_a_database_gives_is_printed_and_read_back() {
        let taken = asked(&["DE", "XX"]).taken_from(DB, "abc").unwrap();
        assert_eq!(taken.revision, "abc");
        assert_eq!(taken.countries[0].rules[0].low_khz, 2_400_000);
        let text = taken.print().unwrap();
        assert!(text.contains(
            "{ khz = [5250000, 5350000], bandwidth-khz = 80000, eirp-mbm = 2000, flags = [\"DFS\", \"NO-OUTDOOR\"] },"
        ));
        assert_eq!(Domains::parse(&text).unwrap(), taken);
    }

    #[test]
    fn a_country_is_added_by_its_code_and_one_the_database_lacks_is_refused() {
        let bare = Domains::parse("revision = \"\"\n[[countries]]\ncode = \"XX\"\n").unwrap();
        assert_eq!(bare, asked(&["XX"]));
        assert_eq!(
            bare.taken_from(DB, "abc").unwrap().countries[0].rules.len(),
            1
        );
        let error = asked(&["ZZ"]).taken_from(DB, "abc").unwrap_err();
        assert!(error.contains("ZZ"), "{error}");
    }

    #[test]
    fn a_country_or_a_flag_twice_and_an_unknown_flag_are_refused() {
        let file = |rows: &str| format!("revision = \"abc\"\n{rows}");
        let twice = file("[[countries]]\ncode = \"DE\"\n[[countries]]\ncode = \"DE\"\n");
        assert!(
            Domains::parse(&twice)
                .unwrap_err()
                .contains("DE is there twice")
        );
        let rule = |flags: &str| {
            file(&format!(
                "[[countries]]\ncode = \"DE\"\nrules = [{{ khz = [1, 2], bandwidth-khz = 1, eirp-mbm = 0, flags = {flags} }}]\n"
            ))
        };
        assert!(Domains::parse(&rule("[\"DFS\"]")).is_ok());
        let error = Domains::parse(&rule("[\"DFS\", \"DFS\"]")).unwrap_err();
        assert!(error.contains("a flag twice"), "{error}");
        assert!(Domains::parse(&rule("[\"NO-HT40\"]")).is_err());
    }

    #[test]
    fn a_key_the_format_lacks_is_refused_at_every_level() {
        let file = "revision = \"abc\"\n[[countries]]\ncode = \"DE\"\nrules = [{ khz = [1, 2], bandwidth-khz = 1, eirp-mbm = 0, flags = [\"DFS\"] }]\n";
        assert!(Domains::parse(file).is_ok());
        for (right, misspelt) in [
            (
                "revision = \"abc\"\n",
                "revision = \"abc\"\nsource = \"abc\"\n",
            ),
            ("code = \"DE\"\n", "code = \"DE\"\nrule = []\n"),
            // Read as no flag, it would open a radar's channel.
            ("flags", "flag"),
        ] {
            let error = Domains::parse(&file.replacen(right, misspelt, 1)).unwrap_err();
            assert!(error.contains("unknown field"), "{error}");
        }
    }
}
