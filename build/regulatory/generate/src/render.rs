//! The Rust source of the generated tables.

use std::fmt::Write as _;

use crate::{Domains, regdb::Rule};

/// The module of `domains`' tables, its rules checked where it is compiled.
///
/// # Errors
///
/// Never for text in memory.
pub fn render(domains: &Domains) -> Result<String, String> {
    let mut out = String::new();
    let mut write =
        |text: std::fmt::Arguments<'_>| out.write_fmt(text).map_err(|error| error.to_string());
    write(format_args!(
        "// Rendered from `facts/domains.toml`: wireless-regdb `db.txt` at {}.\n\n\
         use crate::{{Country, FrequencySpan, Kilohertz, Mbm, RegulatoryDomain, Rule, RuleFlag}};\n\
         use oer_portable_values_bounded::Set;\n\n",
        domains.revision
    ))?;
    write(format_args!(
        "{}",
        r#"const fn rule<const LOW: u32, const HIGH: u32>(
    widest: Kilohertz,
    max_eirp: Mbm,
    flags: Set<RuleFlag>,
) -> Rule {
    const {
        if LOW >= HIGH {
            panic!("generated rule has an empty span");
        }
    }
    Rule::new(
        FrequencySpan { low: Kilohertz::new(LOW), high: Kilohertz::new(HIGH) },
        widest,
        max_eirp,
        flags,
    )
}

"#
    ))?;
    for country in &domains.countries {
        write(format_args!("const {}: &[Rule] = &[\n", country.code))?;
        for rule in &country.rules {
            write(format_args!(
                "    rule::<{}, {}>(Kilohertz::new({}), Mbm::new({}), {}),\n",
                group(rule.low_khz),
                group(rule.high_khz),
                group(rule.max_bandwidth_khz),
                rule.max_eirp_mbm,
                flags(rule),
            ))?;
        }
        write(format_args!("];\n\n"))?;
    }
    write(format_args!(
        "/// The generated domains, by country.\npub const DOMAINS: &[RegulatoryDomain] = &[\n"
    ))?;
    for code in domains.countries.iter().map(|country| &country.code) {
        write(format_args!(
            "    const {{\n\
             if Country::new(*b\"{code}\").is_err() {{\n\
                 panic!(\"generated country code is invalid\");\n\
             }}\n\
             let country = Country(*b\"{code}\");\n\
             if RegulatoryDomain::new(country, {code}).is_err() {{\n\
                 panic!(\"generated rules overlap\");\n\
             }}\n\
             RegulatoryDomain {{ country, rules: {code} }}\n\
             }},\n"
        ))?;
    }
    write(format_args!("];\n"))?;
    Ok(out)
}

fn flags(rule: &Rule) -> String {
    let mut parts = Vec::new();
    if rule.no_ir {
        parts.push("RuleFlag::NoIr.set()");
    }
    if rule.dfs {
        parts.push("RuleFlag::Dfs.set()");
    }
    if rule.no_outdoor {
        parts.push("RuleFlag::NoOutdoor.set()");
    }
    let Some((first, rest)) = parts.split_first() else {
        return "Set::EMPTY".into();
    };
    let mut expression = (*first).to_string();
    for part in rest {
        expression = format!("{expression}.union({part})");
    }
    expression
}

fn group(value: u32) -> String {
    let digits = value.to_string();
    let mut grouped = String::new();
    // Each digit with the count of digits from it to the end: an underscore
    // goes before every third from the end, never before the first.
    for (remaining, digit) in (1..=digits.len()).rev().zip(digits.chars()) {
        if !grouped.is_empty() && remaining.is_multiple_of(3) {
            grouped.push('_');
        }
        grouped.push(digit);
    }
    grouped
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::Country;

    #[test]
    fn a_rule_renders_with_its_flags() {
        let rule = Rule {
            low_khz: 5_250_000,
            high_khz: 5_350_000,
            max_bandwidth_khz: 80_000,
            max_eirp_mbm: 2000,
            no_ir: false,
            dfs: true,
            no_outdoor: true,
        };
        let source = render(&Domains {
            revision: "abc".to_owned(),
            countries: vec![Country {
                code: "DE".to_owned(),
                rules: vec![rule],
            }],
        })
        .unwrap();
        assert!(source.contains(
            "rule::<5_250_000, 5_350_000>(Kilohertz::new(80_000), Mbm::new(2000), RuleFlag::Dfs.set().union(RuleFlag::NoOutdoor.set()))"
        ));
        assert!(source.contains("RegulatoryDomain { country, rules: DE }"));
        assert!(source.contains("at abc"));
    }

    #[test]
    fn each_flag_of_a_rule_reaches_the_table_by_its_own_name() {
        let none = Rule {
            low_khz: 1,
            high_khz: 2,
            max_bandwidth_khz: 1,
            max_eirp_mbm: 0,
            no_ir: false,
            dfs: false,
            no_outdoor: false,
        };
        for (rule, expression) in [
            (none.clone(), "Set::EMPTY"),
            (
                Rule {
                    no_ir: true,
                    ..none.clone()
                },
                "RuleFlag::NoIr.set()",
            ),
            (
                Rule {
                    dfs: true,
                    ..none.clone()
                },
                "RuleFlag::Dfs.set()",
            ),
            (
                Rule {
                    no_outdoor: true,
                    ..none
                },
                "RuleFlag::NoOutdoor.set()",
            ),
        ] {
            assert_eq!(flags(&rule), expression);
        }
    }
}
