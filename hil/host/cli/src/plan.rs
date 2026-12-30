//! The runs that a scenario's program says its chosen cases need, one for each build that they are for.

use std::time::Duration;

use serde_json::Value;

use crate::scenarios::Result;

/// One of them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Step {
    build: String,
    cases: Vec<String>,
    /// How long its cases may take together.
    within: Duration,
}

/// The lines that the program printed for `--plan`.
///
/// # Errors
/// A line is of no known form, or there is none.
pub fn read(lines: &str) -> Result<Vec<Step>> {
    let steps = lines
        .lines()
        .map(|line| step(&serde_json::from_str(line)?))
        .collect::<Result<Vec<_>>>()?;
    if steps.is_empty() {
        return Err("the scenario has no case to run".into());
    }
    Ok(steps)
}

fn step(line: &Value) -> Result<Step> {
    let known = || -> Option<Step> {
        let cases = line.get("cases")?.as_array()?;
        Some(Step {
            build: line.get("build")?.as_str()?.to_owned(),
            cases: cases
                .iter()
                .map(|case| Some(case.as_str()?.to_owned()))
                .collect::<Option<_>>()?,
            within: Duration::from_secs(line.get("seconds")?.as_u64()?),
        })
    };
    known().ok_or_else(|| format!("the scenario's plan has a line of no known form: {line}").into())
}

/// The plan as it is printed before anything is built or leased.
pub fn told(steps: &[Step]) -> String {
    let counted = |count: usize, what: &str| match count {
        1 => format!("1 {what}"),
        count => format!("{count} {what}s"),
    };
    let head = format!(
        "plan: {}, {}, {} at the most, beside the builds and the waits for the stand\n",
        counted(steps.len(), "run"),
        counted(steps.iter().map(|step| step.cases.len()).sum(), "case"),
        minutes(steps.iter().map(|step| step.within).sum())
    );
    let lines = steps.iter().zip(1_usize..).map(|(step, number)| {
        format!(
            "  {number} the image {}: {}, {} at the most: {}\n",
            step.build,
            counted(step.cases.len(), "case"),
            minutes(step.within),
            step.cases.join(", ")
        )
    });
    core::iter::once(head).chain(lines).collect()
}

fn minutes(time: Duration) -> String {
    let seconds = time.as_secs();
    match (seconds / 60, seconds % 60) {
        (0, seconds) => format!("{seconds} s"),
        (minutes, 0) => format!("{minutes} min"),
        (minutes, seconds) => format!("{minutes} min {seconds} s"),
    }
}

/// How ill an exit code of a scenario is: a failure, its own mistake, what it did not judge, and a pass. Of several runs
/// the worst is the answer.
pub fn rank(code: Option<i32>) -> u8 {
    match code {
        Some(0) => 0,
        Some(2) => 1,
        Some(3) => 2,
        Some(1) => 4,
        // The program did not end as one.
        Some(_) | None => 3,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINES: &str = "{\"build\":\"as it is\",\"cases\":[\"wpa2\"],\"seconds\":240}\n\
         {\"build\":\"dut=speed\",\"cases\":[\"ht20\",\"ht40\"],\"seconds\":450}\n";

    #[test]
    fn a_plan_says_its_builds_its_cases_and_the_sum_of_their_limits() {
        assert_eq!(
            told(&read(LINES).unwrap()),
            "plan: 2 runs, 3 cases, 11 min 30 s at the most, beside the builds and the waits for the stand\n  \
             1 the image as it is: 1 case, 4 min at the most: wpa2\n  \
             2 the image dut=speed: 2 cases, 7 min 30 s at the most: ht20, ht40\n"
        );
    }

    #[test]
    fn a_line_that_is_no_step_is_refused_and_so_is_no_line() {
        for lines in ["", "pass", "{\"build\":\"x\",\"cases\":[1],\"seconds\":1}"] {
            assert!(read(lines).is_err(), "{lines}");
        }
    }

    #[test]
    fn of_several_runs_a_failure_is_the_worst_and_a_pass_the_least() {
        let mut codes = [Some(0), None, Some(1), Some(2), Some(3)];
        codes.sort_by_key(|code| rank(*code));
        assert_eq!(codes, [Some(0), Some(2), Some(3), None, Some(1)]);
    }
}
