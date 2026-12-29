//! MEASURE (tasks/762, 762/3, not for a merge): the modem's reset lines pulsed with nothing
//! registered, and the registration and the reception behind it.

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{
    Burst, PassThreshold, Passes, Rate, SetPasses, TRIAL_ANALOG, TRIAL_SHARED, TRIAL_WORDS,
    TakeDown, TakeDownKind, TakenDown, To, Trial, TrialAsk, TrialGroup, TrialLines, TrialTable,
    Tried,
};

use crate::first_frame::{fresh_sender, target};
use crate::take_down::{again, fresh_receiver, traffic};
use crate::{BRING_UP, RECEIVER, SENDER, STEP, keep};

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

const ROW: usize = 6 + 48;

/// One cell: the passes of a second and a half at 25 ms under `burst`, each with its reading at `mhz`.
fn cell(cx: &mut Cx<'_>, name: &str, mhz: u16, burst: Option<Burst>) -> Result<(), Failure> {
    ask(cx, TrialAsk::Surroundings { mhz })?;
    let posted = match burst {
        Some(burst) => Some(cx.device(SENDER)?.post(burst)?),
        None => None,
    };
    std::thread::sleep(std::time::Duration::from_millis(60));
    let every = Passes::Every {
        millis: 25,
        threshold: PassThreshold::Zero,
    };
    cx.device(RECEIVER)?
        .call(SetPasses { passes: every }, STEP)?;
    std::thread::sleep(std::time::Duration::from_millis(1_400));
    let vendor = Passes::Vendor;
    let tally = cx
        .device(RECEIVER)?
        .call(SetPasses { passes: vendor }, STEP)?;
    if let Some(posted) = posted {
        let sent = cx
            .device(SENDER)?
            .wait(posted, std::time::Duration::from_secs(20))?;
        keep(cx, RECEIVER, &format!("around/{name}/sent"), &sent);
    }
    let mut words = Vec::new();
    let mut rows = 1;
    while words.len() < rows * ROW {
        let page = (words.len() / 40) as u16;
        let Tried::Page { pages, values, .. } = ask(cx, TrialAsk::Book { page })? else {
            return Err(Failure::Fail("no book".into()));
        };
        rows = usize::from(pages);
        if values.is_empty() {
            break;
        }
        words.extend(values);
    }
    words.truncate(rows * ROW);
    keep(cx, RECEIVER, &format!("around/{name}/tally"), &tally);
    keep(cx, RECEIVER, &format!("around/{name}/book"), &words);
    Ok(())
}

/// The readings of the surroundings: nobody sending, long frames back to back, and long frames with silence between, at
/// frequencies from the sender's own to 60 MHz off.
pub(crate) fn around(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut failed = Vec::new();
    let sender = begun(cx, &mut failed)?;
    let long = |frames, gap_micros| {
        Some(Burst {
            to: To::ProbeRequest { length: 1_400 },
            frames,
            gap_micros,
            rate: Rate::Ofdm6M,
        })
    };
    for round in 0..2 {
        for mhz in [2484, 2472, 2492, 2462, 2452, 2442, 2412] {
            cell(cx, &format!("silent-{mhz}-{round}"), mhz, None)?;
            cell(cx, &format!("steady-{mhz}-{round}"), mhz, long(800, 0))?;
        }
        cell(cx, &format!("gaps-2484-{round}"), 2484, long(200, 6_000))?;
    }
    for round in 2..10 {
        cell(cx, &format!("silent-2484-{round}"), 2484, None)?;
    }
    ask(cx, TrialAsk::Surroundings { mhz: 0 })?;
    let _ = sender;
    if let Err(reason) = traffic(cx)? {
        failed.push(format!("behind the readings: {reason}"));
    }
    verdict(&failed)
}
