//! Measure branch: frames whose octets the host writes, and words of the MAC.
#![allow(clippy::all, clippy::pedantic)]

use oer_hil_host_harness::{Case, Cx, Failure, Group, Need};
use oer_hil_services_wifi_port::{
    Agree, AskRefusals, Category, Join, Key, Long, Move, PAYLOAD, Pace, Protection, Put, Rate,
    Refusals, Send, SetRate, Stay, Traffic, Width, Word, Write, payload,
};
use oer_protocols_ieee80211_wire::channel::{ChannelWidth, Ghz2_4Channel};

use crate::{AP, STATIONS, STEP, boot, ear, join, keep, start, start_bss, take};

const CHANNEL: Ghz2_4Channel = match Ghz2_4Channel::new(crate::HOME, ChannelWidth::Mhz20) {
    Ok(channel) => channel,
    Err(_) => panic!("a channel"),
};

pub(crate) const CASES: Group = Group::for_role(
    AP,
    &["access-point"],
    &[
        Case {
            name: "second-channel",
            run: second_channel,
        },
        Case {
            name: "line-pairs",
            run: line_pairs,
        },
        Case {
            name: "answer-bits",
            run: answer_bits,
        },
        Case {
            name: "last-buffer",
            run: last_buffer,
        },
        Case {
            name: "halves",
            run: halves,
        },
        Case {
            name: "rts-unanswered",
            run: rts_unanswered,
        },
        Case {
            name: "clock-and-halves",
            run: clock_and_halves,
        },
        Case {
            name: "written-frames",
            run: written_frames,
        },
        Case {
            name: "words-beside-keys",
            run: words_beside_keys,
        },
    ],
)
.leasing(&NEEDS);
const NEEDS: [Need; 2] = ear::needs(WIDE);

type Mac = [u8; 6];
const FOREIGN: Mac = [0x32, 0x11, 0x22, 0x33, 0x44, 0x55];
const ALL: Mac = [0xff; 6];

fn header(fc: [u8; 2], a: [Mac; 3], sequence: u16) -> Vec<u8> {
    let mut frame = fc.to_vec();
    frame.extend([0, 0]);
    frame.extend(a.concat());
    frame.extend(sequence.to_le_bytes());
    frame
}

fn write(
    cx: &mut Cx<'_>,
    role: &str,
    as_data: bool,
    attempts: u8,
    mpdu: &[u8],
) -> Result<String, Failure> {
    for (n, part) in mpdu.chunks(32).enumerate() {
        let mut octets = [0; 32];
        octets[..part.len()].copy_from_slice(part);
        cx.device(role)?.call(
            Put {
                at: (n * 32) as u16,
                octets,
            },
            STEP,
        )?;
    }
    let length = mpdu.len() as u16;
    let wrote = cx.device(role)?.call(
        Write {
            at: 0,
            as_data,
            attempts,
            length,
        },
        STEP,
    )?;
    Ok(format!("{wrote:?}"))
}

fn word(cx: &mut Cx<'_>, role: &str, at: u16, write: Option<u32>) -> Result<u32, Failure> {
    Ok(cx.device(role)?.call(Word { at, write }, STEP)?.0)
}

fn refusals(cx: &mut Cx<'_>, role: &str) -> Result<[u16; 17], Failure> {
    let Refusals(all) = cx.device(role)?.call(AskRefusals {}, STEP)?;
    Ok(all)
}

/// The units that came since `from`, as `fc sequence-control a1 a2 a3 length`.
fn seen(cx: &mut Cx<'_>, role: &str, from: &mut u32) -> Result<Vec<String>, Failure> {
    std::thread::sleep(std::time::Duration::from_millis(30));
    let now = word(cx, role, 0x8000, None)?;
    let mut all = Vec::new();
    for one in *from..now {
        let slot = (one % 128) as u16 * 2 + 0x8001;
        let first = word(cx, role, slot, None)?.to_le_bytes();
        let [a1, a2, a3, long] = word(cx, role, slot + 1, None)?.to_le_bytes();
        all.push(format!(
            "{:02x}{:02x} seq {} frag {} a1 {a1:02x} a2 {a2:02x} a3 {a3:02x} {long}",
            first[0],
            first[1],
            u16::from_le_bytes([first[2], first[3]]) >> 4,
            first[2] & 15,
        ));
    }
    *from = now;
    Ok(all)
}

fn msdu(number: u16) -> Vec<u8> {
    let mut all = vec![0xaa, 0xaa, 3, 0, 0, 0, 0x88, 0xb5];
    all.extend(payload(number, PAYLOAD));
    all
}

/// One row: what the ends said, what came out of the receiver's ring, what it gave and refused.
fn row(
    cx: &mut Cx<'_>,
    name: &str,
    (from, to): (&str, &str),
    at: &mut u32,
    run: impl FnOnce(&mut Cx<'_>) -> Result<Vec<String>, Failure>,
) -> Result<(), Failure> {
    take(cx, to)?;
    let _old = seen(cx, to, at)?;
    let before = refusals(cx, to)?;
    let ends = run(cx)?;
    let came = seen(cx, to, at)?;
    let after = refusals(cx, to)?;
    let taken = take(cx, to)?;
    let refused: Vec<u16> = after
        .iter()
        .zip(before)
        .map(|(a, b)| a.wrapping_sub(b))
        .collect();
    let said = serde_json::json!({
        "ends": ends, "came": came, "refused": refused, "whole": taken.from.map(|of| of.whole),
        "mismatched": taken.from.map(|of| of.mismatched),
    });
    println!("{name}: {said}");
    keep(cx, from, &format!("written/{name}"), &said);
    Ok(())
}

fn linked(cx: &mut Cx<'_>, protection: Protection) -> Result<(Mac, Mac), Failure> {
    let [b, _] = STATIONS;
    boot(cx)?;
    let ap = start(cx, AP)?.access_point;
    let own = start(cx, b)?.station;
    start_bss(cx, AP, protection)?;
    for (role, peer) in [(AP, own), (b, ap)] {
        join(
            cx,
            role,
            Join {
                at: 0,
                peer,
                protection,
                traffic: Traffic::Qos,
            },
        )?;
    }
    Ok((ap, own))
}

fn written_frames(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [b, _] = STATIONS;
    let (ap, own) = linked(cx, Protection::Open)?;
    let listening = ear::listens(cx, "written.pcap", CHANNEL)?;
    let mut at = 0;
    let mut at_b = 0;
    let data = |fc1: u8, sequence: u16, qos: u8| {
        let mut frame = header([0x88, fc1], [ap, own, ap], sequence);
        frame.extend([qos, 0]);
        frame
    };
    row(cx, "fragments", (b, AP), &mut at, |cx| {
        let mut ends = Vec::new();
        for n in 0..20_u16 {
            let whole = msdu(n);
            let (one, two) = whole.split_at(104);
            let sequence = (0x700 + n) << 4;
            for (flags, fragment, part) in [(0x05, 0, one), (0x01, 1, two), (0x09, 1, two)] {
                let mut frame = data(flags, sequence | fragment, 0);
                frame.extend(part);
                ends.push(write(cx, b, true, 1, &frame)?);
            }
        }
        Ok(ends)
    })?;
    row(cx, "whole-and-again", (b, AP), &mut at, |cx| {
        let mut ends = Vec::new();
        for n in 0..20_u16 {
            for flags in [0x01, 0x09] {
                let mut frame = data(flags, (0x740 + n) << 4, 0);
                frame.extend(msdu(n));
                ends.push(write(cx, b, true, 1, &frame)?);
            }
        }
        Ok(ends)
    })?;
    let pack = |to: Mac, from: Mac, n: u16| {
        let mut all = Vec::new();
        for k in [n, n + 1] {
            all.resize(all.len().next_multiple_of(4), 0);
            let one = msdu(k);
            all.extend(to);
            all.extend(from);
            all.extend((one.len() as u16).to_be_bytes());
            all.extend(one);
        }
        all
    };
    row(cx, "a-msdu-up", (b, AP), &mut at, |cx| {
        let mut ends = Vec::new();
        for n in 0..20_u16 {
            let mut frame = data(0x01, (0x780 + n) << 4, 0x80);
            frame.extend(pack(ap, own, 2 * n));
            ends.push(write(cx, b, true, 1, &frame)?);
        }
        Ok(ends)
    })?;
    row(cx, "a-msdu-down", (AP, b), &mut at_b, |cx| {
        let mut ends = Vec::new();
        for n in 0..20_u16 {
            let mut frame = header([0x88, 0x02], [own, ap, ap], (0x780 + n) << 4);
            frame.extend([0x80, 0]);
            frame.extend(pack(own, ap, 2 * n));
            ends.push(write(cx, AP, true, 1, &frame)?);
        }
        Ok(ends)
    })?;
    for (name, a1, a3) in [
        ("probe-to-all", ALL, ALL),
        ("probe-to-its-address", ap, ap),
        ("probe-to-its-address-for-another", ap, FOREIGN),
        ("probe-to-all-for-another", ALL, FOREIGN),
        ("probe-to-another", FOREIGN, FOREIGN),
    ] {
        row(cx, name, (b, AP), &mut at, |cx| {
            let mut ends = Vec::new();
            for _ in 0..10 {
                let mut frame = header([0x40, 0], [a1, own, a3], 0);
                frame.extend([0, 0, 1, 2, 0x8c, 0x98]);
                ends.push(write(cx, b, false, 1, &frame)?);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Ok(ends)
        })?;
    }
    row(cx, "under-no-agreement", (b, AP), &mut at, |cx| {
        let mut ends = Vec::new();
        for n in 0..5_u16 {
            let mut frame = data(0x01, (0x7c0 + n) << 4, 0x60);
            frame.extend(msdu(n));
            ends.push(write(cx, b, true, 1, &frame)?);
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        Ok(ends)
    })?;
    row(cx, "block-ack-request", (b, AP), &mut at, |cx| {
        let mut ends = Vec::new();
        for _ in 0..5 {
            let mut frame = vec![0x84, 0, 0, 0];
            frame.extend(ap);
            frame.extend(own);
            frame.extend([0x04, 0, 0, 0x7d]);
            ends.push(write(cx, b, false, 1, &frame)?);
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        Ok(ends)
    })?;
    row(cx, "a-duration-of-ours", (b, AP), &mut at, |cx| {
        let mut ends = Vec::new();
        for (n, duration) in (0..).zip([0x1234_u16, 5_000, 32_767, 1]) {
            let mut frame = data(0x01, (0x7e0 + n) << 4, 0);
            frame[2..4].copy_from_slice(&duration.to_le_bytes());
            frame.extend(msdu(n));
            ends.push(write(cx, b, true, 1, &frame)?);
        }
        Ok(ends)
    })?;
    // The second bank: zero to RAW at both, one exchange, RAW at both.
    let mut banks = Vec::new();
    for (name, a1, down) in [
        ("nothing", None, false),
        ("b-to-ap", Some(ap), false),
        ("b-to-nobody", Some(FOREIGN), false),
        ("ap-to-b", Some(own), true),
    ] {
        for turn in 0..5_u16 {
            for role in [AP, b] {
                word(cx, role, 0xc30, Some(0))?;
            }
            let end = match a1 {
                Some(a1) => {
                    let (from, frame) = if down {
                        let mut frame = header([0x88, 0x02], [a1, ap, ap], (0x7f0 + turn) << 4);
                        frame.extend([0, 0]);
                        frame.extend(msdu(turn));
                        (AP, frame)
                    } else {
                        let mut frame = header([0x88, 0x01], [a1, own, ap], (0x7f0 + turn) << 4);
                        frame.extend([0, 0]);
                        frame.extend(msdu(turn));
                        (b, frame)
                    };
                    write(cx, from, true, 1, &frame)?
                }
                None => String::new(),
            };
            let raw = [word(cx, AP, 0xc30, None)?, word(cx, b, 0xc30, None)?];
            banks.push(format!("{name}: {end} ap {:08x} b {:08x}", raw[0], raw[1]));
        }
    }
    println!("{banks:#?}");
    keep(cx, AP, "written/second-bank", &banks);
    let (file, report) = ear::heard(listening)?;
    println!("{} octets, {} dropped", file.len(), report.counts.dropped);
    Ok(())
}

fn words_beside_keys(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [b, _] = STATIONS;
    let _ = linked(cx, Protection::Sealed(Key::First))?;
    std::thread::sleep(std::time::Duration::from_millis(200));
    for role in [AP, b] {
        let bitmap = format!("{:08x}", word(cx, role, 0x814, None)?);
        println!("{role} KEY_VALID_BITMAP {bitmap}");
        keep(cx, role, "written/key-valid-bitmap", &bitmap);
    }
    Ok(())
}

const WIDE: Ghz2_4Channel = match Ghz2_4Channel::new(crate::HOME, ChannelWidth::Mhz40Below) {
    Ok(channel) => channel,
    Err(_) => panic!("a channel"),
};
const LOWER: Ghz2_4Channel = match Ghz2_4Channel::new(crate::AWAY, ChannelWidth::Mhz20) {
    Ok(channel) => channel,
    Err(_) => panic!("a channel"),
};

fn moved(cx: &mut Cx<'_>, role: &str, to: u8, width: Width, stay: Stay) -> Result<(), Failure> {
    let moved = cx.device(role)?.call(Move { to, width, stay }, STEP)?;
    println!("{role} to {to} {width:?} {stay:?}: {moved:?}");
    Ok(())
}

fn full(cx: &mut Cx<'_>, from: &str, frames: u16, name: &str) -> Result<(), Failure> {
    let send = Send {
        to: 0,
        first: 0,
        frames,
        long: Long::Full,
        pace: Pace::AtOnce,
        category: Category::BestEffort,
    };
    let sent = cx.device(from)?.call(send, STEP)?;
    keep(cx, from, &format!("written/{name}"), &format!("{sent:?}"));
    Ok(())
}

/// Frames that go behind an RTS, to an access point that is there and to one that left the channel.
fn rts_unanswered(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [b, _] = STATIONS;
    let _ = linked(cx, Protection::Open)?;
    let rate = Rate::Ht {
        mcs: 7,
        width: Width::Mhz20,
    };
    cx.device(b)?.call(SetRate { rate }, STEP)?;
    let listening = ear::listens(cx, "rts.pcap", CHANNEL)?;
    let mut banks = Vec::new();
    let mut bank = |cx: &mut Cx<'_>, name: &str, n: u16| -> Result<(), Failure> {
        for turn in 0..n {
            for role in [AP, b] {
                word(cx, role, 0xc30, Some(0))?;
            }
            full(cx, b, 1, &format!("{name}/{turn}"))?;
            banks.push(format!(
                "{name}: ap {:08x} b {:08x}",
                word(cx, AP, 0xc30, None)?,
                word(cx, b, 0xc30, None)?
            ));
        }
        Ok(())
    };
    bank(cx, "answered", 5)?;
    word(cx, b, 0x7ffc, Some(4))?;
    moved(cx, AP, crate::AWAY, Width::Mhz20, Stay::Away)?;
    std::thread::sleep(std::time::Duration::from_millis(20));
    bank(cx, "unanswered-4", 5)?;
    full(cx, b, 20, "unanswered-4-of-20")?;
    moved(cx, AP, crate::HOME, Width::Mhz20, Stay::Back)?;
    std::thread::sleep(std::time::Duration::from_millis(100));
    let agreed = cx.device(b)?.call(Agree { at: 0 }, STEP)?;
    println!("{agreed:?}");
    full(cx, b, 20, "aggregates-there")?;
    moved(cx, AP, crate::AWAY, Width::Mhz20, Stay::Away)?;
    std::thread::sleep(std::time::Duration::from_millis(20));
    full(cx, b, 20, "aggregates-unanswered")?;
    moved(cx, AP, crate::HOME, Width::Mhz20, Stay::Back)?;
    println!("{banks:#?}");
    keep(cx, AP, "written/second-bank-rts", &banks);
    let _unused = ear::heard(listening)?;
    Ok(())
}

/// The access point's TSF through moves, the first bank's RAW with nothing of ours, and the lower half of
/// a channel of 40 MHz.
fn clock_and_halves(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [b, _] = STATIONS;
    let _ = linked(cx, Protection::Open)?;
    let listening = ear::listens(cx, "clock.pcap", CHANNEL)?;
    std::thread::sleep(std::time::Duration::from_secs(1));
    for _ in 0..5 {
        moved(cx, AP, crate::AWAY, Width::Mhz20, Stay::Away)?;
        std::thread::sleep(std::time::Duration::from_millis(300));
        moved(cx, AP, crate::HOME, Width::Mhz20, Stay::Back)?;
        std::thread::sleep(std::time::Duration::from_millis(700));
    }
    let _unused = ear::heard(listening)?;
    let mut ticks = Vec::new();
    let began = std::time::Instant::now();
    let enabled = word(cx, b, 0xc40, None)?;
    word(cx, b, 0xc4c, Some(!enabled))?;
    for _ in 0..40 {
        let raw = word(cx, b, 0xc44, None)?;
        word(cx, b, 0xc4c, Some(raw & !enabled))?;
        ticks.push(format!(
            "{} ms {:08x}",
            began.elapsed().as_millis(),
            raw & !enabled
        ));
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    println!("enabled {enabled:08x} {ticks:#?}");
    keep(cx, b, "written/first-bank", &ticks);
    Ok(())
}

/// Words of a board: where, which bits are put, and to what.
type Puts<'a> = &'a [(&'a str, u16, u32, u32)];

/// `b` and `ap` at 40 MHz, linked in the open, with no BSS.
fn wide_pair(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [b, _] = STATIONS;
    boot(cx)?;
    let ap = start(cx, AP)?.access_point;
    let own = start(cx, b)?.station;
    for (role, peer) in [(AP, own), (b, ap)] {
        let protection = Protection::Open;
        join(
            cx,
            role,
            Join {
                at: 0,
                peer,
                protection,
                traffic: Traffic::Qos,
            },
        )?;
    }
    for role in [AP, b] {
        moved(cx, role, crate::HOME, Width::Mhz40, Stay::Home)?;
    }
    // A station that moved is silent until it hears its access point.
    full(cx, AP, 5, "speaks")?;
    Ok(())
}

/// One row: the words put over what they were, 50 frames of `b` at 40 MHz, 10 at 20, the words put back.
fn bits_row(
    cx: &mut Cx<'_>,
    name: &str,
    puts: Puts<'_>,
    all: &mut Vec<String>,
) -> Result<(), Failure> {
    let [b, _] = STATIONS;
    let mut were = Vec::new();
    let mut said = Vec::new();
    for &(role, at, mask, value) in puts {
        let was = word(cx, role, at, None)?;
        word(cx, role, at, Some(was & !mask | value))?;
        let now = word(cx, role, at, None)?;
        were.push((role, at, was));
        said.push(format!("{role} {at:03x} {was:08x} to {now:08x}"));
    }
    let mut ends = Vec::new();
    for (width, frames) in [(Width::Mhz40, 50), (Width::Mhz20, 10)] {
        cx.device(b)?.call(
            SetRate {
                rate: Rate::Ht { mcs: 3, width },
            },
            STEP,
        )?;
        let send = Send {
            to: 0,
            first: 0,
            frames,
            long: Long::Full,
            pace: Pace::AtOnce,
            category: Category::BestEffort,
        };
        ends.push(match cx.device(b)?.call(send, STEP)? {
            oer_hil_services_wifi_port::Sent::Sent(settled) => settled.acknowledged.to_string(),
            _ => "hung".to_owned(),
        });
    }
    for (role, at, was) in were.into_iter().rev() {
        word(cx, role, at, Some(was))?;
    }
    if puts.is_empty() && ends.first().is_none_or(|end| end.parse().unwrap_or(0) < 25) {
        return Err(Failure::Fail(format!("{name}: {ends:?}")));
    }
    let row = format!("{name}: acknowledged {ends:?}; {}", said.join(", "));
    println!("{row}");
    all.push(row);
    // The rows are told apart in the capture by the pause between them.
    std::thread::sleep(std::time::Duration::from_millis(500));
    Ok(())
}

fn second_channel(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [b, _] = STATIONS;
    wide_pair(cx)?;
    let mut words = Vec::new();
    for at in [
        0x400, 0x404, 0x408, 0x40c, 0x410, 0x414, 0x418, 0x41c, 0x44c, 0x458, 0xc5c, 0xc7c, 0xc8c,
        0xc94, 0xc98, 0xca0,
    ] {
        words.push(format!("{at:03x} {:08x}", word(cx, AP, at, None)?));
    }
    println!("{words:?}");
    keep(cx, AP, "written/words", &words);
    let answers: [(&str, Puts<'_>); 7] = [
        ("nothing", &[]),
        ("c5c 27:26", &[(AP, 0xc5c, 3 << 26, 3 << 26)]),
        ("c8c 25 down", &[(AP, 0xc8c, 1 << 25, 0)]),
        ("c7c 18", &[(AP, 0xc7c, 1 << 18, 1 << 18)]),
        ("44c 21", &[(AP, 0x44c, 0xff << 16, 0x29 << 16)]),
        (
            "44c 21, 458 21",
            &[
                (AP, 0x44c, 0xff << 16, 0x29 << 16),
                (AP, 0x458, 0xff << 16, 0x29 << 16),
            ],
        ),
        ("nothing again", &[]),
    ];
    const BUSY: u32 = 3 << 28;
    let minds: [(&str, Puts<'_>); 9] = [
        ("nothing", &[]),
        ("sender c5c 29:28", &[(b, 0xc5c, BUSY, BUSY)]),
        (
            "sender c5c, c94 30:26",
            &[(b, 0xc5c, BUSY, BUSY), (b, 0xc94, 0x1f << 26, 0x1f << 26)],
        ),
        (
            "sender c5c, c94 31",
            &[(b, 0xc5c, BUSY, BUSY), (b, 0xc94, 1 << 31, 1 << 31)],
        ),
        ("sender c94 31", &[(b, 0xc94, 1 << 31, 1 << 31)]),
        ("receiver c5c 29:28", &[(AP, 0xc5c, BUSY, BUSY)]),
        (
            "receiver c5c, c94 31",
            &[(AP, 0xc5c, BUSY, BUSY), (AP, 0xc94, 1 << 31, 1 << 31)],
        ),
        ("receiver c94 31", &[(AP, 0xc94, 1 << 31, 1 << 31)]),
        ("nothing again", &[]),
    ];
    for (name, on, rows) in [
        ("answers-lower", LOWER, &answers[..]),
        ("answers-wide", WIDE, &answers[..]),
        ("minds-wide", WIDE, &minds[..]),
    ] {
        let listening = ear::listens(cx, &format!("{name}.pcap"), on)?;
        let mut all = Vec::new();
        for (row, puts) in rows {
            bits_row(cx, row, puts, &mut all)?;
        }
        let _unused = ear::heard(listening)?;
        keep(cx, AP, &format!("written/{name}"), &all);
    }
    Ok(())
}

/// The pairs of `+0xc5c` in the sender: the upper bit alone, the lower alone, and both.
fn line_pairs(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [b, _] = STATIONS;
    wide_pair(cx)?;
    let listening = ear::listens(cx, "line-pairs.pcap", WIDE)?;
    let mut all = Vec::new();
    bits_row(cx, "nothing", &[], &mut all)?;
    for low in [14, 16, 18, 20, 22, 24, 26, 28] {
        for value in [2_u32, 1, 3] {
            let puts = [(b, 0xc5c, 3 << low, value << low)];
            bits_row(
                cx,
                &format!("c5c {}:{low} = {value}", low + 1),
                &puts,
                &mut all,
            )?;
            bits_row(cx, "nothing", &[], &mut all)?;
        }
    }
    let _unused = ear::heard(listening)?;
    keep(cx, AP, "written/line-pairs", &all);
    Ok(())
}

/// The unnamed bits of `+0x400`, each turned about in the receiver, the ear on the lower half.
fn answer_bits(cx: &mut Cx<'_>) -> Result<(), Failure> {
    wide_pair(cx)?;
    let was = word(cx, AP, 0x400, None)?;
    let listening = ear::listens(cx, "answer-bits.pcap", LOWER)?;
    let mut all = Vec::new();
    bits_row(cx, "nothing", &[], &mut all)?;
    for bit in (10..=16).chain(18..=29) {
        let mask = 1_u32 << bit;
        bits_row(
            cx,
            &format!("400 {bit}"),
            &[(AP, 0x400, mask, !was & mask)],
            &mut all,
        )?;
    }
    bits_row(cx, "nothing again", &[], &mut all)?;
    let _unused = ear::heard(listening)?;
    keep(cx, AP, "written/answer-bits", &all);
    Ok(())
}

/// The lower half of a channel of 40 MHz. No BSS runs: with one the access point stays where it is.
fn halves(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [b, _] = STATIONS;
    boot(cx)?;
    let ap = start(cx, AP)?.access_point;
    let own = start(cx, b)?.station;
    for (role, peer) in [(AP, own), (b, ap)] {
        let protection = Protection::Open;
        join(
            cx,
            role,
            Join {
                at: 0,
                peer,
                protection,
                traffic: Traffic::Qos,
            },
        )?;
    }
    for role in [AP, b] {
        moved(cx, role, crate::HOME, Width::Mhz40, Stay::Home)?;
    }
    for (name, on) in [("lower", LOWER), ("wide", WIDE)] {
        let listening = ear::listens(cx, &format!("half-{name}.pcap"), on)?;
        for (k, width) in [Width::Mhz40, Width::Mhz20].into_iter().enumerate() {
            for from in [AP, b] {
                let rate = Rate::Ht { mcs: 3, width };
                cx.device(from)?.call(SetRate { rate }, STEP)?;
                full(cx, from, 100, &format!("half-{name}/{k}"))?;
            }
        }
        let _unused = ear::heard(listening)?;
    }
    Ok(())
}

/// The radio's level of the access point stands still, its ring fills, and one frame of a kind comes.
fn last_buffer(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [b, _] = STATIONS;
    let (ap, own) = linked(cx, Protection::Open)?;
    cx.device(b)?.call(
        SetRate {
            rate: Rate::Ofdm24M,
        },
        STEP,
    )?;
    let ip = |protocol: u8, from: u16, to: u16| {
        let mut body = vec![0xaa, 0xaa, 3, 0, 0, 0, 0x08, 0x00];
        body.extend([
            0x45, 0, 0, 60, 0, 1, 0, 0, 64, protocol, 0, 0, 10, 0, 0, 2, 10, 0, 0, 1,
        ]);
        body.extend(from.to_be_bytes());
        body.extend(to.to_be_bytes());
        body.extend([0; 36]);
        body
    };
    let of = |kind: [u8; 2]| {
        let mut body = vec![0xaa, 0xaa, 3, 0, 0, 0, kind[0], kind[1]];
        body.extend([0; 60]);
        body
    };
    let kinds = [
        ("88b5", of([0x88, 0xb5])),
        ("arp", of([8, 6])),
        ("0808", of([8, 8])),
        ("eapol", of([0x88, 0x8e])),
        ("dhcp-67-68", ip(17, 67, 68)),
        ("dhcp-68-67", ip(17, 68, 67)),
        ("icmp", ip(1, 0x0800, 0)),
        ("udp", ip(17, 5000, 5000)),
    ];
    let mut rows = Vec::new();
    for (name, _) in &kinds {
        rows.push(("all".to_owned(), 0x3f7e, 0x0002_3006, *name));
        rows.push(("none".to_owned(), 0, 0x0002_3006, *name));
    }
    for name in ["arp", "icmp"] {
        for k in 0..6 {
            rows.push((
                format!("bit {k}"),
                1 << (k + 1) | 1 << (8 + k),
                0x0002_3006,
                name,
            ));
        }
    }
    for interfaces in [0, 1, 2, 4] {
        rows.push((
            format!("interfaces {interfaces}"),
            0x3f7e,
            0x0002_0006 | interfaces << 12,
            "arp",
        ));
    }
    let (control, place) = (word(cx, AP, 0x120, None)?, word(cx, AP, 0x124, None)?);
    println!("control {control:08x} place {place:08x}");
    let mut all = Vec::new();
    let mut at = 0;
    for (n, (rules, bits, rule, kind)) in rows.into_iter().enumerate() {
        word(cx, AP, 0x120, Some(control & !0x3f7e | bits))?;
        word(cx, AP, 0x124, Some(rule))?;
        word(cx, AP, 0xc4c, Some(1 << 9))?;
        let _old = seen(cx, AP, &mut at)?;
        let still = cx.device(AP)?.post(Word {
            at: 0x7ff8,
            write: Some(500),
        })?;
        std::thread::sleep(std::time::Duration::from_millis(20));
        let send = Send {
            to: 0,
            first: 0,
            frames: 120,
            long: Long::Short,
            pace: Pace::AtOnce,
            category: Category::BestEffort,
        };
        let filled = match cx.device(b)?.call(send, STEP)? {
            oer_hil_services_wifi_port::Sent::Sent(settled) => settled.acknowledged,
            _ => u16::MAX,
        };
        let mut frame = header([0x88, 0x01], [ap, own, ap], (0x800 + n as u16) << 4);
        frame.extend([0, 0]);
        frame.extend(
            &kinds
                .iter()
                .find(|of| of.0 == kind)
                .map(|of| of.1.clone())
                .unwrap_or_default(),
        );
        let first = write(cx, b, true, 1, &frame)?;
        frame[22..24].copy_from_slice(&((0x900 + n as u16) << 4).to_le_bytes());
        let second = write(cx, b, true, 1, &frame)?;
        cx.device(AP)?.wait(still, STEP)?;
        let raw = word(cx, AP, 0xc44, None)?;
        all.push(format!(
            "{rules:<14} {kind:<10} filled {filled:3} {first} {second} raw {raw:08x}"
        ));
        std::thread::sleep(std::time::Duration::from_millis(50));
        take(cx, AP)?;
    }
    println!("{all:#?}");
    keep(cx, AP, "written/last-buffer", &all);
    Ok(())
}
