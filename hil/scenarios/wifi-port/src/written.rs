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

pub(crate) const KEPT: Group = Group::for_role(
    AP,
    &["access-point"],
    &[
        Case {
            name: "a-place-for-a-beacon",
            run: a_place_for_a_beacon,
        },
        Case {
            name: "fewer-rules",
            run: fewer_rules,
        },
        Case {
            name: "rules-behind-a-cipher",
            run: rules_behind_a_cipher,
        },
    ],
);

pub(crate) const CASES: Group = Group::for_role(
    AP,
    &["access-point"],
    &[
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

/// What comes behind the filling.
#[derive(Clone, Copy)]
enum Behind {
    Beacons,
    Deauthentication,
    Pings,
    OnePing,
    /// A frame of a kind, in the clear or under the key, twice.
    Kind(&'static str, bool),
}

const KINDS: [&str; 6] = ["arp", "0808", "eapol", "dhcp-67-68", "dhcp-68-67", "icmp"];

/// The body of a frame of `kind`.
fn body_of(kind: &str) -> Vec<u8> {
    let of = |a: u8, b: u8| {
        let mut body = vec![0xaa, 0xaa, 3, 0, 0, 0, a, b];
        body.extend([0; 60]);
        body
    };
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
    match kind {
        "arp" => of(8, 6),
        "0808" => of(8, 8),
        "eapol" => of(0x88, 0x8e),
        "dhcp-67-68" => ip(17, 67, 68),
        "dhcp-68-67" => ip(17, 68, 67),
        "icmp" => ip(1, 0x0800, 0),
        _ => ip(17, 5000, 5000),
    }
}

/// Which rules keep the buffer as some of them are on: rule k by the bits 6 - k and 13 - k.
fn fewer_rules(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [b, _] = STATIONS;
    let (ap, own) = linked(cx, Protection::Open)?;
    let rate = Rate::Ofdm24M;
    cx.device(AP)?.call(SetRate { rate }, STEP)?;
    let control = word(cx, b, 0x120, None)?;
    let (mut all, mut at, mut n) = (Vec::new(), 0, 0);
    let sets: [&[u16]; 10] = [
        &[0, 1, 2, 3, 4, 5],
        &[0, 1],
        &[0, 2],
        &[0, 3],
        &[0, 4],
        &[0, 5],
        &[0, 2, 3],
        &[0, 2, 3, 5],
        &[0, 1, 2, 3, 4],
        &[1, 2, 3, 4, 5],
    ];
    for set in sets {
        let bits = set
            .iter()
            .fold(0, |all, k| all | 1 << (6 - k) | 1 << (13 - k));
        word(cx, b, 0x120, Some(control & !0x3f7e | bits))?;
        for kind in KINDS {
            n += 1;
            let said = one_go(cx, (b, ap, own), Behind::Kind(kind, false), n, &mut at)?;
            let line = format!("{set:?} {kind:<10} {said}");
            println!("{line}");
            all.push(line);
        }
    }
    keep(cx, b, "written/fewer-rules", &all);
    Ok(())
}

/// The same rules for frames under a pairwise key, whose body begins behind the header of the cipher.
fn rules_behind_a_cipher(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [b, _] = STATIONS;
    let (ap, own) = linked(cx, Protection::Sealed(Key::First))?;
    let rate = Rate::Ofdm24M;
    cx.device(AP)?.call(SetRate { rate }, STEP)?;
    let (mut all, mut at, mut n) = (Vec::new(), 0, 0);
    let first = word(cx, b, 0x124, None)?;
    let mut rows: Vec<(u32, &'static str, bool)> = Vec::new();
    for kind in KINDS.into_iter().chain(["udp"]) {
        rows.extend([(first, kind, true); 3]);
    }
    rows.extend([(first, "eapol", false); 3]);
    // The first rule's offset eight octets on, where the type lies behind the cipher's header.
    rows.extend([(first + 8, "arp", true); 3]);
    for (place, kind, sealed) in rows {
        word(cx, b, 0x124, Some(place))?;
        n += 1;
        let said = one_go(cx, (b, ap, own), Behind::Kind(kind, sealed), n, &mut at)?;
        let line = format!("place {place:08x} {kind:<10} sealed {sealed} {said}");
        println!("{line}");
        all.push(line);
    }
    keep(cx, b, "written/rules-behind-a-cipher", &all);
    Ok(())
}

/// The station's radio level stands still, its ring fills, and beacons come beside what is named.
fn a_place_for_a_beacon(cx: &mut Cx<'_>) -> Result<(), Failure> {
    const SECOND: [u16; 3] = [0x128, 0x144, 0x160];
    const SEVENTH: [u16; 3] = [0x13c, 0x158, 0x174];
    const MANAGEMENT: [u32; 3] = [0x3000, 0, 0x0c];
    let [b, _] = STATIONS;
    let (ap, own) = linked(cx, Protection::Open)?;
    let rate = Rate::Ofdm24M;
    cx.device(AP)?.call(SetRate { rate }, STEP)?;
    let mut found = Vec::new();
    for at in [0x80, 0x120].into_iter().chain(SECOND).chain(SEVENTH) {
        found.push(format!("{at:03x} {:08x}", word(cx, b, at, None)?));
    }
    println!("as found: {found:?}");
    let control = word(cx, b, 0x120, None)?;
    let mut vendor = [0; 3];
    for (kept, at) in vendor.iter_mut().zip(SECOND) {
        *kept = word(cx, b, at, None)?;
    }
    let was = word(cx, b, SEVENTH[0], None)?;
    let mut all = vec![format!("as found {found:?} seventh's place {was:08x}")];
    let mut at = 0;
    let mut n = 0_u16;
    let rows: [(&str, bool, Option<bool>, bool, Behind, u16); 10] = [
        ("0 control", false, None, false, Behind::Beacons, 10),
        ("1 esp32 for 0808", true, None, false, Behind::Beacons, 10),
        (
            "2 the same",
            true,
            None,
            false,
            Behind::Deauthentication,
            10,
        ),
        (
            "2c control",
            false,
            None,
            false,
            Behind::Deauthentication,
            5,
        ),
        ("3 seventh", false, Some(true), false, Behind::Beacons, 10),
        (
            "3a without bits",
            false,
            Some(false),
            false,
            Behind::Beacons,
            5,
        ),
        (
            "3b seventh",
            false,
            Some(true),
            false,
            Behind::Deauthentication,
            5,
        ),
        ("5 pings", true, None, false, Behind::Pings, 10),
        ("5a one ping", true, None, false, Behind::OnePing, 20),
        ("4 memory", false, None, true, Behind::Beacons, 10),
    ];
    for (name, second, seventh, memory, behind, goes) in rows {
        let rule = if second { MANAGEMENT } else { vendor };
        for (at, value) in SECOND.into_iter().zip(rule) {
            word(cx, b, at, Some(value))?;
        }
        let rule = seventh.map_or([0; 3], |_| MANAGEMENT);
        for (at, value) in SEVENTH.into_iter().zip(rule) {
            word(cx, b, at, Some(value))?;
        }
        let bits = if seventh == Some(true) { 0x81 } else { 0 };
        word(cx, b, 0x120, Some(control | bits))?;
        if memory {
            let map = word(cx, b, 0x80, None)?;
            word(cx, b, 0x80, Some(map & !0x3fc | 0xf0 << 2))?;
            let exit = word(cx, b, 0x9830, None)?;
            word(cx, b, 0x9830, Some(exit & !0x3_0000 | 2 << 16))?;
            for k in 0..256 {
                word(cx, b, 0x2000 + 4 * k, Some(0))?;
            }
            word(cx, b, 0x2004, Some(0x408f_0010))?;
            word(cx, b, 0x2008, Some(0x408f_0000))?;
            word(cx, b, 0x2000, Some(0xc0fc_03f0))?;
        }
        let mut stand = Vec::new();
        for at in [0x80, 0x120].into_iter().chain(SECOND).chain(SEVENTH) {
            stand.push(format!("{at:03x} {:08x}", word(cx, b, at, None)?));
        }
        println!("{name}: {stand:?}");
        all.push(format!("{name}: {stand:?}"));
        for go in 0..goes {
            n += 1;
            let said = one_go(cx, (b, ap, own), behind, n, &mut at)?;
            println!("{name} {go}: {said}");
            all.push(format!("{name} {go}: {said}"));
        }
    }
    keep(cx, b, "written/a-place-for-a-beacon", &all);
    Ok(())
}

fn one_go(
    cx: &mut Cx<'_>,
    (b, ap, own): (&str, Mac, Mac),
    behind: Behind,
    n: u16,
    at: &mut u32,
) -> Result<String, Failure> {
    word(cx, b, 0xc4c, Some(1 << 9))?;
    let _old = seen(cx, b, at)?;
    let still = cx.device(b)?.post(Word {
        at: 0x7ff8,
        write: Some(500),
    })?;
    let began = std::time::Instant::now();
    std::thread::sleep(std::time::Duration::from_millis(20));
    let send = Send {
        to: 0,
        first: 0,
        frames: 120,
        long: Long::Short,
        pace: Pace::AtOnce,
        category: Category::BestEffort,
    };
    let filled = match cx.device(AP)?.call(send, STEP)? {
        oer_hil_services_wifi_port::Sent::Sent(settled) => settled.acknowledged,
        _ => u16::MAX,
    };
    let full = began.elapsed().as_millis();
    let ping = |k: u16| {
        let mut frame = header([0x88, 0x02], [own, ap, ap], (0x800 + k) << 4);
        frame.extend([0, 0, 0xaa, 0xaa, 3, 0, 0, 0, 0x08, 0x00]);
        frame.extend([
            0x45, 0, 0, 60, 0, 1, 0, 0, 64, 1, 0, 0, 10, 0, 0, 2, 10, 0, 0, 1, 8, 0,
        ]);
        frame.extend([0; 38]);
        frame
    };
    let mut ends = Vec::new();
    match behind {
        Behind::Beacons => {}
        Behind::Kind(kind, sealed) => {
            for k in 0..2 {
                let (flags, number) = if sealed {
                    (0x42, 0)
                } else {
                    (0x02, 0x200 + 2 * n + k)
                };
                let mut frame = header([0x88, flags], [own, ap, ap], number << 4);
                frame.extend([0, 0]);
                if sealed {
                    frame.extend([0; 8]);
                }
                frame.extend(body_of(kind));
                let attempts = if sealed { 0x81 } else { 1 };
                ends.push(write(cx, AP, true, attempts, &frame)?);
            }
        }
        Behind::Deauthentication => {
            for k in 0..2 {
                let mut frame = header([0xc0, 0], [own, ap, ap], (0x400 + 2 * n + k) << 4);
                frame.extend([7, 0]);
                ends.push(write(cx, AP, false, 1, &frame)?);
            }
        }
        Behind::Pings => {
            while began.elapsed().as_millis() < 450 {
                ends.push(write(cx, AP, true, 1, &ping(ends.len() as u16 + 1))?);
            }
        }
        Behind::OnePing => {
            std::thread::sleep(std::time::Duration::from_millis(50));
            ends.push(write(cx, AP, true, 1, &ping(n))?);
        }
    }
    let ended = began.elapsed().as_millis();
    cx.device(b)?.wait(still, STEP)?;
    let mut snap = Vec::new();
    for k in 0..19 {
        snap.push(word(cx, b, 0x8200 + k, None)?);
    }
    std::thread::sleep(std::time::Duration::from_millis(250));
    let count = word(cx, b, 0x8000, None)?;
    let mut units = Vec::new();
    for one in *at..count {
        let slot = (one % 128) as u16 * 2 + 0x8001;
        let first = word(cx, b, slot, None)?.to_le_bytes();
        let [_, _, a3, _] = word(cx, b, slot + 1, None)?.to_le_bytes();
        units.push((first, a3));
    }
    *at = count;
    take(cx, b)?;
    let beacons: Vec<(usize, u16)> = units
        .iter()
        .enumerate()
        .filter(|(_, (first, a3))| first[0] == 0x80 && *a3 == ap[5])
        .map(|(k, (first, _))| (k, u16::from_le_bytes([first[2], first[3]])))
        .collect();
    let last = units.iter().rposition(|(first, _)| first[0] == 0x88);
    let kept = beacons
        .windows(2)
        .any(|two| Some(two[0].0) > last && two[1].1.wrapping_sub(two[0].1) >= 250);
    let list: Vec<String> = units
        .iter()
        .map(|(first, a3)| match first[0] {
            0x80 => format!(
                "beacon {} of {a3:02x}",
                u16::from_le_bytes([first[2], first[3]])
            ),
            kind => format!("{kind:02x}"),
        })
        .collect();
    let delivered = ends.iter().filter(|end| end.contains("Delivered")).count();
    let first = ends.iter().position(|end| end.contains("Delivered"));
    Ok(format!(
        "kept {kept} filled {filled} by {full} ms, ended {ended} ms, written {} delivered {delivered} first {first:?}; \
         raw {:08x} power {:08x} memory at {} ms {:08x?}; units {}",
        ends.len(),
        snap[0],
        snap[1],
        snap[2] as i32,
        &snap[3..],
        list.join(" "),
    ))
}
