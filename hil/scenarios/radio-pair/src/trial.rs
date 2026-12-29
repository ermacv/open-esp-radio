//! MEASURE (tasks/762, 762/3, not for a merge): the modem's reset lines pulsed with nothing
//! registered, and the registration and the reception behind it.

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{
    ExhaustedWait, PhyRecord, TRIAL_ANALOG, TRIAL_SHARED, TRIAL_WORDS, TakeDown, TakeDownKind,
    TakenDown, Trial, TrialAsk, TrialFailure, TrialGroup, TrialLines, TrialTable, Tried,
};

use crate::first_frame::{fresh_sender, target};
use crate::take_down::{again, fresh_receiver, traffic};
use crate::{BRING_UP, RECEIVER, STEP, keep};

fn ask(cx: &mut Cx<'_>, ask: TrialAsk) -> Result<Tried, Failure> {
    match cx.device(RECEIVER)?.call(Trial { ask }, STEP)? {
        Tried::Refused(refusal) => Err(Failure::Fail(format!("{ask:?}: {refusal:?}"))),
        tried => Ok(tried),
    }
}

/// A whole table, kept as `name` by its addresses.
fn kept(cx: &mut Cx<'_>, table: TrialTable, name: &str) -> Result<(), Failure> {
    let mut words = Vec::new();
    let mut next = 0_u16;
    loop {
        let Tried::Page { pages, values, .. } = ask(cx, TrialAsk::Page { table, page: next })?
        else {
            return Err(Failure::Fail(format!("{table:?}: no page")));
        };
        words.extend(values);
        next = next.saturating_add(1);
        if next >= pages {
            break;
        }
    }
    let named: Vec<(String, String)> = match table {
        TrialTable::Duty => words
            .iter()
            .enumerate()
            .map(|(at, word)| (at.to_string(), word.to_string()))
            .collect(),
        TrialTable::Analog => TRIAL_ANALOG
            .iter()
            .map(|(block, index)| format!("{block}:{index}"))
            .zip(words.iter().map(|word| format!("{word:#x}")))
            .collect(),
        TrialTable::Behind => TRIAL_SHARED
            .iter()
            .map(|address| format!("{address:#x}"))
            .zip(words.iter().map(|word| format!("{word:#x}")))
            .collect(),
        _ => TRIAL_WORDS
            .iter()
            .map(|address| format!("{address:#x}"))
            .zip(words.iter().map(|word| format!("{word:#x}")))
            .collect(),
    };
    keep(cx, RECEIVER, name, &named);
    Ok(())
}

/// What a registration left, RF open.
fn registered(cx: &mut Cx<'_>, name: &str) -> Result<(), Failure> {
    kept(cx, TrialTable::Now, &format!("trial/{name}/words"))?;
    kept(cx, TrialTable::Analog, &format!("trial/{name}/analog"))
}

fn down(cx: &mut Cx<'_>, name: &str) -> Result<(), Failure> {
    let kind = TakeDownKind::FromOpen;
    let taken = cx.device(RECEIVER)?.call(TakeDown { kind }, BRING_UP)?;
    keep(cx, RECEIVER, &format!("trial/{name}/taken"), &taken);
    match taken {
        TakenDown::Down { .. } => Ok(()),
        other => Err(Failure::Fail(format!("{name}: take-down: {other:?}"))),
    }
}

/// A question of its own for each group and for the pulse: the one without an answer names its step.
fn pulse(
    cx: &mut Cx<'_>,
    lines: TrialLines,
    groups: &[TrialGroup],
    name: &str,
) -> Result<(), Failure> {
    for group in groups {
        looked(cx, TrialTable::Before, *group, name)?;
    }
    let pulsed = ask(cx, TrialAsk::Pulse(lines))?;
    keep(cx, RECEIVER, &format!("trial/{name}/pulsed"), &pulsed);
    kept(cx, TrialTable::Behind, &format!("trial/{name}/behind"))?;
    for group in groups {
        looked(cx, TrialTable::After, *group, name)?;
    }
    kept(cx, TrialTable::Before, &format!("trial/{name}/before"))?;
    kept(cx, TrialTable::After, &format!("trial/{name}/after"))
}

fn looked(cx: &mut Cx<'_>, into: TrialTable, group: TrialGroup, name: &str) -> Result<(), Failure> {
    let step = format!("trial/{name}/{into:?}-{group:?}");
    keep(cx, RECEIVER, &step, &"asked");
    ask(cx, TrialAsk::Look { into, group }).map(drop)
}

/// Not the baseband's: their reading hangs with nothing registered.
const GROUPS: [TrialGroup; 3] = [
    TrialGroup::Shared,
    TrialGroup::Outside,
    TrialGroup::FrontEnd,
];

/// The receiver registered again, the sender's frames in a window, then its words.
fn next(
    cx: &mut Cx<'_>,
    sender: [u8; 6],
    name: &str,
    failed: &mut Vec<String>,
) -> Result<(), Failure> {
    let next = again(cx, sender)?;
    keep(cx, RECEIVER, &format!("trial/{name}/next"), &next);
    if let Err(reason) = next {
        failed.push(format!("{name}: {reason}"));
    }
    registered(cx, name)
}

fn begun(cx: &mut Cx<'_>, failed: &mut Vec<String>) -> Result<[u8; 6], Failure> {
    let sender = fresh_sender(cx, None)?;
    let (receiver, _) = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    if let Err(reason) = traffic(cx)? {
        failed.push(format!("first: {reason}"));
    }
    registered(cx, "first")?;
    Ok(sender)
}

fn verdict(failed: &[String]) -> Result<(), Failure> {
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}

/// `RST_CONF`'s readings, then the whole modem's line three times, each before a registration, a
/// registration without it before each.
pub(crate) fn modem(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut failed = Vec::new();
    let sender = begun(cx, &mut failed)?;
    for round in 0..3 {
        let name = format!("plain-{round}");
        down(cx, &name)?;
        if round == 0 {
            let read = ask(cx, TrialAsk::ResetConf)?;
            keep(cx, RECEIVER, "trial/reset-conf", &read);
        }
        next(cx, sender, &name, &mut failed)?;
        let name = format!("modem-{round}");
        down(cx, &name)?;
        pulse(cx, TrialLines::Modem, &GROUPS, &name)?;
        next(cx, sender, &name, &mut failed)?;
    }
    verdict(&failed)
}

/// Five registrations without the pulse and five behind it, by turns.
pub(crate) fn front_end(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut failed = Vec::new();
    let sender = begun(cx, &mut failed)?;
    for round in 0..5 {
        let name = format!("plain-{round}");
        down(cx, &name)?;
        next(cx, sender, &name, &mut failed)?;
        let name = format!("lines-{round}");
        down(cx, &name)?;
        pulse(cx, TrialLines::FrontEndAndMaster, &GROUPS, &name)?;
        next(cx, sender, &name, &mut failed)?;
    }
    verdict(&failed)
}

/// The whole modem's line with RF open, by turns with the same round without it.
pub(crate) fn up(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut failed = Vec::new();
    let sender = begun(cx, &mut failed)?;
    for round in 0..3 {
        for (kind, pulses) in [("still", false), ("up", true)] {
            let name = format!("{kind}-{round}");
            for at in ["one", "two"] {
                registered(cx, &format!("{name}/{at}"))?;
                crate::counters(cx, RECEIVER, &format!("trial/{name}/{at}/counters"))?;
            }
            if pulses {
                let pulsed = ask(cx, TrialAsk::Pulse(TrialLines::Modem))?;
                keep(cx, RECEIVER, &format!("trial/{name}/pulsed"), &pulsed);
            }
            registered(cx, &format!("{name}/behind"))?;
            crate::counters(cx, RECEIVER, &format!("trial/{name}/behind/counters"))?;
            if let Err(reason) = traffic(cx)? {
                failed.push(format!("{name}: the window behind: {reason}"));
            }
            crate::counters(cx, RECEIVER, &format!("trial/{name}/window/counters"))?;
            down(cx, &name)?;
            next(cx, sender, &name, &mut failed)?;
        }
    }
    verdict(&failed)
}

/// Twenty windows without a pulse and twenty right behind one, by turns: which of them stall.
pub(crate) fn stalls(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut failed = Vec::new();
    let sender = begun(cx, &mut failed)?;
    let mut told = Vec::new();
    for round in 0..20 {
        for pulses in [false, true] {
            if pulses {
                ask(cx, TrialAsk::Pulse(TrialLines::Modem))?;
            }
            let window = traffic(cx)?;
            told.push(serde_json::json!({
                "round": round,
                "pulse": pulses,
                "stalled": window.as_ref().err().map(|reason| reason.chars().take(60).collect::<String>()),
            }));
            if window.is_err() {
                let name = format!("stall-{round}-{pulses}");
                crate::counters(cx, RECEIVER, &format!("trial/{name}/counters"))?;
                registered(cx, &name)?;
                down(cx, &name)?;
                next(cx, sender, &name, &mut failed)?;
            }
        }
    }
    keep(cx, RECEIVER, "trial/stalls", &told);
    verdict(&failed)
}

/// A registration that failed, or the length of one that did not: its polls and its record.
#[derive(Clone, Copy, Debug, serde::Serialize)]
struct Failed {
    at: u32,
    ended_well: bool,
    polls: u32,
    micros: u32,
    record: PhyRecord,
    first: Option<ExhaustedWait>,
    loopback: Option<u8>,
    sdm: Option<u8>,
}

impl Failed {
    /// Its stage: the site and the transaction, by name; a registration that ended well has none.
    fn stage(&self) -> String {
        match (self.ended_well, self.first) {
            (true, _) => "none".to_owned(),
            (false, Some(last)) => format!("{:?}/{:?}", last.site, last.transaction),
            (false, None) => "unnamed".to_owned(),
        }
    }
}

fn fail(cx: &mut Cx<'_>, how: TrialFailure, at: u32) -> Result<Failed, Failure> {
    match ask(cx, TrialAsk::Fail { how, at })? {
        Tried::Registered {
            ended_well,
            polls,
            micros,
            record,
            first,
            loopback,
            sdm,
        } => Ok(Failed {
            at,
            ended_well,
            polls,
            micros,
            record,
            first,
            loopback,
            sdm,
        }),
        other => Err(Failure::Fail(format!("fail {how:?} at {at}: {other:?}"))),
    }
}

/// The first poll of each stretch of one stage that `how` reaches: between two numbers whose registrations fail at
/// different stages the middle is asked, until they are neighbours.
fn stages_of(cx: &mut Cx<'_>, how: TrialFailure, polls: u32) -> Result<Vec<Failed>, Failure> {
    let last = polls.saturating_sub(1);
    let mut asked = std::collections::BTreeMap::new();
    for at in [0, last] {
        let failed = fail(cx, how, at)?;
        asked.insert(at, failed);
    }
    let mut open = vec![(0, last)];
    // A stage between two of one name is not looked for by the halves: a grid finds the long ones.
    for step in 1..64 {
        let at = last / 64 * step;
        let failed = fail(cx, how, at)?;
        asked.insert(at, failed);
    }
    let known: Vec<u32> = asked.keys().copied().collect();
    open.clear();
    open.extend(known.windows(2).map(|pair| (pair[0], pair[1])));
    while let Some((low, high)) = open.pop() {
        if high.saturating_sub(low) < 2 || asked[&low].stage() == asked[&high].stage() {
            continue;
        }
        let middle = low + (high - low) / 2;
        let failed = fail(cx, how, middle)?;
        asked.insert(middle, failed);
        open.push((low, middle));
        open.push((middle, high));
    }
    keep(
        cx,
        RECEIVER,
        &format!("trial/asked-{how:?}"),
        &asked.values().collect::<Vec<_>>(),
    );
    let mut stages: Vec<Failed> = Vec::new();
    for failed in asked.into_values() {
        if stages
            .last()
            .is_none_or(|one: &Failed| one.stage() != failed.stage())
        {
            stages.push(failed);
        }
    }
    Ok(stages)
}

/// The stages of a registration that each way reaches, one failure behind another.
fn found(cx: &mut Cx<'_>) -> Result<Vec<(TrialFailure, Failed)>, Failure> {
    let whole = fail(cx, TrialFailure::Time, u32::MAX)?;
    keep(cx, RECEIVER, "trial/whole", &whole);
    let mut found = Vec::new();
    // Not the gate: with the master's clock closed the hart hangs at its first word.
    for how in [TrialFailure::Time] {
        for failed in stages_of(cx, how, whole.polls)? {
            if failed.ended_well {
                continue;
            }
            found.push((how, failed));
        }
    }
    let named: Vec<_> = found
        .iter()
        .map(|(how, failed)| (format!("{how:?}"), failed.at, failed.stage()))
        .collect();
    keep(cx, RECEIVER, "trial/stages", &named);
    Ok(found)
}

/// The stages alone, and one good registration behind them all.
pub(crate) fn stages(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut failed = Vec::new();
    let sender = begun(cx, &mut failed)?;
    down(cx, "first")?;
    found(cx)?;
    next(cx, sender, "behind-all", &mut failed)?;
    verdict(&failed)
}

/// A failure at each stage and a good registration behind each; then the same with the lines pulsed
/// between the two. Five plain registrations before each half and behind the last.
pub(crate) fn fails(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut failed = Vec::new();
    let sender = begun(cx, &mut failed)?;
    down(cx, "first")?;
    let found = found(cx)?;
    let plain = |cx: &mut Cx<'_>, half: &str, failed: &mut Vec<String>| {
        for round in 0..5 {
            let name = format!("plain-{half}-{round}");
            next(cx, sender, &name, failed)?;
            down(cx, &name)?;
        }
        Ok::<(), Failure>(())
    };
    for pulsed in [false, true] {
        let half = if pulsed { "pulsed" } else { "left" };
        plain(cx, half, &mut failed)?;
        for (how, stage) in &found {
            let name = format!("{half}-{how:?}-{}", stage.at);
            let again = fail(cx, *how, stage.at)?;
            keep(cx, RECEIVER, &format!("trial/{name}/failed"), &again);
            if again.ended_well {
                failed.push(format!("{name}: it did not fail"));
            }
            if pulsed {
                ask(cx, TrialAsk::Pulse(TrialLines::FrontEndAndMaster))?;
            }
            next(cx, sender, &name, &mut failed)?;
            down(cx, &name)?;
        }
    }
    plain(cx, "end", &mut failed)?;
    verdict(&failed)
}

/// The polls around the writes of the TX IQ's loopback.
fn loopback_polls(found: &[(TrialFailure, Failed)]) -> std::collections::BTreeSet<u32> {
    let begins = |site: &str, last: bool| {
        let mut at = found
            .iter()
            .filter(|(_, one)| one.stage().starts_with(site))
            .map(|(_, one)| one.at);
        if last { at.next_back() } else { at.next() }
    };
    let next_of = |at: u32| found.iter().map(|(_, one)| one.at).find(|next| *next > at);
    let mut polls = std::collections::BTreeSet::new();
    for begin in [
        begins("TxIqField", true),
        begins("RxIqLoopback", false),
        begins("RxIqLoopback", true),
    ]
    .into_iter()
    .flatten()
    {
        polls.extend(begin.saturating_sub(2)..begin + 8);
        if let Some(end) = next_of(begin) {
            polls.extend(end.saturating_sub(8)..end + 2);
        }
    }
    polls
}

/// A registration that begins from known values: failures around the loopback's writes, in the first frequency's
/// setting and at each stage, a good registration behind each, and one that nothing failed before between
/// every two.
pub(crate) fn known(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut failed = Vec::new();
    let sender = begun(cx, &mut failed)?;
    down(cx, "first")?;
    let found = found(cx)?;
    let mut polls: Vec<(&str, u32)> = loopback_polls(&found)
        .into_iter()
        .map(|at| ("loop", at))
        .collect();
    if let Some(first) = found
        .iter()
        .find(|(_, one)| one.stage().starts_with("CrystalDutyFrequency"))
    {
        polls.extend((first.1.at..first.1.at + 30).map(|at| ("sdm", at)));
    }
    polls.extend(found.iter().map(|(_, one)| ("stage", one.at)));
    for (round, (kind, at)) in polls.into_iter().enumerate() {
        let name = format!("{kind}-{at}");
        let one = fail(cx, TrialFailure::Time, at)?;
        keep(cx, RECEIVER, &format!("trial/{name}/failed"), &one);
        next(cx, sender, &name, &mut failed)?;
        down(cx, &name)?;
        let name = format!("plain-{round}");
        next(cx, sender, &name, &mut failed)?;
        down(cx, &name)?;
    }
    verdict(&failed)
}

/// The same rounds with the known values written and without, in turn in one boot: a registration that nothing failed
/// before, one behind a failure around the loopback's writes, one behind a failure of a stage.
pub(crate) fn compared(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut failed = Vec::new();
    let sender = begun(cx, &mut failed)?;
    down(cx, "first")?;
    let found = found(cx)?;
    let around: Vec<u32> = loopback_polls(&found).into_iter().collect();
    let stages: Vec<u32> = found
        .iter()
        .map(|(_, one)| one.at)
        .filter(|at| *at > 100)
        .collect();
    for round in 0..30_usize {
        for (arm, how) in [("skip", TrialFailure::Skip), ("write", TrialFailure::Write)] {
            fail(cx, how, u32::MAX)?;
            let name = format!("{arm}plain-{round}");
            next(cx, sender, &name, &mut failed)?;
            down(cx, &name)?;
            for (kind, polls) in [("loop", &around), ("stage", &stages)] {
                let Some(at) = polls.get(round % polls.len().max(1)) else {
                    continue;
                };
                let name = format!("{arm}{kind}-{at}");
                let one = fail(cx, TrialFailure::Time, *at)?;
                keep(cx, RECEIVER, &format!("trial/{name}/failed"), &one);
                next(cx, sender, &name, &mut failed)?;
                down(cx, &name)?;
            }
        }
    }
    verdict(&failed)
}

/// One registration whose search of the crystal's duty begins at `start`, and what it measured.
fn duty_of(cx: &mut Cx<'_>, start: u8, name: &str) -> Result<(), Failure> {
    let one = fail(cx, TrialFailure::Start(start), u32::MAX)?;
    keep(cx, RECEIVER, &format!("duty/{name}/registration"), &one);
    kept(cx, TrialTable::Duty, &format!("duty/{name}/powers"))
}

/// The first registration of this boot.
pub(crate) fn duty_first(cx: &mut Cx<'_>) -> Result<(), Failure> {
    duty_of(cx, 64, "first")
}

/// Registrations in a row, in turn: the search from what stands there, as the vendor's, and from two stated
/// values.
pub(crate) fn duty_warm(cx: &mut Cx<'_>) -> Result<(), Failure> {
    for round in 0..12 {
        duty_of(cx, 64, &format!("found-{round}"))?;
        duty_of(cx, 63, &format!("from63-{round}"))?;
        duty_of(cx, 24, &format!("from24-{round}"))?;
    }
    // The walk alone: nothing stated between them.
    for round in 0..12 {
        duty_of(cx, 64, &format!("walk-{round}"))?;
    }
    Ok(())
}
