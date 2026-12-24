//! MEASURE: R1, R2, R3 and R8 of `tasks/750`. The sender sends Trigger frames, which the host
//! builds; the receiver's MAC counts them and its answers.

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{
    self as service, FrameAwaits, FrameCipher, FrameSent, HeAsk, HeIs, HeWords, SendFrame,
};

use crate::first_frame::{fresh_receiver, fresh_sender, stop_receiver, target};
use crate::{RECEIVER, SENDER, STEP, keep};

/// The association identifier of the receiver.
pub(crate) const AID: u16 = 0x123;
const TIMES: u16 = 200;
/// Longer than the answer and its own.
const GAP_MICROS: u32 = 2_000;

/// A Trigger's kind (IEEE Std 802.11ax-2021, Table 9-29c).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    Basic = 0,
    MuBar = 2,
    MuRts = 3,
    Bsrp = 4,
}

/// Whether the answer minds the channel and the NAV (the CS Required subfield).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Sense {
    No,
    Required,
}

/// The L-SIG LENGTH of the answer (27.3.11.5, Equation (27-11), m = 2): 20 us, then 28 us of the
/// HE preamble with one 2x HE-LTF at 1.6 us, 20 symbols of 14.4 us and 16 us of extension are
/// 352 us; (352 - 20) / 4 x 3 - 3 - 2.
const UL_LENGTH: u64 = 244;

/// One Trigger for one user, without its FCS (IEEE Std 802.11ax-2021, 9.3.1.22).
pub(crate) fn trigger(
    kind: Kind,
    aid: u16,
    sense: Sense,
    receiver: [u8; 6],
    sender: [u8; 6],
) -> Vec<u8> {
    trigger_for(kind, &[(aid, WHOLE)], sense, receiver, sender)
}

/// The 242 tones of 20 MHz, and its two halves of 106 (IEEE Std 802.11ax-2021, Table 9-29i).
pub(crate) const WHOLE: u64 = 61;
pub(crate) const HALVES: [u64; 2] = [53, 54];

/// One Trigger for each of `users`, an identifier and its unit, in their order. For identifiers 0
/// and 2045 bits 26 to 31, zero here, offer one random-access unit and no more after it (Figure
/// 9-64f).
pub(crate) fn trigger_for(
    kind: Kind,
    users: &[(u16, u64)],
    sense: Sense,
    receiver: [u8; 6],
    sender: [u8; 6],
) -> Vec<u8> {
    let mut common = kind as u64;
    // RU 61 is the 242 tones of 20 MHz, bit 0 of the subfield zero (Table 9-29i); for an MU-RTS it
    // is the primary 20 MHz channel (9.3.1.22.5).
    if sense == Sense::Required {
        common |= 1 << 17;
    }
    if kind != Kind::MuRts {
        // 2x HE-LTF with 1.6 us of guard, one HE-LTF symbol, 0 dBm of the access point, a pre-FEC
        // padding factor of 4, the extension's disambiguity set (Equation (27-118): 16 us are more
        // than a symbol), the nine reserved bits of HE-SIG-A2 ones.
        common |= UL_LENGTH << 4 | 1 << 20 | 20 << 28 | 1 << 36 | 0x1ff << 54;
    }
    // SIFS, the answer and its signal extension, SIFS, an answer to it.
    let mut frame = vec![0x24, 0x00];
    frame.extend(480_u16.to_le_bytes());
    frame.extend(receiver);
    frame.extend(sender);
    frame.extend(common.to_le_bytes());
    for (aid, unit) in users {
        let mut user = u64::from(*aid) | unit << 13;
        if kind != Kind::MuRts {
            // BCC, HE-MCS 0, no DCM, the first stream alone, -50 dBm at the access point.
            user |= 60 << 32;
        }
        frame.extend(&user.to_le_bytes()[..5]);
        match kind {
            // One identifier in the answer, best effort (Figure 9-64g).
            Kind::Basic => frame.push(1 << 2),
            // A compressed BlockAckReq of identifier 0 from number 0 (Figure 9-64i, 9.3.1.7).
            Kind::MuBar => frame.extend([0x04, 0x00, 0x00, 0x00]),
            Kind::MuRts | Kind::Bsrp => {}
        }
    }
    // The Padding field, all ones: 21 us at 6 Mb/s, more than the 16 a station may ask for.
    frame.extend([0xff; 16]);
    frame
}

pub(crate) fn he(cx: &mut Cx<'_>, ask: HeAsk) -> Result<HeWords, Failure> {
    match cx.device(RECEIVER)?.call(ask, STEP)? {
        HeIs::Words(words) => Ok(words),
        refused => Err(Failure::Fail(format!("{ask:?}: {refused:?}"))),
    }
}

/// What a counter's half gained.
pub(crate) const fn gained(before: u32, after: u32, shift: u32) -> u16 {
    ((after >> shift) as u16).wrapping_sub((before >> shift) as u16)
}

/// The row's frames, and what the receiver's MAC made of them.
pub(crate) fn row(
    cx: &mut Cx<'_>,
    table: &mut Vec<serde_json::Value>,
    name: &str,
    octets: &[u8],
    before_each: &[u8],
) -> Result<(), Failure> {
    let before = he(cx, HeAsk::Read)?;
    let sent: FrameSent = cx.device(SENDER)?.call(
        SendFrame {
            octets: octets.iter().copied().collect(),
            cipher: FrameCipher::AsItIs,
            awaits: FrameAwaits::Nothing,
            before: before_each.iter().copied().collect(),
            times: TIMES,
            gap_micros: GAP_MICROS,
        },
        STEP,
    )?;
    let after = he(cx, HeAsk::Read)?;
    let line = serde_json::json!({
        "row": name,
        "sent": format!("{sent:?}"),
        "triggers": gained(before.counts[1], after.counts[1], 0),
        "answers": gained(before.counts[2], after.counts[2], 0),
        "qos_nulls": gained(before.counts[2], after.counts[2], 16),
        "word_39c": after.counts[0].wrapping_sub(before.counts[0]),
        "word_3a8": after.counts[3].wrapping_sub(before.counts[3]),
        "cts": after.tx_cts.wrapping_sub(before.tx_cts),
        "track": after.track.wrapping_sub(before.track),
        "trcts": after.trcts.wrapping_sub(before.trcts),
        "last": after.last.map(|word| format!("{word:08x}")),
        "last_changed": after.last != before.last,
    });
    println!("{line}");
    table.push(line);
    Ok(())
}

/// What of a Duration written by the host reaches the air: the frame as the receiver holds it.
fn durations(
    cx: &mut Cx<'_>,
    table: &mut Vec<serde_json::Value>,
    sender: [u8; 6],
    receiver: [u8; 6],
) -> Result<(), Failure> {
    const NOBODY: [u8; 6] = [0x02, 0x6f, 0x65, 0x72, 0x00, 0x02];
    let to = |control: [u8; 2], first: [u8; 6], second: &[u8], rest: &[u8]| {
        let mut frame = control.to_vec();
        frame.extend(30_000_u16.to_le_bytes());
        frame.extend(first);
        frame.extend(second);
        frame.extend(rest);
        frame
    };
    // The null data frame's third address and Sequence Control; the RTS and the CTS have none.
    let mut third = receiver.to_vec();
    third.extend([0x10, 0x20]);
    for (name, octets) in [
        ("CTS to nobody", to([0xc4, 0], NOBODY, &[], &[])),
        ("RTS to nobody", to([0xb4, 0], NOBODY, &sender, &[])),
        ("Null to nobody", to([0x48, 0], NOBODY, &sender, &third)),
        (
            "Null to the receiver",
            to([0x48, 0], receiver, &sender, &third),
        ),
        ("PS-Poll to nobody", to([0xa4, 0], NOBODY, &sender, &[])),
    ] {
        let posted = cx.device(RECEIVER)?.post(service::Window {
            millis: 400,
            record: service::Record::Counts,
        })?;
        std::thread::sleep(std::time::Duration::from_millis(60));
        let sent: FrameSent = cx.device(SENDER)?.call(
            SendFrame {
                octets: octets.iter().copied().collect(),
                cipher: FrameCipher::AsItIs,
                awaits: FrameAwaits::Nothing,
                before: Default::default(),
                times: 4,
                gap_micros: GAP_MICROS,
            },
            STEP,
        )?;
        let _counted: service::Windowed = cx.device(RECEIVER)?.wait(posted, STEP)?;
        let mut held = Vec::new();
        for index in 0..service::CAPTURES as u8 {
            match cx
                .device(RECEIVER)?
                .call(service::Captured { index }, STEP)?
            {
                service::CapturedIs::Frame(capture) => held.push(format!(
                    "{:02x?} duration {}",
                    &capture.octets[..2],
                    u16::from_le_bytes([capture.octets[2], capture.octets[3]])
                )),
                _ => break,
            }
        }
        let line =
            serde_json::json!({ "duration": name, "sent": format!("{sent:?}"), "held": held });
        println!("{line}");
        table.push(line);
    }
    Ok(())
}

/// How the sender's MAC ends an MU-RTS after which it awaits an answer: with the receiver installed
/// below, a CTS comes; here none does.
fn ends(
    cx: &mut Cx<'_>,
    table: &mut Vec<serde_json::Value>,
    of: &impl Fn(Kind, u16, Sense) -> Vec<u8>,
) -> Result<(), Failure> {
    for aid in [AID, AID + 1] {
        let mut ends = Vec::new();
        for _ in 0..6 {
            let sent: FrameSent = cx.device(SENDER)?.call(
                SendFrame {
                    octets: of(Kind::MuRts, aid, Sense::No).iter().copied().collect(),
                    cipher: FrameCipher::AsItIs,
                    awaits: FrameAwaits::Ack,
                    before: Default::default(),
                    times: 1,
                    gap_micros: 0,
                },
                STEP,
            )?;
            ends.push(format!("{sent:?}"));
        }
        let line = serde_json::json!({ "ends of MU-RTS": format!("{aid:#x}"), "ends": ends });
        println!("{line}");
        table.push(line);
    }
    Ok(())
}

pub(crate) fn state(table: &mut Vec<serde_json::Value>, name: &str, words: HeWords) {
    let line = serde_json::json!({
        "state": name,
        "words": words.state.map(|word| format!("{word:08x}")),
        "counts": words.counts.map(|word| format!("{word:08x}")),
        "last": words.last.map(|word| format!("{word:08x}")),
    });
    println!("{line}");
    table.push(line);
}

pub(crate) fn trigger_case(
    cx: &mut Cx<'_>,
    table: &mut Vec<serde_json::Value>,
) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let receiver = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    let of = |kind, aid, sense| trigger(kind, aid, sense, receiver, sender);
    let every = [Kind::Basic, Kind::Bsrp, Kind::MuBar, Kind::MuRts];

    let words = he(cx, HeAsk::Read)?;
    state(table, "after the start", words);
    durations(cx, table, sender, receiver)?;
    ends(cx, table, &of)?;
    for aid in [AID, 0, 2045] {
        for kind in every {
            row(
                cx,
                table,
                &format!("start {kind:?} {aid:#x}"),
                &of(kind, aid, Sense::No),
                &[],
            )?;
        }
    }

    let words = he(
        cx,
        HeAsk::Install {
            aid: AID,
            bssid: sender,
        },
    )?;
    state(table, "installed", words);
    ends(cx, table, &of)?;
    for kind in every {
        row(
            cx,
            table,
            &format!("installed {kind:?}"),
            &of(kind, AID, Sense::No),
            &[],
        )?;
    }
    for kind in every {
        row(
            cx,
            table,
            &format!("installed {kind:?}, another's"),
            &of(kind, AID + 1, Sense::No),
            &[],
        )?;
    }
    for aid in [0, 2045] {
        row(
            cx,
            table,
            &format!("installed Basic {aid:#x}"),
            &of(Kind::Basic, aid, Sense::No),
            &[],
        )?;
    }
    let words = he(cx, HeAsk::Tid(0))?;
    state(table, "identifier 0 counted", words);
    for kind in [Kind::Basic, Kind::Bsrp] {
        row(
            cx,
            table,
            &format!("counted {kind:?}"),
            &of(kind, AID, Sense::No),
            &[],
        )?;
    }
    for kind in every {
        row(
            cx,
            table,
            &format!("sensing {kind:?}"),
            &of(kind, AID, Sense::Required),
            &[],
        )?;
    }
    // A reservation of 30 ms before each: a CTS to nobody here, then to the access point.
    let reservation = |receiver: [u8; 6]| {
        let mut frame = vec![0xc4, 0x00];
        frame.extend(30_000_u16.to_le_bytes());
        frame.extend(receiver);
        frame
    };
    let stranger = reservation([0x02, 0x6f, 0x65, 0x72, 0x00, 0x02]);
    let own = reservation(sender);
    for (name, before) in [("a stranger's", &stranger), ("our network's", &own)] {
        for sense in [Sense::No, Sense::Required] {
            row(
                cx,
                table,
                &format!("{name} reservation, Basic, {sense:?}"),
                &of(Kind::Basic, AID, sense),
                before,
            )?;
        }
    }

    let opened = cx.device(RECEIVER)?.call(
        service::Agreement::Open {
            tid: 0,
            start: 0,
            window: 32,
        },
        STEP,
    )?;
    println!("an agreement: {opened:?}");
    for sense in [Sense::No, Sense::Required] {
        row(
            cx,
            table,
            &format!("agreed MuBar, {sense:?}"),
            &of(Kind::MuBar, AID, sense),
            &[],
        )?;
    }
    let _closed = cx.device(RECEIVER)?.call(service::Agreement::Close, STEP)?;

    let words = he(cx, HeAsk::Remove)?;
    state(table, "removed", words);
    for aid in [AID, 0, 2045] {
        for kind in every {
            row(
                cx,
                table,
                &format!("removed {kind:?} {aid:#x}"),
                &of(kind, aid, Sense::No),
                &[],
            )?;
        }
    }
    let words = he(cx, HeAsk::Forget)?;
    state(table, "forgotten", words);
    for kind in every {
        row(
            cx,
            table,
            &format!("forgotten {kind:?}"),
            &of(kind, AID, Sense::No),
            &[],
        )?;
    }
    stop_receiver(cx)
}

/// The case: what was seen is kept, whatever ended it.
pub(crate) fn case(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Vec::new();
    let ended = trigger_case(cx, &mut table);
    keep(cx, RECEIVER, "trigger", &table);
    ended
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trigger_for_two_has_each_user_with_its_dependent_part() {
        let users = [(0x124, HALVES[0]), (0x123, HALVES[1])];
        let two = trigger_for(Kind::Basic, &users, Sense::No, [0xff; 6], [2; 6]);
        assert_eq!(two.len(), 16 + 8 + 2 * (5 + 1) + 16);
        for (at, (aid, unit)) in [(24, users[0]), (30, users[1])] {
            let user = u32::from_le_bytes(two[at..at + 4].try_into().unwrap());
            assert_eq!(
                (user & 0xfff, user >> 13 & 0x7f),
                (u32::from(aid), unit as u32)
            );
            assert_eq!(two[at + 5], 1 << 2);
        }
        let probes = trigger_for(Kind::Bsrp, &users, Sense::No, [0xff; 6], [2; 6]);
        assert_eq!(probes.len(), 16 + 8 + 2 * 5 + 16);
    }

    #[test]
    fn a_basic_trigger_lies_as_the_standard_draws_it() {
        let frame = trigger(Kind::Basic, 0x123, Sense::Required, [1; 6], [2; 6]);
        assert_eq!(frame.len(), 16 + 8 + 5 + 1 + 16);
        assert_eq!(frame[..4], [0x24, 0x00, 0xe0, 0x01]);
        let common = u64::from_le_bytes(frame[16..24].try_into().unwrap());
        assert_eq!(common & 0xf, 0);
        assert_eq!(common >> 4 & 0xfff, 244);
        assert_eq!(common >> 17 & 1, 1);
        assert_eq!(common >> 20 & 3, 1);
        assert_eq!(common >> 28 & 0x3f, 20);
        assert_eq!(common >> 36 & 1, 1);
        assert_eq!(common >> 54, 0x1ff);
        let user = &frame[24..29];
        assert_eq!(u16::from_le_bytes([user[0], user[1]]) & 0xfff, 0x123);
        assert_eq!(
            (u32::from_le_bytes(user[..4].try_into().unwrap()) >> 13) & 0x7f,
            61
        );
        assert_eq!(user[4], 60);
    }
}
