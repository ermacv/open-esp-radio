//! MEASURE: the second session of `tasks/752`: the paddings' word, and a station joined by HT whose
//! MAC counts a TID's frames.

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{Agreed, Agreement, FrameSent, HeAsk, HeIs, HeWords, SendFrame};

use crate::first_frame::stop_receiver;
use crate::stream::{brought_up, he_constellations};
use crate::{Addresses, RECEIVER, SENDER, STEP, keep};

const AID: u16 = 0x123;
/// Best effort.
const TID: u8 = 0;
const TIMES: u16 = 200;
/// The L-SIG LENGTH of the answer (IEEE Std 802.11ax-2021, 27.3.11.5, Equation (27-11), m = 2).
const UL_LENGTH: u64 = 244;

fn he(cx: &mut Cx<'_>, ask: HeAsk) -> Result<HeWords, Failure> {
    match cx.device(RECEIVER)?.call(ask, STEP)? {
        HeIs::Words(words) => Ok(words),
        refused => Err(Failure::Fail(format!("{ask:?}: {refused:?}"))),
    }
}

fn he_sender(cx: &mut Cx<'_>, ask: HeAsk) -> Result<HeWords, Failure> {
    match cx.device(SENDER)?.call(ask, STEP)? {
        HeIs::Words(words) => Ok(words),
        refused => Err(Failure::Fail(format!("{ask:?}: {refused:?}"))),
    }
}

fn hex(words: &HeWords) -> serde_json::Value {
    serde_json::json!({
        "state": words.state.map(|word| format!("{word:08x}")),
        "more": words.more.map(|word| format!("{word:08x}")),
    })
}

pub(crate) fn paddings(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let Addresses { receiver, .. } = brought_up(cx)?;
    let mut failed = Vec::new();
    let mut words = |cx: &mut Cx<'_>, name: &str, ask, expected: u32| -> Result<(), Failure> {
        let read = he_sender(cx, ask)?;
        keep(cx, SENDER, &format!("paddings/{name}-words"), &hex(&read));
        let [_, _, _, _, padding, ..] = read.state;
        println!("measure {name}: 0xc90 {padding:08x}");
        if padding != expected {
            failed.push(format!(
                "{name}: 0xc90 is {padding:08x}, not {expected:08x}"
            ));
        }
        Ok(())
    };
    words(cx, "P0", HeAsk::Read, 0)?;
    let install = |paddings| HeAsk::Install {
        aid: AID,
        bssid: receiver,
        paddings,
    };
    let mut streams = he_constellations(cx, "P0")?;
    words(cx, "P1", install([0, 1, 1, 2, 2]), 0x0108_2100)?;
    streams.extend(he_constellations(cx, "P1")?);
    words(cx, "P2", install([2; 5]), 0x0108_4210)?;
    streams.extend(he_constellations(cx, "P2")?);
    failed.extend(streams);
    stop_receiver(cx)?;
    ended(&failed)
}

fn ended(failed: &[String]) -> Result<(), Failure> {
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Basic = 0,
    MuBar = 2,
    Bsrp = 4,
}

/// One Trigger to everybody for one user over the 242 tones, without its FCS (IEEE Std
/// 802.11ax-2021, 9.3.1.22), no carrier sense asked.
fn trigger(kind: Kind, aid: u16, sender: [u8; 6]) -> Vec<u8> {
    let common = kind as u64 | UL_LENGTH << 4 | 1 << 20 | 20 << 28 | 1 << 36 | 0x1ff << 54;
    let mut frame = vec![0x24, 0x00];
    frame.extend(480_u16.to_le_bytes());
    frame.extend([0xff; 6]);
    frame.extend(sender);
    frame.extend(common.to_le_bytes());
    // BCC, HE-MCS 0, no DCM, the first stream alone, -50 dBm at the access point.
    let user = u64::from(aid) | 61 << 13 | 60 << 32;
    frame.extend(&user.to_le_bytes()[..5]);
    match kind {
        Kind::Basic => frame.push(1 << 2),
        // A compressed BlockAckReq of identifier 0 from number 0 (Figure 9-64i, 9.3.1.7).
        Kind::MuBar => frame.extend([0x04, 0x00, 0x00, 0x00]),
        Kind::Bsrp => {}
    }
    frame.extend([0xff; 16]);
    frame
}

/// `TIMES` Triggers, and how many answers the receiver's MAC counted.
fn row(cx: &mut Cx<'_>, name: &str, octets: &[u8]) -> Result<u16, Failure> {
    let before = he(cx, HeAsk::Read)?;
    let sent: FrameSent = cx.device(SENDER)?.call(
        SendFrame {
            octets: octets.iter().copied().collect(),
            times: TIMES,
            gap_micros: 2_000,
        },
        STEP,
    )?;
    let after = he(cx, HeAsk::Read)?;
    let gained = |at: fn(&HeWords) -> u32, shift: u32| {
        ((at(&after) >> shift) as u16).wrapping_sub((at(&before) >> shift) as u16)
    };
    let answers = gained(|words| words.counts[2], 0);
    let line = serde_json::json!({
        "row": name,
        "sent": format!("{sent:?}"),
        "triggers": gained(|words| words.counts[1], 0),
        "answers": answers,
        "qos_nulls": gained(|words| words.counts[2], 16),
        "word_39c": after.counts[0].wrapping_sub(before.counts[0]),
        "word_3a8": after.counts[3].wrapping_sub(before.counts[3]),
    });
    println!("measure {line}");
    keep(cx, RECEIVER, &format!("tid-of-ht/{name}"), &line);
    if sent
        != (FrameSent::Several {
            went: TIMES,
            rest: 0,
        })
    {
        return Err(Failure::Fail(format!("{name}: {sent:?}")));
    }
    Ok(answers)
}

/// T: a station joined by HT whose MAC counts TID 0, then the control in the same boot.
pub(crate) fn tid_of_ht(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut failed = Vec::new();
    for boot in 0..2 {
        let Addresses { sender, .. } = brought_up(cx)?;
        let started = he(cx, HeAsk::Read)?;
        keep(
            cx,
            RECEIVER,
            &format!("tid-of-ht/{boot}-started"),
            &hex(&started),
        );
        println!("measure started: {}", hex(&started));
        let open = Agreement::Open {
            entry: 0,
            tid: TID,
            start: 0,
            window: 64,
        };
        match cx.device(RECEIVER)?.call(open, STEP)? {
            Agreed::Entry(_) => {}
            other => return Err(Failure::Fail(format!("agreement: {other:?}"))),
        }
        let _joined = he(cx, HeAsk::Join { bssid: sender })?;
        let set = he(cx, HeAsk::Tid(TID))?;
        keep(cx, RECEIVER, &format!("tid-of-ht/{boot}-set"), &hex(&set));
        println!("measure set: {}", hex(&set));
        for kind in [Kind::Basic, Kind::MuBar] {
            for aid in [0, 2045, AID] {
                let name = format!("{boot}-ht-{kind:?}-{aid}");
                let answers = row(cx, &name, &trigger(kind, aid, sender))?;
                if answers != 0 {
                    failed.push(format!("{name}: {answers} answers"));
                }
            }
        }
        let install = HeAsk::Install {
            aid: AID,
            bssid: sender,
            paddings: [2; 5],
        };
        let installed = he(cx, install)?;
        keep(
            cx,
            RECEIVER,
            &format!("tid-of-ht/{boot}-installed"),
            &hex(&installed),
        );
        for kind in [Kind::Basic, Kind::MuBar] {
            let name = format!("{boot}-control-{kind:?}");
            let answers = row(cx, &name, &trigger(kind, AID, sender))?;
            if answers < TIMES / 10 * 9 {
                failed.push(format!("{name}: {answers} answers, no control"));
            }
        }
        stop_receiver(cx)?;
    }
    ended(&failed)
}

/// N: an association, the leave by the unit's operation, and the association again.
pub(crate) fn he_leave(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut failed = Vec::new();
    for boot in 0..2 {
        let Addresses { sender, .. } = brought_up(cx)?;
        let started = he(cx, HeAsk::Read)?;
        println!("measure started: {}", hex(&started));
        let open = Agreement::Open {
            entry: 0,
            tid: TID,
            start: 0,
            window: 64,
        };
        match cx.device(RECEIVER)?.call(open, STEP)? {
            Agreed::Entry(_) => {}
            other => return Err(Failure::Fail(format!("agreement: {other:?}"))),
        }
        for (when, leaves) in [("first", true), ("again", false)] {
            let _installed = he(
                cx,
                HeAsk::Install {
                    aid: AID,
                    bssid: sender,
                    paddings: [2; 5],
                },
            )?;
            let _counted = he(cx, HeAsk::Tid(TID))?;
            for kind in [Kind::Basic, Kind::Bsrp, Kind::MuBar] {
                let name = format!("{boot}-{when}-{kind:?}");
                let answers = row(cx, &name, &trigger(kind, AID, sender))?;
                if answers < TIMES / 10 * 9 {
                    failed.push(format!("{name}: {answers} answers"));
                }
            }
            if !leaves {
                continue;
            }
            let left = he(cx, HeAsk::Leave)?;
            println!("measure left: {}", hex(&left));
            keep(
                cx,
                RECEIVER,
                &format!("he-leave/{boot}-words"),
                &serde_json::json!({ "started": hex(&started), "left": hex(&left) }),
            );
            // 0x004 is the ninth: its BSSID and their check are the network's.
            for (at, (left, started)) in left.state.into_iter().zip(started.state).enumerate() {
                let compared = if at == 8 { 0x7fff_0000 } else { u32::MAX };
                if (left ^ started) & compared != 0 {
                    failed.push(format!(
                        "{boot}: word {at} is {left:08x}, not {started:08x}"
                    ));
                }
            }
            for kind in [Kind::Basic, Kind::Bsrp, Kind::MuBar] {
                for aid in [0, 2045, AID] {
                    let name = format!("{boot}-left-{kind:?}-{aid}");
                    let answers = row(cx, &name, &trigger(kind, aid, sender))?;
                    if answers != 0 {
                        failed.push(format!("{name}: {answers} answers"));
                    }
                }
            }
        }
        stop_receiver(cx)?;
    }
    ended(&failed)
}

/// B: the TID's bit by the port's writes of an agreement, on an HT link, then on an HE one.
pub(crate) fn tid_by_port(cx: &mut Cx<'_>) -> Result<(), Failure> {
    const OTHER: u8 = 5;
    let mut failed = Vec::new();
    for boot in 0..2 {
        let Addresses { sender, .. } = brought_up(cx)?;
        for link in ["ht", "he"] {
            let ask = match link {
                "ht" => HeAsk::Join { bssid: sender },
                _ => HeAsk::Install {
                    aid: AID,
                    bssid: sender,
                    paddings: [2; 5],
                },
            };
            let _joined = he(cx, ask)?;
            let open = |entry, tid| Agreement::Open {
                entry,
                tid,
                start: 0,
                window: 64,
            };
            let trigger = trigger(Kind::MuBar, AID, sender);
            for (at, (request, expected)) in [
                (open(0, TID), 0x0000_2000),
                (open(1, OTHER), 0x0004_2000),
                (Agreement::Close { entry: 1 }, 0x0000_2000),
                (Agreement::Close { entry: 0 }, 0),
            ]
            .into_iter()
            .enumerate()
            {
                match cx.device(RECEIVER)?.call(request, STEP)? {
                    Agreed::Entry(_) => {}
                    other => return Err(Failure::Fail(format!("agreement: {other:?}"))),
                }
                let [_, _, _, _, _, _, word, ..] = he(cx, HeAsk::Read)?.state;
                println!("measure {boot} {link} {request:?}: 0xdb8 {word:08x}");
                keep(
                    cx,
                    RECEIVER,
                    &format!("tid-by-port/{boot}-{link}-{at}"),
                    &serde_json::json!({ "request": format!("{request:?}"), "word": format!("{word:08x}") }),
                );
                if word != expected {
                    failed.push(format!(
                        "{boot} {link} {at}: {word:08x}, not {expected:08x}"
                    ));
                }
                // The first agreement alone runs, and none.
                if at == 0 || at == 3 {
                    let name = format!("{boot}-{link}-{at}-mu-bar");
                    let answers = row(cx, &name, &trigger)?;
                    let holds = match (link, at) {
                        ("he", 0) => answers >= TIMES / 10 * 9,
                        _ => answers == 0,
                    };
                    if !holds {
                        failed.push(format!("{name}: {answers} answers"));
                    }
                }
            }
        }
        stop_receiver(cx)?;
    }
    ended(&failed)
}
