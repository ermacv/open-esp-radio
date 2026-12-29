//! Running a scenario's cases on a connected device and its verdict.

use std::{
    io::Write,
    time::{Duration, Instant},
};

use oer_board_host_link::{Boot, BootStats, Counters, Health, Link, LinkError};
use oer_build_image_build::images::WhenBroken;
use oer_protocols_hil_protocol::{End, GetBootStatus, GetCrashStack};
use oer_protocols_host_link_wire::base::GetLinkHealth;

use crate::dut::{Device, Dut};
use crate::finish::{Cleanup, Ending};
use crate::operate::Equipment;
use crate::{Case, Cx, DeviceCx, Failure, Role, Scenario, keys};

/// How long the running boot may take to say Hello.
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// How long the link may take to answer after a request got no response.
const LINK_PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// What one case, or the stand before any case, came to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Outcome {
    /// The case's name; `None` for the stand and the device's readiness.
    pub case: Option<&'static str>,
    pub verdict: Verdict,
}

impl Outcome {
    /// The stand, the image or the link failed before the cases.
    pub fn stand(reason: String) -> Self {
        Self {
            case: None,
            verdict: Verdict::Incomplete(reason),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Verdict {
    Pass,
    Fail(String),
    Incomplete(String),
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
        match self {
            Self::Fail(own) if !judged.broken.is_empty() => {
                Self::Fail(format!("{own}; {}", say(&judged.broken)))
            }
            Self::Incomplete(own) if !judged.broken.is_empty() => {
                Self::Fail(format!("{}; {own}", say(&judged.broken)))
            }
            Self::Pass if !judged.broken.is_empty() => Self::Fail(say(&judged.broken)),
            Self::Pass if !judged.uncompared.is_empty() => Self::Incomplete(format!(
                "the stacks were not compared: {}",
                say(&judged.uncompared)
            )),
            own => own,
        }
    }

    /// The process exit code of a scenario whose worst outcome is this.
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Pass => 0,
            Self::Fail(_) => 1,
            Self::Incomplete(_) => 2,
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
    pub outcomes: Vec<Outcome>,
    pub measurements: Vec<Measurement>,
    /// How the cases left each device, in the scenario's order of roles,
    /// for finishing.
    pub endings: Vec<Ending>,
}

/// Run `cases` on `duts`, one a role of `scenario` in its order, after
/// checking that each runs its built image and that the image serves every
/// service of its role, printing each outcome to `out` as it is known and
/// each device's diagnostic lines to `notes` after each case. A case that
/// sees a reboot fails and the next one runs on the new boot; a request
/// without a response leaves the remaining cases incomplete. At the end each
/// device's lines not printed yet go to `notes`, and what its links counted
/// that tells of a loss to `out` ([`Counts::lines`]); they decide no verdict.
pub(crate) fn cases(
    duts: &mut [Dut<'_>],
    scenario: &Scenario,
    cases: &[&Case],
    equipment: &dyn Equipment,
    out: &mut impl Write,
    notes: &mut impl Write,
) -> Run {
    let run = run_cases(duts, scenario, cases, equipment, out, notes);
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
    cases: &[&Case],
    equipment: &dyn Equipment,
    out: &mut impl Write,
    notes: &mut impl Write,
) -> Run {
    let roles = scenario.roles();
    let mut outcomes = Vec::new();
    let mut measurements = Vec::new();
    let mut record = |outcome: Outcome, out: &mut dyn Write| {
        print(&outcome, out);
        outcomes.push(outcome);
    };
    let unready =
        |record: &mut dyn FnMut(Outcome, &mut dyn Write), reason: String, out: &mut dyn Write| {
            record(Outcome::stand(reason), out);
        };
    let endings = |duts: &[Dut<'_>]| vec![Ending { unconfirmed: false }; duts.len()];
    if roles.is_empty() || roles.len() != duts.len() {
        unready(
            &mut record,
            format!(
                "the scenario has {} devices under test and the stand gave {}",
                roles.len(),
                duts.len()
            ),
            out,
        );
        let endings = endings(duts);
        return Run {
            outcomes,
            measurements,
            endings,
        };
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
                unready(&mut record, device_reason(roles, role, reason), out);
                let endings = endings(duts);
                return Run {
                    outcomes,
                    measurements,
                    endings,
                };
            }
        }
    }
    let mut unconfirmed: Vec<Option<u16>> = vec![None; duts.len()];
    'cases: for case in cases {
        let mut lost: Vec<Option<u16>> = vec![None; duts.len()];
        let mut unsettled = None;
        let pending = roles
            .iter()
            .zip(&unconfirmed)
            .zip(&boots)
            .find_map(|((role, unconfirmed), boot)| unconfirmed.map(|id| (role, id, boot)));
        let verdict = if let Some((role, request_id, boot)) = pending {
            Verdict::Incomplete(device_reason(
                roles,
                role,
                format!(
                    "request {request_id} of boot {:016x} is unconfirmed",
                    boot.boot_id
                ),
            ))
        } else {
            for (dut, boot) in duts.iter_mut().zip(&boots) {
                dut.begin_profile(boot);
            }
            // A profile is of the boot its case began on.
            let began = boots.clone();
            let mut devices = duts
                .iter_mut()
                .zip(roles)
                .zip(boots.iter().cloned())
                .map(|((dut, role), boot)| DeviceCx::new(role.name, dut, boot));
            let (Some(first), others) = (devices.next(), devices.collect::<Vec<_>>()) else {
                break 'cases;
            };
            let mut cx = Cx::new(case.name, first, others, equipment);
            let verdict = match (case.run)(&mut cx) {
                Ok(()) => Verdict::Pass,
                Err(Failure::Fail(reason)) => Verdict::Fail(reason),
                Err(Failure::Incomplete(reason)) => Verdict::Incomplete(reason),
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
            verdict
        };
        let mut verdict = verdict;
        for (index, (dut, role)) in duts.iter_mut().zip(roles).enumerate() {
            // A request without an answer leaves the case without a pass already.
            if let (Some(None), Some(boot)) = (unconfirmed.get(index), boots.get(index)) {
                crate::dut::Device::ask_stacks(dut, boot);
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
                record(
                    Outcome {
                        case: Some(case.name),
                        verdict: verdict.clone(),
                    },
                    out,
                );
                record(
                    Outcome::stand(device_reason(
                        roles,
                        role,
                        "the device under test has no link".to_owned(),
                    )),
                    out,
                );
                break 'cases;
            };
            if let (Some(Some(request_id)), Some(boot)) = (lost.get(index), boots.get(index)) {
                print_link_probe(link, boot, *request_id, LINK_PROBE_TIMEOUT, out);
            }
        }
        record(
            Outcome {
                case: Some(case.name),
                verdict,
            },
            out,
        );
        if let Some(reason) = unsettled {
            record(Outcome::stand(reason), out);
            break;
        }
        if oer_os_process::cancellation_requested() {
            record(Outcome::stand(LinkError::Cancelled.to_string()), out);
            break;
        }
        for (index, (dut, role)) in duts.iter().zip(roles).enumerate() {
            let (Some(link), Some(boot)) = (dut.link(), boots.get_mut(index)) else {
                break 'cases;
            };
            match link.boot(HELLO_TIMEOUT) {
                Ok(next) if next.boot_id != boot.boot_id => {
                    if next.hello.image != dut.image_crc32() {
                        record(
                            Outcome::stand(device_reason(
                                roles,
                                role,
                                format!(
                                    "the board rebooted into image {:08x}, not the built {:08x}",
                                    next.hello.image,
                                    dut.image_crc32()
                                ),
                            )),
                            out,
                        );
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
                    record(
                        Outcome::stand(device_reason(roles, role, error.to_string())),
                        out,
                    );
                    break 'cases;
                }
            }
        }
    }
    Run {
        outcomes,
        measurements,
        endings: unconfirmed
            .iter()
            .map(|unconfirmed| Ending {
                unconfirmed: unconfirmed.is_some(),
            })
            .collect(),
    }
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
            let (verdict, reason) = match &outcome.verdict {
                Verdict::Pass => ("pass", None),
                Verdict::Fail(reason) => ("fail", Some(reason)),
                Verdict::Incomplete(reason) => ("incomplete", Some(reason)),
            };
            serde_json::json!({
                "case": outcome.case.unwrap_or("stand"),
                "verdict": verdict,
                "reason": reason,
            })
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
    let name = outcome.case.unwrap_or("stand");
    let line = match &outcome.verdict {
        Verdict::Pass => format!("case {name}: pass"),
        Verdict::Fail(reason) => format!("case {name}: fail: {reason}"),
        Verdict::Incomplete(reason) => format!("case {name}: incomplete: {reason}"),
    };
    let _ = writeln!(out, "{line}");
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
/// scenario's verdict: a failure over an incomplete case over a pass, and a
/// passing scenario whose `cleanup` was not clean is incomplete.
pub fn summary(
    scenario: &Scenario,
    (devices, broken): (&[Ran], WhenBroken),
    outcomes: &[Outcome],
    cleanup: Option<&Cleanup>,
    out: &mut impl Write,
) -> Verdict {
    let mut counts = [0_usize; 3];
    let mut worst = Verdict::Pass;
    for outcome in outcomes {
        let index = usize::from(outcome.verdict.exit_code());
        if let Some(count) = counts.get_mut(index) {
            *count += 1;
        }
        if outcome.verdict.exit_code() == 1
            || (outcome.verdict.exit_code() == 2 && worst == Verdict::Pass)
        {
            worst = outcome.verdict.clone();
        }
    }
    if outcomes.is_empty() {
        worst = Verdict::Incomplete("no case ran".to_owned());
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
    if let (Verdict::Pass, Some(problem)) = (&worst, &problem) {
        worst = Verdict::Incomplete(format!("cleanup: {problem}"));
    }
    let [passed, failed, incomplete] = counts;
    let _ = writeln!(
        out,
        "scenario {}: {passed} pass, {failed} fail, {incomplete} incomplete{}",
        scenario.name,
        told(scenario, devices, broken)
    );
    worst
}
