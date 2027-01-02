//! Running a scenario's cases on a connected device and its verdict.

use std::{
    io::Write,
    panic::{AssertUnwindSafe, catch_unwind},
    time::{Duration, Instant},
};

use oer_board_host_link::{Boot, BootStats, Counters, Health, Link, LinkError};
use oer_build_image_build::images::WhenBroken;
use oer_host_os_clock::span;
use oer_protocols_hil_protocol::{End, GetBootStatus, GetCrashStack};
use oer_protocols_host_link_wire::base::GetLinkHealth;

use crate::dut::{Device, Dut};
use crate::finish::{Cleanup, Ending};
use crate::operate::Equipment;
use crate::{Case, CaseTime, Cx, DeviceCx, Failure, Role, Scenario, keys};

/// How long the running boot may take to say Hello.
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// How long the link may take to answer after a request got no response.
const LINK_PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// What one case came to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Outcome {
    pub case: &'static str,
    pub verdict: Verdict,
    /// How long it took; none for one that never began.
    pub took: Option<Duration>,
    /// How long it might.
    pub within: Duration,
}

/// What ended a run before its last case, or kept it from beginning.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Ended {
    pub cause: Cause,
    pub reason: String,
}

impl Ended {
    pub(crate) fn by(cause: Cause, reason: impl Into<String>) -> Self {
        Self {
            cause,
            reason: reason.into(),
        }
    }
}

/// Why a case that ran, or a run, says nothing of the device.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Cause {
    /// The stand: its boards, its equipment, or this host beside them.
    Stand,
    /// The console: a request without an answer, a start that said nothing.
    Link,
    /// All worked, and what the case judges by did not come: a frame that an ear missed, a stack that was not
    /// compared.
    Evidence,
    /// Its time was over.
    Time,
    Cancelled,
}

impl std::fmt::Display for Cause {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Stand => "stand",
            Self::Link => "link",
            Self::Evidence => "evidence",
            Self::Time => "time",
            Self::Cancelled => "cancelled",
        })
    }
}

/// What a case, or a run, says. The later ones outrank those before them in a run.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Verdict {
    Passed,
    /// It never began. That is no pass.
    Skipped(String),
    /// It ran, and says nothing of the device.
    NotJudged(Cause, String),
    /// The scenario itself is wrong.
    Defect(String),
    /// The device refuted it.
    Failed(String),
}

impl Verdict {
    /// This verdict of a case whose stacks came to `judged`, each reason as `of` names its device:
    /// a stack past its bound and an interrupt that nobody serves fail it, and what was not compared is
    /// no pass.
    fn with_stacks(self, judged: &crate::stacks::Judged, of: impl Fn(&str) -> String) -> Self {
        let say = |reasons: &[String]| {
            reasons
                .iter()
                .map(|reason| of(reason))
                .collect::<Vec<_>>()
                .join("; ")
        };
        if !judged.broken.is_empty() {
            let broken = say(&judged.broken);
            return Self::Failed(match self {
                Self::Passed => broken,
                Self::Failed(own) => format!("{own}; {broken}"),
                Self::Skipped(own) | Self::NotJudged(_, own) | Self::Defect(own) => {
                    format!("{broken}; {own}")
                }
            });
        }
        match self {
            Self::Passed if !judged.uncompared.is_empty() => Self::NotJudged(
                Cause::Evidence,
                format!("the stacks were not compared: {}", say(&judged.uncompared)),
            ),
            own => own,
        }
    }

    /// This verdict of a case that took `took` of `within`: past it nothing is judged but a failure and a defect.
    fn in_time(self, took: Duration, within: Duration) -> Self {
        if took < within {
            return self;
        }
        let late = format!("{took:.1?} are past its {within:?}");
        match self {
            Self::Passed => Self::NotJudged(Cause::Time, format!("it passed, and {late}")),
            Self::NotJudged(_, own) => Self::NotJudged(Cause::Time, format!("{late}: {own}")),
            own => own,
        }
    }

    /// Of a run: what outranks what.
    const fn rank(&self) -> u8 {
        match self {
            Self::Passed => 0,
            Self::Skipped(_) => 1,
            Self::NotJudged(..) => 2,
            Self::Defect(_) => 3,
            Self::Failed(_) => 4,
        }
    }

    /// The process exit code of a scenario whose worst outcome is this.
    pub const fn exit_code(&self) -> u8 {
        match self {
            Self::Passed => 0,
            Self::Failed(_) => 1,
            Self::Skipped(_) | Self::NotJudged(..) => 2,
            Self::Defect(_) => 3,
        }
    }

    /// Its word in the results file.
    pub(crate) const fn word(&self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Skipped(_) => "skipped",
            Self::NotJudged(..) => "not-judged",
            Self::Defect(_) => "defect",
            Self::Failed(_) => "failed",
        }
    }

    pub(crate) const fn cause(&self) -> Option<Cause> {
        match self {
            Self::NotJudged(cause, _) => Some(*cause),
            Self::Passed | Self::Skipped(_) | Self::Defect(_) | Self::Failed(_) => None,
        }
    }

    pub(crate) fn reason(&self) -> Option<&str> {
        match self {
            Self::Passed => None,
            Self::Skipped(reason)
            | Self::NotJudged(_, reason)
            | Self::Defect(reason)
            | Self::Failed(reason) => Some(reason),
        }
    }
}

impl std::fmt::Display for Verdict {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Passed => formatter.write_str("passed"),
            Self::Skipped(reason) => write!(formatter, "skipped: {reason}"),
            Self::NotJudged(cause, reason) => write!(formatter, "not judged ({cause}): {reason}"),
            Self::Defect(reason) => write!(formatter, "the scenario is wrong: {reason}"),
            Self::Failed(reason) => write!(formatter, "failed: {reason}"),
        }
    }
}

/// One measurement a case recorded.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Measurement {
    pub case: &'static str,
    pub name: String,
    pub value: serde_json::Value,
}

/// What running the cases came to.
pub(crate) struct Run {
    /// One for each case that was chosen, in their order.
    pub outcomes: Vec<Outcome>,
    /// What ended it before its last case.
    pub ended: Option<Ended>,
    pub measurements: Vec<Measurement>,
    /// How the cases left each device, in the scenario's order of roles,
    /// for finishing.
    pub endings: Vec<Ending>,
}

/// Run `cases` on `duts`, one a role of `scenario` in its order, after
/// checking that each runs its built image and that the image serves every
/// service of its role, printing each outcome to `out` as it is known and
/// each device's diagnostic lines to `notes` after each case. A case that
/// sees a reboot fails and the next one runs on the new boot; behind a request
/// without a response, and behind what ends the run, the cases are skipped. One that does
/// not fit into what is left of `within`, the run's, is skipped too. At the end each
/// device's lines not printed yet go to `notes`, and what its links counted
/// that tells of a loss to `out` ([`Counts::lines`]); they decide no verdict.
pub(crate) fn cases(
    duts: &mut [Dut<'_>],
    scenario: &Scenario,
    (cases, within): (&[&Case], Option<Duration>),
    equipment: &dyn Equipment,
    out: &mut impl Write,
    notes: &mut impl Write,
) -> Run {
    let mut run = run_cases(duts, scenario, (cases, within), equipment, out, notes);
    if let Some(Ended { cause, reason }) = &run.ended {
        let _ = writeln!(out, "the run ended ({cause}): {reason}");
    }
    for case in cases.iter().skip(run.outcomes.len()) {
        let outcome = skipped(case, "the run ended before it");
        print(&outcome, out);
        run.outcomes.push(outcome);
    }
    let roles = scenario.roles();
    for (dut, role) in duts.iter_mut().zip(roles) {
        print_notes(dut, roles, role, notes);
        for line in dut.counts().lines() {
            let _ = writeln!(out, "{}: {line}", device_name(roles, role));
        }
    }
    let _ = out.flush();
    run
}

/// The outcome of a `case` that never began.
pub(crate) fn skipped(case: &Case, why: &str) -> Outcome {
    Outcome {
        case: case.name,
        verdict: Verdict::Skipped(why.to_owned()),
        took: None,
        within: case.within,
    }
}

/// What the links of a device counted that tells of a loss: each boot with a
/// message missing from its sequence, one no request waited for, or a Hello
/// the link had to ask for, once however many links counted it, and the
/// frames the links discarded.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Counts {
    /// The boots with a loss, in the order their links saw them.
    boots: Vec<BootStats>,
    counters: Counters,
}

impl Counts {
    /// Add what one link counted.
    pub(crate) fn add(&mut self, health: &Health) {
        for boot in health.past.iter().chain(&health.running) {
            if boot.missing == 0 && boot.unawaited == 0 && boot.hello_asks == 0 {
                continue;
            }
            match self
                .boots
                .iter_mut()
                .find(|kept| kept.boot_id == boot.boot_id)
            {
                Some(kept) => {
                    kept.missing = kept.missing.saturating_add(boot.missing);
                    kept.unawaited = kept.unawaited.saturating_add(boot.unawaited);
                    kept.hello_asks = kept.hello_asks.saturating_add(boot.hello_asks);
                }
                None => self.boots.push(*boot),
            }
        }
        let (sum, more) = (&mut self.counters, &health.counters);
        for (kept, added) in [
            (&mut sum.torn, more.torn),
            (&mut sum.corrupt, more.corrupt),
            (&mut sum.overlong, more.overlong),
            (&mut sum.undecoded, more.undecoded),
            (&mut sum.repeated, more.repeated),
        ] {
            *kept = kept.saturating_add(added);
        }
    }

    /// A line each: every boot with a loss, then the frames the links
    /// discarded: a torn or a corrupt one, one that is too long, of an unknown kind, or that
    /// came again. A frame of another version ends the link with its own error instead, and
    /// text between frames (the ROM's, the device's diagnostic lines) is
    /// no loss. Clean links give no line.
    pub(crate) fn lines(&self) -> Vec<String> {
        let mut lines = self
            .boots
            .iter()
            .map(|boot| {
                let who = boot
                    .boot_id
                    .map_or_else(|| "without a Hello".to_owned(), |id| format!("{id:016x}"));
                let mut line = format!(
                    "boot {who}: {} messages missing, {} unawaited",
                    boot.missing, boot.unawaited
                );
                if boot.hello_asks > 0 {
                    line.push_str(&format!(", Hello after {} asks", boot.hello_asks));
                }
                line
            })
            .collect::<Vec<_>>();
        let counters = &self.counters;
        let discarded = [
            ("torn", counters.torn),
            ("corrupt", counters.corrupt),
            ("overlong", counters.overlong),
            ("undecoded", counters.undecoded),
            ("repeated", counters.repeated),
        ]
        .into_iter()
        .filter(|(_, count)| *count > 0)
        .map(|(name, count)| format!("{name} {count}"))
        .collect::<Vec<_>>();
        if !discarded.is_empty() {
            lines.push(format!(
                "frames the link discarded: {}",
                discarded.join(", ")
            ));
        }
        lines
    }
}

/// [`cases`] without what it prints at the end.
fn run_cases(
    duts: &mut [Dut<'_>],
    scenario: &Scenario,
    (cases, within): (&[&Case], Option<Duration>),
    equipment: &dyn Equipment,
    out: &mut impl Write,
    notes: &mut impl Write,
) -> Run {
    let roles = scenario.roles();
    let clock = equipment.clock();
    let run_ends = within.map(|within| clock.now().saturating_add(span(within)));
    let mut ended = None;
    let mut outcomes = Vec::new();
    let mut measurements = Vec::new();
    let mut record = |outcome: Outcome, out: &mut dyn Write| {
        print(&outcome, out);
        outcomes.push(outcome);
    };
    let unready = |duts: &[Dut<'_>], cause, reason: String| Run {
        outcomes: Vec::new(),
        ended: Some(Ended::by(cause, reason)),
        measurements: Vec::new(),
        endings: vec![Ending { unconfirmed: false }; duts.len()],
    };
    if roles.is_empty() || roles.len() != duts.len() {
        let reason = format!(
            "the scenario has {} devices under test and the stand gave {}",
            roles.len(),
            duts.len()
        );
        return unready(duts, Cause::Stand, reason);
    }
    let mut boots = Vec::with_capacity(duts.len());
    for (dut, role) in duts.iter_mut().zip(roles) {
        let ready = dut.opened().and_then(|boot| match dut.link() {
            Some(link) => ready(link, boot, role, dut.image_crc32()),
            None => Err("the device under test has no link".to_owned()),
        });
        match ready {
            Ok(boot) => boots.push(boot),
            Err(reason) => {
                return unready(duts, Cause::Link, device_reason(roles, role, reason));
            }
        }
    }
    let mut unconfirmed: Vec<Option<u16>> = vec![None; duts.len()];
    'cases: for case in cases {
        let began_at = clock.now();
        if let Some(run_ends) = run_ends
            && began_at.saturating_add(span(case.within)) > run_ends
        {
            let left = whole(run_ends.saturating_duration_since(began_at));
            record(
                skipped(case, &format!("{left:.0?} are left of the run's time")),
                out,
            );
            continue;
        }
        let mut lost: Vec<Option<u16>> = vec![None; duts.len()];
        let mut unsettled = None;
        let pending = roles
            .iter()
            .zip(&unconfirmed)
            .zip(&boots)
            .find_map(|((role, unconfirmed), boot)| unconfirmed.map(|id| (role, id, boot)));
        if let Some((role, request_id, boot)) = pending {
            let why = format!(
                "request {request_id} of boot {:016x} has no answer yet",
                boot.boot_id
            );
            record(skipped(case, &device_reason(roles, role, why)), out);
            continue;
        }
        let mut verdict = {
            for (dut, boot) in duts.iter_mut().zip(&boots) {
                dut.ask_clock(boot, &*clock);
                dut.begin_profile(boot);
            }
            // A profile is of the boot its case began on.
            let began = boots.clone();
            let time = CaseTime::of(case.within, &clock);
            // A case that waits outside its devices does not hear its deadline.
            let watch = equipment.watch(case.name, case.within);
            let mut devices = duts
                .iter_mut()
                .zip(roles)
                .zip(boots.iter().cloned())
                .map(|((dut, role), boot)| DeviceCx::new(role.name, dut, boot, time.clone()));
            let (Some(first), others) = (devices.next(), devices.collect::<Vec<_>>()) else {
                break 'cases;
            };
            let mut cx = Cx::new(case.name, first, others, (equipment, time));
            let ran = catch_unwind(AssertUnwindSafe(|| (case.run)(&mut cx)));
            let verdict = match ran {
                Ok(Ok(())) => Verdict::Passed,
                Ok(Err(Failure::Fail(reason))) => Verdict::Failed(reason),
                Ok(Err(Failure::NotJudged(cause, reason))) => Verdict::NotJudged(cause, reason),
                Ok(Err(Failure::Defect(reason))) => Verdict::Defect(reason),
                Err(_) => Verdict::Defect("its code panicked: see above".to_owned()),
            };
            // What the case left running ends before anything else begins.
            for left in cx.left.drain(..) {
                let name = format!("operation/{}", left.name);
                match left.settle() {
                    Ok(value) => cx.measurements.push((name, value)),
                    Err(reason) => unsettled = Some(reason),
                }
            }
            measurements.extend(cx.measurements.drain(..).map(|(name, value)| Measurement {
                case: case.name,
                name,
                value,
            }));
            for (index, device) in cx.devices().enumerate() {
                // A reset during the case moved it to a later boot.
                if let Some(boot) = boots.get_mut(index) {
                    *boot = device.boot;
                }
                if let Some(slot) = unconfirmed.get_mut(index) {
                    *slot = device.unconfirmed;
                }
                if let Some(slot) = lost.get_mut(index) {
                    *slot = device.unconfirmed;
                }
            }
            for ((dut, role), boot) in duts.iter_mut().zip(roles).zip(&began) {
                if let Some(report) = dut.end_profile(boot) {
                    let text = match report {
                        Ok(profiled) => profiled.to_string(),
                        Err(why) => format!("no table: {why}\n"),
                    };
                    let _ = writeln!(
                        out,
                        "profile of {}, {}:\n{}",
                        case.name,
                        device_name(roles, role),
                        text
                    );
                    measurements.push(Measurement {
                        case: case.name,
                        name: format!("{}/profile", role.name),
                        value: text.lines().collect::<Vec<_>>().into(),
                    });
                }
            }
            drop(watch);
            verdict
        };
        for (index, (dut, role)) in duts.iter_mut().zip(roles).enumerate() {
            // A request without an answer leaves the case without a pass already.
            if let (Some(None), Some(boot)) = (unconfirmed.get(index), boots.get(index)) {
                crate::dut::Device::ask_at_the_end(dut, boot, &*clock);
            }
            let Some(judged) = dut.take_judged() else {
                continue;
            };
            verdict = verdict.with_stacks(&judged, |reason| {
                device_reason(roles, role, reason.to_owned())
            });
            measurements.push(Measurement {
                case: case.name,
                name: format!("{}/stacks", role.name),
                value: judged.told.into(),
            });
            if !judged.clock.is_empty() {
                measurements.push(Measurement {
                    case: case.name,
                    name: format!("{}/clock", role.name),
                    value: judged.clock.into(),
                });
            }
        }
        for (dut, role) in duts.iter_mut().zip(roles) {
            // What a device was found in after a boot that said no Hello:
            // beside the case's failure in the run's result.
            for value in dut.take_records() {
                let name = format!("{}/no-hello", role.name);
                let _ = writeln!(out, "  measure {name}: {value}");
                measurements.push(Measurement {
                    case: case.name,
                    name,
                    value,
                });
            }
        }
        for (index, (dut, role)) in duts.iter_mut().zip(roles).enumerate() {
            print_notes(dut, roles, role, notes);
            let Some(link) = dut.link() else {
                ended = Some(Ended::by(
                    Cause::Link,
                    device_reason(roles, role, "the device under test has no link".to_owned()),
                ));
                continue;
            };
            if let (Some(Some(request_id)), Some(boot)) = (lost.get(index), boots.get(index)) {
                print_link_probe(link, boot, *request_id, LINK_PROBE_TIMEOUT, out);
            }
        }
        let took = whole(clock.now().saturating_duration_since(began_at));
        let cancelled = oer_host_os_process::cancellation_requested();
        let verdict = match verdict.in_time(took, case.within) {
            Verdict::NotJudged(cause, reason) if cancelled && cause != Cause::Time => {
                Verdict::NotJudged(Cause::Cancelled, reason)
            }
            verdict => verdict,
        };
        record(
            Outcome {
                case: case.name,
                verdict,
                took: Some(took),
                within: case.within,
            },
            out,
        );
        ended = match unsettled {
            Some(reason) => Some(Ended::by(Cause::Stand, reason)),
            None if cancelled => Some(Ended::by(
                Cause::Cancelled,
                LinkError::Cancelled.to_string(),
            )),
            None => ended,
        };
        if ended.is_some() {
            break;
        }
        for (index, (dut, role)) in duts.iter().zip(roles).enumerate() {
            let (Some(link), Some(boot)) = (dut.link(), boots.get_mut(index)) else {
                break 'cases;
            };
            match link.boot(HELLO_TIMEOUT) {
                Ok(next) if next.boot_id != boot.boot_id => {
                    if next.hello.image != dut.image_crc32() {
                        let reason = format!(
                            "the board rebooted into image {:08x}, not the built {:08x}",
                            next.hello.image,
                            dut.image_crc32()
                        );
                        ended = Some(Ended::by(Cause::Link, device_reason(roles, role, reason)));
                        break 'cases;
                    }
                    print_previous_boot(link, &next, (dut.images(), dut.texts()), out);
                    *boot = next;
                    if let Some(slot) = unconfirmed.get_mut(index) {
                        *slot = None;
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    ended = Some(Ended::by(
                        Cause::Link,
                        device_reason(roles, role, error.to_string()),
                    ));
                    break 'cases;
                }
            }
        }
    }
    Run {
        outcomes,
        ended,
        measurements,
        endings: unconfirmed
            .iter()
            .map(|unconfirmed| Ending {
                unconfirmed: unconfirmed.is_some(),
            })
            .collect(),
    }
}

/// `duration` of the time contract as the standard library's.
const fn whole(duration: oer_portable_time_values::Duration) -> Duration {
    Duration::from_micros(duration.as_micros())
}

/// `reason`, named by `role` when the scenario has several devices.
fn device_reason(roles: &[Role], role: &Role, reason: String) -> String {
    if roles.len() > 1 {
        format!("{}: {reason}", role.name)
    } else {
        reason
    }
}

/// The results file of a run: first the source its images were built from,
/// then the scenario, each device's role, image, board and build, every
/// outcome and every measurement.
#[derive(serde::Serialize)]
pub(crate) struct ResultsFile {
    #[serde(flatten)]
    pub(crate) source: crate::source::Source,
    #[serde(flatten)]
    pub(crate) rest: serde_json::Map<String, serde_json::Value>,
}

/// A device of a run: its board and what its image was built with, as its
/// bundle records it.
pub(crate) struct Ran {
    /// The board's stand-file id.
    pub(crate) board: String,
    pub(crate) built: oer_build_image_bundle::BuildChoice,
    /// What the image's code was optimised for.
    pub(crate) level: oer_build_image_build::Level,
    /// The seed the image's code and read-only data were shuffled by.
    pub(crate) layout_seed: Option<std::num::NonZeroU32>,
    /// The names of the image's ELF files in the run's folder.
    pub(crate) elfs: Vec<String>,
    /// The checks of the linked image that it broke.
    pub(crate) broken: Vec<Broken>,
}

/// A check that a run's image did not pass: one that only reports, or any with `--diagnostic`.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub(crate) struct Broken {
    /// The check, and of which of the image's two ELFs.
    pub(crate) check: String,
    /// What it found.
    pub(crate) found: String,
}

impl Broken {
    pub(crate) fn of(report: &oer_build_image_report::Report) -> Vec<Self> {
        report
            .analysis
            .broken()
            .map(|gate| Self {
                check: format!("{} ({:?})", gate.check, gate.elf),
                found: gate.verdict.result().to_string(),
            })
            .collect()
    }
}

/// The end of a run's last line ([`WhenBroken::told`]).
fn told(scenario: &Scenario, devices: &[Ran], broken: WhenBroken) -> String {
    broken.told(scenario.roles().iter().zip(devices).map(|(role, device)| {
        let checks = device
            .broken
            .iter()
            .map(|broken| broken.check.as_str())
            .collect();
        (role.image, checks)
    }))
}

/// The results file of a run of `source`.
pub(crate) fn results(
    source: &crate::source::Source,
    scenario: &Scenario,
    devices: &[Ran],
    outcomes: &[Outcome],
    measurements: &[Measurement],
) -> ResultsFile {
    ResultsFile {
        source: source.clone(),
        rest: run_results(scenario, devices, outcomes, measurements),
    }
}

fn run_results(
    scenario: &Scenario,
    devices: &[Ran],
    outcomes: &[Outcome],
    measurements: &[Measurement],
) -> serde_json::Map<String, serde_json::Value> {
    let unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let devices = scenario
        .roles()
        .iter()
        .zip(devices)
        .map(|(role, device)| {
            serde_json::json!({
                "role": role.name,
                "image": role.image,
                "board": device.board,
                "build": device.built,
                "level": device.level.name(),
                "layout_seed": device.layout_seed,
                "elf": device.elfs,
                "broken_checks": device.broken,
            })
        })
        .collect::<Vec<_>>();
    let outcomes = outcomes
        .iter()
        .map(|outcome| {
            let mut told = serde_json::json!({
                "case": outcome.case,
                "verdict": outcome.verdict.word(),
                "reason": outcome.verdict.reason(),
                "seconds": outcome.took.map(|took| took.as_secs_f64()),
                "within": outcome.within.as_secs(),
            });
            if let (Some(cause), Some(told)) = (outcome.verdict.cause(), told.as_object_mut()) {
                told.insert("cause".to_owned(), serde_json::json!(cause));
            }
            told
        })
        .collect::<Vec<_>>();
    let measurements = measurements
        .iter()
        .map(|measurement| {
            serde_json::json!({
                "case": measurement.case,
                "name": measurement.name,
                "value": measurement.value,
            })
        })
        .collect::<Vec<_>>();
    [
        ("scenario", serde_json::Value::from(scenario.name)),
        ("devices", devices.into()),
        ("unix", unix.into()),
        ("outcomes", outcomes.into()),
        ("measurements", measurements.into()),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value))
    .collect()
}

/// How the lines of `role`'s device are named: by its role when the
/// scenario has several devices.
fn device_name<'a>(roles: &[Role], role: &'a Role) -> &'a str {
    if roles.len() > 1 { role.name } else { "device" }
}

/// Print to `out` the device's diagnostic lines not printed yet and how many
/// were lost.
fn print_notes(dut: &mut Dut<'_>, roles: &[Role], role: &Role, out: &mut dyn Write) {
    let said = dut.take_said();
    let name = device_name(roles, role);
    for line in said.lines {
        let _ = writeln!(out, "{name}: {}", line.shown);
    }
    if said.lost > 0 {
        let _ = writeln!(out, "{name}: {} diagnostic lines lost", said.lost);
    }
    let _ = out.flush();
}

/// Print to `out` whether the console of `boot` still answers after
/// `request_id` got no response, and how long it took: its base module
/// answers apart from the image's services, so an answer tells a stuck
/// service from a stopped console or a stalled line.
pub(crate) fn print_link_probe(
    link: &Link,
    boot: &Boot,
    request_id: u16,
    timeout: Duration,
    out: &mut dyn Write,
) {
    let asked = Instant::now();
    let line = match link.call(boot, GetLinkHealth, timeout) {
        Ok(health) => format!(
            "request {request_id}: the console answers after {:?}: {health:?}",
            asked.elapsed()
        ),
        Err(error) => format!("request {request_id}: the console does not answer: {error}"),
    };
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

/// Print to `out` how the boot before `next` ended: its reset reason, what
/// it left for the next boot, how many starts came in a row, and the
/// functions of `images` that hold the addresses it tells, and by `texts` the step that refused.
fn print_previous_boot(
    link: &Link,
    next: &Boot,
    (images, texts): (
        &[oer_board_host_link::Functions],
        Option<&oer_build_image_bundle::texts::Texts>,
    ),
    out: &mut dyn Write,
) {
    match link.call(next, GetBootStatus, HELLO_TIMEOUT) {
        Ok(evidence) => {
            let _ = writeln!(
                out,
                "boot {:016x}: the previous boot ended with reset {:?} (raw {}), {:?}, the harts {:x?}; starts in a row: {}",
                next.boot_id,
                evidence.reset_reason,
                evidence.raw_reset_reason,
                evidence.end,
                evidence.stood,
                evidence.starts
            );
            let refused = crate::examine::refused_by(&evidence, texts);
            for line in crate::examine::told_by(&evidence, images)
                .into_iter()
                .chain(refused)
            {
                let _ = writeln!(out, "  {line}");
            }
            if matches!(evidence.end, End::Exception(_)) {
                let lines = match link.call(next, GetCrashStack, HELLO_TIMEOUT) {
                    Ok(stack) => crate::examine::chain(&evidence, &stack, images)
                        .map_or_else(Vec::new, |chain| chain.lines),
                    Err(error) => vec![format!("it does not say its stack: {error}")],
                };
                for line in lines {
                    let _ = writeln!(out, "  {line}");
                }
            }
        }
        Err(error) => {
            let _ = writeln!(out, "boot {:016x}: no boot status: {error}", next.boot_id);
        }
    }
    let _ = out.flush();
}

/// Print one outcome as a line of `out`.
pub(crate) fn print(outcome: &Outcome, out: &mut dyn Write) {
    let _ = writeln!(out, "case {}: {}", outcome.case, outcome.verdict);
    let _ = out.flush();
}

/// The running `boot` of `link`, once it runs the image of identity `image_crc32` and
/// that image serves every service of `role`.
fn ready(link: &Link, boot: Boot, role: &Role, image_crc32: u32) -> Result<Boot, String> {
    if boot.hello.image != image_crc32 {
        return Err(format!(
            "the board runs image {:08x}, not the built {image_crc32:08x}",
            boot.hello.image
        ));
    }
    let served = keys::served(link, &boot).map_err(|error| format!("image keys: {error}"))?;
    let missing = keys::missing(role.services, &served);
    if missing.is_empty() {
        Ok(boot)
    } else {
        let missing = missing.iter().map(ToString::to_string).collect::<Vec<_>>();
        Err(format!(
            "the image does not serve the scenario's services: missing keys {}",
            missing.join(", ")
        ))
    }
}

/// Print the cleanup and the summary of `outcomes` to `out`, with the checks
/// that the images of `devices` broke and whether the run let them, which decide nothing; the
/// scenario's verdict: the one that outranks the others ([`Verdict`]). A run that `ended` early, and a
/// passing one whose `cleanup` was not clean, is not judged.
pub fn summary(
    scenario: &Scenario,
    (devices, broken): (&[Ran], WhenBroken),
    (outcomes, ended): (&[Outcome], Option<&Ended>),
    cleanup: Option<&Cleanup>,
    out: &mut impl Write,
) -> Verdict {
    let mut worst = match ended {
        Some(Ended { cause, reason }) => Verdict::NotJudged(*cause, reason.clone()),
        None if outcomes.is_empty() => Verdict::Skipped("no case ran".to_owned()),
        None => Verdict::Passed,
    };
    for outcome in outcomes {
        if outcome.verdict.rank() > worst.rank() {
            worst = outcome.verdict.clone();
        }
    }
    let problem = cleanup.and_then(Cleanup::problem);
    match (cleanup, &problem) {
        (Some(_), Some(problem)) => {
            let _ = writeln!(out, "cleanup: {problem}");
        }
        (Some(_), None) => {
            let _ = writeln!(out, "cleanup: clean");
        }
        (None, _) => {}
    }
    if let (Verdict::Passed, Some(problem)) = (&worst, &problem) {
        worst = Verdict::NotJudged(Cause::Stand, format!("cleanup: {problem}"));
    }
    // Those that passed are said also where there are none.
    let counts = ["passed", "failed", "defect", "not-judged", "skipped"]
        .into_iter()
        .map(|word| {
            let of_it = outcomes.iter().filter(|one| one.verdict.word() == word);
            (word, of_it.count())
        })
        .filter(|(word, count)| *count != 0 || *word == "passed")
        .map(|(word, count)| format!("{count} {}", word.replace('-', " ")))
        .collect::<Vec<_>>();
    let _ = writeln!(
        out,
        "scenario {}: {}{}",
        scenario.name,
        counts.join(", "),
        told(scenario, devices, broken)
    );
    worst
}
