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
            name: "phy-stretches",
            run: phy_stretches,
        },
        Case {
            name: "phy-registrations",
            run: phy_registrations,
        },
        Case {
            name: "phy-scale",
            run: phy_scale,
        },
        Case {
            name: "phy-hot",
            run: phy_hot,
        },
        Case {
            name: "table-access-point",
            run: |cx| the_table(cx, AP, Protection::Open),
        },
        Case {
            name: "table-access-point-sealed",
            run: |cx| the_table(cx, AP, Protection::Sealed(Key::First)),
        },
        Case {
            name: "table-station",
            run: |cx| the_table(cx, STATIONS[0], Protection::Open),
        },
        Case {
            name: "table-station-sealed",
            run: |cx| the_table(cx, STATIONS[0], Protection::Sealed(Key::First)),
        },
        Case {
            name: "a-place-for-a-beacon",
            run: a_place_for_a_beacon,
        },
        Case {
            name: "fewer-rules",
            run: fewer_rules,
        },
        Case {
            name: "one-interface",
            run: one_interface,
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

/// The control's image with the rules of `set` on: rule k by the bits 6 - k and 13 - k.
fn bits_of(set: &[u16]) -> u32 {
    set.iter()
        .fold(0, |all, k| all | 1 << (6 - k) | 1 << (13 - k))
}

/// The access point is the receiver: no beacon comes.
fn ask(
    cx: &mut Cx<'_>,
    (b, ap, own): (&str, Mac, Mac),
    kind: &'static str,
    sealed: bool,
    (n, at): (&mut u16, &mut u32),
) -> Result<String, Failure> {
    *n += 1;
    let way = Way {
        receiver: AP,
        sender: b,
        to: ap,
        from: own,
        bss: ap,
        flags: 1,
        filling: 120,
    };
    one_go(cx, &way, Behind::Kind(kind, sealed), *n, at)
}

fn fewer_rules(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [b, _] = STATIONS;
    let (ap, own) = linked(cx, Protection::Open)?;
    let who = (b, ap, own);
    let rate = Rate::Ofdm24M;
    cx.device(b)?.call(SetRate { rate }, STEP)?;
    let control = word(cx, AP, 0x120, None)? & !0x3fff;
    let (mut all, mut at, mut n) = (Vec::new(), 0, 0);
    let sets: [&[u16]; 12] = [
        &[],
        &[0, 1, 2, 3, 4, 5],
        &[0],
        &[0, 1],
        &[0, 2],
        &[0, 3],
        &[0, 4],
        &[0, 5],
        &[0, 2, 3],
        &[0, 2, 4],
        &[1, 2, 3, 4, 5],
        &[2],
    ];
    for set in sets {
        word(cx, AP, 0x120, Some(control | bits_of(set)))?;
        for kind in KINDS.into_iter().chain(["deauth", "probe", "udp"]) {
            for _ in 0..2 {
                let said = ask(cx, who, kind, false, (&mut n, &mut at))?;
                let line = format!("A {set:?} {kind:<10} {said}");
                println!("{line}");
                all.push(line);
            }
        }
    }
    let six = control | bits_of(&[0, 1, 2, 3, 4, 5]);
    let rows: [(&str, u32, [u32; 3], &str); 6] = [
        ("C with bits", 0x81, [0x2_301c, 0x8813_8813, !0], "udp"),
        ("C without", 0, [0x2_301c, 0x8813_8813, !0], "udp"),
        ("D without 17", 0x81, [0x3010, 0x1132, 0xffff], "to-another"),
        ("D with 17", 0x81, [0x2_3010, 0x1132, 0xffff], "to-another"),
        ("D none", 0x81, [0, 0, 0], "to-another"),
        ("D nothing asked", 0x81, [0x3010, 0x1132, 0xffff], "udp"),
    ];
    for (name, bits, rule, kind) in rows {
        for (at, value) in [0x13c, 0x158, 0x174].into_iter().zip(rule) {
            word(cx, AP, at, Some(value))?;
        }
        word(cx, AP, 0x120, Some(six | bits))?;
        for _ in 0..4 {
            let said = ask(cx, who, kind, false, (&mut n, &mut at))?;
            let line = format!("{name} {kind:<10} {said}");
            println!("{line}");
            all.push(line);
        }
    }
    keep(cx, AP, "written/fewer-rules", &all);
    Ok(())
}

/// A rule that is on for one interface alone, and rules alone.
fn one_interface(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [b, _] = STATIONS;
    let (ap, own) = linked(cx, Protection::Open)?;
    let who = (b, ap, own);
    let rate = Rate::Ofdm24M;
    cx.device(b)?.call(SetRate { rate }, STEP)?;
    let control = word(cx, AP, 0x120, None)? & !0x3fff;
    let six: &[u16] = &[0, 1, 2, 3, 4, 5];
    let (mut all, mut at, mut n) = (Vec::new(), 0, 0);
    let rows: [(&str, &[u16], u32, u32, &[&'static str]); 9] = [
        (
            "I all",
            six,
            3,
            3,
            &["arp", "eapol", "dhcp-67-68", "deauth"],
        ),
        (
            "I 3 of station",
            six,
            1,
            3,
            &["arp", "eapol", "dhcp-67-68", "dhcp-68-67", "deauth"],
        ),
        (
            "I 4 of station",
            six,
            3,
            1,
            &["arp", "eapol", "dhcp-67-68", "dhcp-68-67", "deauth"],
        ),
        (
            "I 3 of access point",
            six,
            2,
            3,
            &["arp", "eapol", "dhcp-67-68", "deauth"],
        ),
        ("J", &[1], 3, 3, &["0808", "deauth", "udp"]),
        ("J", &[3], 3, 3, &["dhcp-67-68", "deauth"]),
        ("J", &[4], 3, 3, &["dhcp-68-67", "deauth"]),
        ("J", &[2, 3], 3, 3, &["eapol", "dhcp-67-68", "deauth"]),
        ("K", six, 3, 3, &["probe-all"]),
    ];
    for (name, set, three, four, kinds) in rows {
        word(cx, AP, 0x120, Some(control | bits_of(set)))?;
        word(cx, AP, 0x130, Some(0x2_001c | three << 12))?;
        word(cx, AP, 0x134, Some(0x2_001c | four << 12))?;
        for kind in kinds {
            for _ in 0..3 {
                let said = ask(cx, who, kind, false, (&mut n, &mut at))?;
                let line = format!("{name} {set:?} {kind:<10} {said}");
                println!("{line}");
                all.push(line);
            }
        }
    }
    keep(cx, AP, "written/one-interface", &all);
    Ok(())
}

/// The same rules for frames under a pairwise key, whose body begins behind the header of the cipher.
fn rules_behind_a_cipher(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [b, _] = STATIONS;
    let (ap, own) = linked(cx, Protection::Sealed(Key::First))?;
    let rate = Rate::Ofdm24M;
    cx.device(b)?.call(SetRate { rate }, STEP)?;
    let (mut all, mut at, mut n) = (Vec::new(), 0, 0);
    let first = word(cx, AP, 0x124, None)?;
    let mut rows: Vec<(u32, &'static str, bool)> = Vec::new();
    for kind in KINDS.into_iter().chain(["udp"]) {
        rows.extend([(first, kind, true); 3]);
    }
    rows.extend([(first, "eapol", false); 3]);
    // The first rule's offset eight octets on, where the type lies behind the cipher's header.
    rows.extend([(first + 8, "arp", true); 3]);
    for (place, kind, sealed) in rows {
        word(cx, AP, 0x124, Some(place))?;
        let said = ask(cx, (b, ap, own), kind, sealed, (&mut n, &mut at))?;
        let line = format!("E place {place:08x} {kind:<10} sealed {sealed} {said}");
        println!("{line}");
        all.push(line);
    }
    keep(cx, AP, "written/rules-behind-a-cipher", &all);
    Ok(())
}

/// Who receives a filling and what is behind it, and who sends it.
struct Way<'a> {
    receiver: &'a str,
    sender: &'a str,
    to: Mac,
    from: Mac,
    bss: Mac,
    flags: u8,
    filling: u16,
}

/// The vendor's setting of the beacon's memory.
fn sets_up_the_memory(cx: &mut Cx<'_>, b: &str) -> Result<(), Failure> {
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
    Ok(())
}

/// The station is the receiver, and beacons come.
fn a_place_for_a_beacon(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [b, _] = STATIONS;
    let (ap, own) = linked(cx, Protection::Open)?;
    let rate = Rate::Ofdm24M;
    cx.device(AP)?.call(SetRate { rate }, STEP)?;
    let six = word(cx, b, 0x120, None)?;
    let none = six & !0x3fff;
    let (mut all, mut at, mut n) = (Vec::new(), 0, 0);
    let rows: [(&str, u32, bool, Behind, u16, u16); 6] = [
        ("F none", none, false, Behind::Beacons, 120, 10),
        ("F six", six, false, Behind::Beacons, 120, 5),
        (
            "G deauth",
            six,
            false,
            Behind::Kind("deauth", false),
            45,
            12,
        ),
        (
            "G group 88b5",
            six,
            false,
            Behind::Kind("group-88b5", false),
            45,
            12,
        ),
        (
            "G group arp",
            six,
            false,
            Behind::Kind("group-arp", false),
            45,
            12,
        ),
        ("H memory", none, true, Behind::Beacons, 120, 6),
    ];
    for (name, control, memory, behind, filling, goes) in rows {
        word(cx, b, 0x120, Some(control))?;
        if memory {
            sets_up_the_memory(cx, b)?;
        }
        let way = Way {
            receiver: b,
            sender: AP,
            to: own,
            from: ap,
            bss: ap,
            flags: 2,
            filling,
        };
        for go in 0..goes {
            n += 1;
            let said = one_go(cx, &way, behind, n, &mut at)?;
            println!("{name} {go}: {said}");
            all.push(format!("{name} {go}: {said}"));
        }
    }
    keep(cx, b, "written/a-place-for-a-beacon", &all);
    Ok(())
}

fn one_go(
    cx: &mut Cx<'_>,
    way: &Way<'_>,
    behind: Behind,
    n: u16,
    at: &mut u32,
) -> Result<String, Failure> {
    let (b, sender) = (way.receiver, way.sender);
    let (own, ap) = (way.to, way.from);
    word(cx, b, 0xc4c, Some(1 << 9))?;
    let _old = seen(cx, b, at)?;
    let still = cx.device(b)?.post(Word {
        at: 0x7ff8,
        write: Some(500),
    })?;
    let began = std::time::Instant::now();
    std::thread::sleep(std::time::Duration::from_millis(10));
    let send = Send {
        to: 0,
        first: 0,
        frames: way.filling,
        long: Long::Short,
        pace: Pace::AtOnce,
        category: Category::BestEffort,
    };
    let filled = match cx.device(sender)?.call(send, STEP)? {
        oer_hil_services_wifi_port::Sent::Sent(settled) => settled.acknowledged,
        _ => u16::MAX,
    };
    let full = began.elapsed().as_millis();
    let mut ends = Vec::new();
    match behind {
        Behind::Beacons => {}
        Behind::Kind(kind, sealed) => {
            for k in 0..2 {
                let number = (0x200 + 2 * (n % 0x600) + k) << 4;
                let bss = way.bss;
                let (as_data, mut frame) = match kind {
                    "deauth" => (false, header([0xc0, 0], [own, ap, bss], number)),
                    "probe" => (false, header([0x40, 0], [own, ap, bss], number)),
                    "probe-all" => (false, header([0x40, 0], [ALL, ap, ALL], number)),
                    "to-another" => (true, header([0x88, way.flags], [own, ap, FOREIGN], number)),
                    "group-88b5" | "group-arp" => {
                        (true, header([0x88, way.flags], [ALL, ap, ap], number))
                    }
                    _ if sealed => (true, header([0x88, way.flags | 0x40], [own, ap, bss], 0)),
                    _ => (true, header([0x88, way.flags], [own, ap, bss], number)),
                };
                if as_data {
                    frame.extend([0, 0]);
                }
                if sealed {
                    frame.extend([0; 8]);
                }
                frame.extend(match kind {
                    "deauth" => vec![7, 0],
                    "probe" | "probe-all" => vec![0, 0, 1, 2, 0x8c, 0x98],
                    "to-another" | "group-88b5" => {
                        let mut body = vec![0xaa, 0xaa, 3, 0, 0, 0, 0x88, 0xb5];
                        body.extend([0; 60]);
                        body
                    }
                    "group-arp" => body_of("arp"),
                    kind => body_of(kind),
                });
                let attempts = if sealed { 0x81 } else { 1 };
                ends.push(write(cx, sender, as_data, attempts, &frame)?);
            }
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
        let [a1, _, a3, _] = word(cx, b, slot + 1, None)?.to_le_bytes();
        units.push((first, a3, a1));
    }
    *at = count;
    take(cx, b)?;
    let beacons: Vec<(usize, u16)> = units
        .iter()
        .enumerate()
        .filter(|(_, (first, a3, _))| first[0] == 0x80 && *a3 == way.bss[5])
        .map(|(k, (first, _, _))| (k, u16::from_le_bytes([first[2], first[3]])))
        .collect();
    let last = units.iter().rposition(|(first, _, _)| first[0] == 0x88);
    let kept = beacons
        .windows(2)
        .any(|two| Some(two[0].0) > last && two[1].1.wrapping_sub(two[0].1) >= 250);
    let list: Vec<String> = units
        .iter()
        .map(|(first, a3, a1)| match first[0] {
            0x80 => format!(
                "beacon {} of {a3:02x}",
                u16::from_le_bytes([first[2], first[3]])
            ),
            kind if *a1 == 0xff => format!("{kind:02x}*"),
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

/// The product's own table: no word of the rules is written here.
fn the_table(
    cx: &mut Cx<'_>,
    receiver: &'static str,
    protection: Protection,
) -> Result<(), Failure> {
    let [b, _] = STATIONS;
    let (ap, own) = linked(cx, protection)?;
    let sealed = matches!(protection, Protection::Sealed(_));
    let station = receiver != AP;
    let (sender, to, from, flags) = if station {
        (AP, own, ap, 2)
    } else {
        (b, ap, own, 1)
    };
    let rate = Rate::Ofdm24M;
    cx.device(sender)?.call(SetRate { rate }, STEP)?;
    let mut words = Vec::new();
    for at in [0x120, 0x98].into_iter().chain((0x124..0x178).step_by(4)) {
        words.push(format!("{at:03x} {:08x}", word(cx, receiver, at, None)?));
    }
    println!("words {words:?}");
    let mut all = vec![format!("words {words:?}")];
    let rows: &[(&'static str, bool, u16, u16)] = if station {
        &[
            ("", false, 120, 8),
            ("icmp", sealed, 45, 8),
            ("arp", sealed, 45, 4),
            ("eapol", sealed, 45, 4),
            ("dhcp-67-68", sealed, 45, 4),
            ("dhcp-68-67", sealed, 45, 4),
            ("deauth", false, 45, 4),
        ]
    } else {
        &[
            ("arp", sealed, 120, 3),
            ("eapol", sealed, 120, 3),
            ("dhcp-67-68", sealed, 120, 3),
            ("dhcp-68-67", sealed, 120, 3),
            ("deauth", false, 120, 3),
            ("icmp", sealed, 120, 3),
            ("0808", sealed, 120, 3),
            ("udp", sealed, 120, 3),
        ]
    };
    let (mut at, mut n) = (0, 0);
    for &(kind, sealed, filling, goes) in rows {
        let way = Way {
            receiver,
            sender,
            to,
            from,
            bss: ap,
            flags,
            filling,
        };
        let behind = if kind.is_empty() {
            Behind::Beacons
        } else {
            Behind::Kind(kind, sealed)
        };
        for _ in 0..goes {
            n += 1;
            let said = one_go(cx, &way, behind, n, &mut at)?;
            let line = format!("T {receiver} sealed {sealed} {kind:<10} {said}");
            println!("{line}");
            all.push(line);
        }
    }
    keep(cx, receiver, "written/the-table", &all);
    Ok(())
}

const NAMES: [&str; 8] = [
    "pass",
    "pass-calibrates",
    "channel",
    "wake",
    "supply",
    "supply-bound",
    "registration",
    "close",
];

fn measure(cx: &mut Cx<'_>, at: u16, write: Option<u32>) -> Result<u32, Failure> {
    word(cx, AP, 0x8400 + at, write)
}

/// The stretches since the last call, in microseconds: runs, least, mean, most.
fn stretches(cx: &mut Cx<'_>, name: &str, all: &mut Vec<String>) -> Result<(), Failure> {
    for (kind, of) in (0..).zip(NAMES) {
        let mut row = [0; 4];
        for (k, value) in (0..).zip(&mut row) {
            *value = measure(cx, kind * 4 + k, Some(0))?;
        }
        let [runs, least, most, sum] = row;
        if runs != 0 {
            let us = |steps: f64| steps / 320.0;
            let line = format!(
                "{name} {of}: {runs} runs, {:.1} {:.1} {:.1} us",
                us(least.into()),
                us(f64::from(sum) / f64::from(runs)),
                us(most.into())
            );
            println!("{line}");
            all.push(line);
        }
    }
    Ok(())
}

/// The radio down and up again; its registration ends between them where it is asked.
fn again(cx: &mut Cx<'_>, anew: bool) -> Result<(), Failure> {
    measure(cx, 43, Some(u32::from(anew)))?;
    let stopped = cx
        .device(AP)?
        .call(oer_hil_services_wifi_port::Stop {}, STEP)?;
    if !matches!(stopped, oer_hil_services_wifi_port::Stopped::Stopped { .. }) {
        return Err(Failure::Fail(format!("{stopped:?}")));
    }
    std::thread::sleep(std::time::Duration::from_millis(40));
    start(cx, AP)?;
    Ok(())
}

fn links(cx: &mut Cx<'_>) -> Result<Mac, Failure> {
    let [b, _] = STATIONS;
    boot(cx)?;
    let ap = start(cx, AP)?.access_point;
    let own = start(cx, b)?.station;
    for (role, peer) in [(AP, own), (b, ap)] {
        let protection = Protection::Open;
        let traffic = Traffic::Qos;
        join(
            cx,
            role,
            Join {
                at: 0,
                peer,
                protection,
                traffic,
            },
        )?;
    }
    cx.device(b)?.call(
        SetRate {
            rate: Rate::Ofdm24M,
        },
        STEP,
    )?;
    Ok(own)
}

/// Frames of `b` to the access point for `seconds`, or silence.
fn beside(cx: &mut Cx<'_>, traffic: bool, seconds: u64) -> Result<u32, Failure> {
    let [b, _] = STATIONS;
    let began = std::time::Instant::now();
    let mut heard = 0;
    while began.elapsed().as_secs() < seconds {
        if traffic {
            let send = Send {
                to: 0,
                first: 0,
                frames: 200,
                long: Long::Short,
                pace: Pace::AtOnce,
                category: Category::BestEffort,
            };
            if let oer_hil_services_wifi_port::Sent::Sent(settled) =
                cx.device(b)?.call(send, STEP)?
            {
                heard += u32::from(settled.acknowledged);
            }
            take(cx, AP)?;
        } else {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
    Ok(heard)
}

fn phy_stretches(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [b, _] = STATIONS;
    let own = links(cx)?;
    let mut all = Vec::new();
    stretches(cx, "cold", &mut all)?;
    for traffic in [false, true] {
        let name = if traffic { "traffic" } else { "quiet" };
        let heard = beside(cx, traffic, 15)?;
        stretches(cx, &format!("{name}, passes, {heard} heard"), &mut all)?;
        measure(cx, 47, Some(1))?;
        let heard = beside(cx, traffic, 15)?;
        measure(cx, 47, Some(0))?;
        stretches(
            cx,
            &format!("{name}, passes that calibrate, {heard} heard"),
            &mut all,
        )?;
        for (n, to) in [crate::AWAY, 1, crate::HOME]
            .into_iter()
            .cycle()
            .take(60)
            .enumerate()
        {
            // While frames come, where they do: the sender stays at home.
            let sending = if traffic && to != crate::AWAY {
                let send = Send {
                    to: 0,
                    first: 0,
                    frames: 60,
                    long: Long::Short,
                    pace: Pace::AtOnce,
                    category: Category::BestEffort,
                };
                Some(cx.device(b)?.post(send)?)
            } else {
                None
            };
            let _moved = cx.device(AP)?.call(
                Move {
                    to,
                    width: Width::Mhz20,
                    stay: Stay::Home,
                },
                STEP,
            )?;
            if let Some(sending) = sending {
                let _sent = cx.device(b)?.wait(sending, STEP)?;
            }
            if n % 20 == 0 {
                take(cx, AP)?;
            }
        }
        stretches(cx, &format!("{name}, moves"), &mut all)?;
    }
    for _ in 0..20 {
        again(cx, false)?;
    }
    stretches(cx, "twenty wakes", &mut all)?;
    measure(cx, 40, Some(1))?;
    again(cx, false)?;
    let reads = measure(cx, 45, None)?;
    stretches(
        cx,
        &format!("one wake at the supply's bound, {reads} reads"),
        &mut all,
    )?;
    join(
        cx,
        AP,
        Join {
            at: 0,
            peer: own,
            protection: Protection::Open,
            traffic: Traffic::Qos,
        },
    )?;
    let heard = beside(cx, true, 2)?;
    println!("{heard} heard behind it");
    all.push(format!("{heard} heard behind it"));
    keep(cx, AP, "written/phy-stretches", &all);
    Ok(())
}

/// One registration: the search and what it calibrated.
fn registered(cx: &mut Cx<'_>, name: &str, all: &mut Vec<String>) -> Result<(), Failure> {
    let mut search = [0; 6];
    for (k, value) in (0..).zip(&mut search) {
        *value = measure(cx, 48 + k, Some(0))?;
    }
    let [runs, least, most, rounds, limited, _] = search;
    let of = |code: u32| i64::from(code) - 0x8000;
    let mut results = Vec::new();
    for k in 0..52 {
        results.push(measure(cx, 160 + k, None)?);
    }
    let line = format!(
        "{name}: registrations {}, {runs} searches, codes {} to {}, {rounds} rounds, {limited} limited; rc {} saturated {} dc {:?} reference {:?} cap {:?} curve {:?} rx {:x?}",
        measure(cx, 44, None)?,
        of(least),
        of(most),
        results[0],
        results[1],
        &results[2..22],
        &results[22..24],
        &results[24..30],
        &results[30..33],
        &results[33..52],
    );
    println!("{line}");
    all.push(line);
    Ok(())
}

fn phy_registrations(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let _own = links(cx)?;
    let mut all = Vec::new();
    registered(cx, "cold", &mut all)?;
    for channel in [0, 13, 1] {
        measure(cx, 46, Some(channel))?;
        for n in 0..10 {
            again(cx, true)?;
            registered(cx, &format!("on {channel} {n}"), &mut all)?;
        }
    }
    measure(cx, 46, Some(0))?;
    for n in 0..20 {
        measure(cx, 41, Some(n % 2))?;
        again(cx, true)?;
        registered(
            cx,
            &format!(
                "scale {} {n}",
                if n % 2 == 0 { "written" } else { "left out" }
            ),
            &mut all,
        )?;
    }
    measure(cx, 41, Some(0))?;
    for n in 0..4 {
        measure(cx, 42, Some(1))?;
        again(cx, true)?;
        let mut points = Vec::new();
        for k in 0..10 {
            let at = 64 + 3 * k;
            let what = measure(cx, at, None)?;
            let [i, q] = [
                measure(cx, at + 1, None)?.cast_signed(),
                measure(cx, at + 2, None)?.cast_signed(),
            ];
            points.push(format!(
                "path {} {:#05x}: {i} {q}",
                1 + (what >> 16),
                what & 0xffff
            ));
        }
        println!("points {n}: {points:?}");
        all.push(format!("points {n}: {points:?}"));
        registered(cx, &format!("points {n}"), &mut all)?;
    }
    keep(cx, AP, "written/phy-registrations", &all);
    Ok(())
}

fn phy_hot(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let _own = links(cx)?;
    let mut all = Vec::new();
    registered(cx, "cold", &mut all)?;
    stretches(cx, "cold", &mut all)?;
    for traffic in [false, true] {
        for asked in [2, 3] {
            measure(cx, 47, Some(asked))?;
            let heard = beside(cx, traffic, 20)?;
            measure(cx, 47, Some(0))?;
            let what = if asked == 2 {
                "RFPLL and power"
            } else {
                "all four branches"
            };
            stretches(
                cx,
                &format!("traffic {traffic}, {what}, {heard} heard"),
                &mut all,
            )?;
        }
    }
    let heard = beside(cx, true, 600)?;
    println!("{heard} heard");
    stretches(cx, "ten minutes of traffic", &mut all)?;
    for n in 0..10 {
        again(cx, true)?;
        registered(cx, &format!("hot {n}"), &mut all)?;
    }
    keep(cx, AP, "written/phy-hot", &all);
    Ok(())
}

/// A registration with the DAC scale's two writes, and one whose scale is zero, by turns.
fn phy_scale(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let _own = links(cx)?;
    let mut all = Vec::new();
    registered(cx, "cold", &mut all)?;
    for n in 0..24 {
        measure(cx, 41, Some(n % 2))?;
        again(cx, true)?;
        let kind = if n % 2 == 0 { "written" } else { "zero" };
        let found = measure(cx, 56, Some(0))?;
        registered(cx, &format!("scale {kind} {n} found {found:05x}"), &mut all)?;
    }
    measure(cx, 41, Some(0))?;
    keep(cx, AP, "written/phy-scale", &all);
    Ok(())
}
