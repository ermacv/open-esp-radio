//! MEASURE: the third session of `tasks/750`: J (`headers`), U (`strangers`) and W (`narrow`).

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{
    self as service, Agreed, Agreement, AmpduAir, Bound, Burst, Bursted, Category, Disturb,
    FrameSent, Guard, HeAir, HeGuard, Headers, HeadersAre, HtAir, Network, NetworkIs, Rate, Record,
    RtsThreshold, SendFrame, Spacing, Strangers, StrangersAre, Stream, StreamBss, StreamCipher,
    StreamEnded, StreamPpdu, Streamed, To, Width, Window, Windowed, Words, WordsAre,
};
use oer_portable_crypto_software_aes::SoftwareAes128;
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_security_cipher::ccmp_mpdu::CcmpAssociation;
use oer_protocols_ieee80211_wire::security::Spp;

use crate::figures::mac;
use crate::first_frame::{fresh_receiver, fresh_sender, stop_receiver, target};
use crate::{JAMMER, RECEIVER, SENDER, STEP, keep, within};

type Table = Vec<serde_json::Value>;

fn told(table: &mut Table, line: serde_json::Value) {
    println!("{line}");
    table.push(line);
}

/// `role`'s words written, then read.
fn words(
    cx: &mut Cx<'_>,
    role: &str,
    writes: &[(u16, u32)],
    reads: &[u16],
) -> Result<Vec<u32>, Failure> {
    let request = Words {
        writes: writes.iter().copied().collect(),
        reads: reads.iter().copied().collect(),
    };
    match cx.device(role)?.call(request, STEP)? {
        WordsAre::Read(words) => Ok(words.to_vec()),
        other => Err(Failure::Fail(format!("{role}: words: {other:?}"))),
    }
}

fn pair(cx: &mut Cx<'_>) -> Result<([u8; 6], [u8; 6]), Failure> {
    let sender = fresh_sender(cx, None)?;
    let receiver = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    Ok((sender, receiver))
}

const fn stream(frames: u16, length: u16, rate: AmpduAir) -> Stream {
    Stream {
        frames,
        length,
        start: 0,
        category: Category::BestEffort,
        cipher: StreamCipher::Open,
        ppdu: StreamPpdu::Aggregates {
            window: 64,
            spacing: Spacing::NoRestriction,
            rate,
        },
        bss: StreamBss {
            color: 0,
            threshold: RtsThreshold::Off,
        },
        disturb: Disturb::Nothing,
        bound: Bound::At20,
        ends: service::Ends::Ours,
    }
}

const fn ht(mcs: u8, width: Width) -> AmpduAir {
    AmpduAir::Ht(HtAir {
        mcs,
        guard: Guard::Long,
        width,
    })
}

fn agreement(cx: &mut Cx<'_>, request: Agreement) -> Result<(), Failure> {
    match cx.device(RECEIVER)?.call(request, STEP)? {
        Agreed::Entry(_) => Ok(()),
        other @ Agreed::Refused(_) => Err(Failure::Fail(format!("agreement: {other:?}"))),
    }
}

/// `stream` under an agreement, through a window of `millis`.
fn streamed(cx: &mut Cx<'_>, stream: Stream, millis: u32) -> Result<(Streamed, Windowed), Failure> {
    agreement(
        cx,
        Agreement::Open {
            tid: stream.category.tid(),
            start: stream.start,
            window: 64,
        },
    )?;
    let posted = cx.device(RECEIVER)?.post(Window {
        millis,
        record: Record::Counts,
    })?;
    std::thread::sleep(std::time::Duration::from_millis(100));
    let sent: Streamed = cx.device(SENDER)?.call(stream, within(millis))?;
    let windowed: Windowed = cx.device(RECEIVER)?.wait(posted, within(millis))?;
    agreement(cx, Agreement::Close)?;
    Ok((sent, windowed))
}

fn seen(cx: &mut Cx<'_>) -> Result<service::HeadersSeen, Failure> {
    match cx.device(RECEIVER)?.call(Headers, STEP)? {
        HeadersAre::Seen(seen) => Ok(seen),
        other @ HeadersAre::Refused(_) => Err(Failure::Fail(format!("headers: {other:?}"))),
    }
}

/// J: the units' headers of frames of one buffer and of more, by rate and format.
pub(crate) fn headers(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    pair(cx)?;
    for (name, length, rate) in [
        ("100 octets at 6M", 100, Rate::Ofdm6M),
        ("700 at 6M", 700, Rate::Ofdm6M),
        ("1500 at 6M", 1_500, Rate::Ofdm6M),
        ("700 at 54M", 700, Rate::Ofdm54M),
        ("1500 at 54M", 1_500, Rate::Ofdm54M),
    ] {
        let _cleared = seen(cx)?;
        let posted = cx.device(RECEIVER)?.post(Window {
            millis: 1_500,
            record: Record::Counts,
        })?;
        std::thread::sleep(std::time::Duration::from_millis(100));
        let sent: Bursted = cx.device(SENDER)?.call(
            Burst {
                to: To::Receiver { length },
                frames: 200,
                gap_micros: 1_500,
                rate,
            },
            within(1_500),
        )?;
        let _windowed: Windowed = cx.device(RECEIVER)?.wait(posted, within(1_500))?;
        let seen = seen(cx)?;
        told(
            &mut table,
            serde_json::json!({ "row": name, "sent": format!("{sent:?}"), "seen": seen }),
        );
    }
    for (name, stream) in [
        ("A-MPDU, MCS 7", stream(400, 1_500, ht(7, Width::Mhz20))),
        ("A-MPDU, MCS 0", stream(100, 1_500, ht(0, Width::Mhz20))),
        (
            "A-MPDU, HE MCS 4",
            stream(
                200,
                1_500,
                AmpduAir::He(HeAir {
                    mcs: 4,
                    guard: HeGuard::Ltf2xNs800,
                }),
            ),
        ),
    ] {
        let _cleared = seen(cx)?;
        let (sent, _) = streamed(cx, stream, 1_000)?;
        let seen = seen(cx)?;
        told(
            &mut table,
            serde_json::json!({ "row": name, "sent": sent.tally, "seen": seen }),
        );
    }
    keep(cx, RECEIVER, "headers", &table);
    stop_receiver(cx)
}

const KEY: [u8; 16] = *b"a-key-of-nobody-";
const TIMES: u16 = 50;

/// What a client that the access point lost may send.
#[derive(Clone, Copy, Debug)]
enum Lost {
    Data,
    SealedData,
    SealedQosData,
    Null,
    QosNull,
    PsPoll,
    BlockAckReq,
    BlockAck,
}

/// The frame of `client` to the access point `ap` (IEEE Std 802.11-2020, 9.3.1.5, 9.3.1.7, 9.3.1.8
/// and 9.3.2.1).
fn frame(what: Lost, ap: [u8; 6], client: [u8; 6], number: u8) -> Vec<u8> {
    let control = match what {
        Lost::Data => [0x08, 0x01],
        Lost::SealedData => [0x08, 0x41],
        Lost::SealedQosData => [0x88, 0x41],
        Lost::Null => [0x48, 0x01],
        Lost::QosNull => [0xc8, 0x01],
        Lost::PsPoll => [0xa4, 0x10],
        Lost::BlockAckReq => [0x84, 0x00],
        Lost::BlockAck => [0x94, 0x00],
    };
    let mut frame = control.to_vec();
    frame.extend(match what {
        Lost::PsPoll => [0x01, 0xc0],
        _ => [0, 0],
    });
    frame.extend(ap);
    frame.extend(client);
    match what {
        Lost::PsPoll => return frame,
        Lost::BlockAckReq => {
            frame.extend([0x04, 0x00, 0x00, 0x00]);
            return frame;
        }
        Lost::BlockAck => {
            frame.extend([0x04, 0x00, 0x00, 0x00]);
            frame.extend([0xff; 8]);
            return frame;
        }
        _ => {}
    }
    frame.extend(ap);
    frame.extend([0, 0]);
    if matches!(what, Lost::SealedQosData | Lost::QosNull) {
        frame.extend([0, 0]);
    }
    let sealed = matches!(what, Lost::SealedData | Lost::SealedQosData);
    if sealed {
        frame.extend([number, 0, 0, 0x20, 0, 0, 0, 0]);
    }
    if !matches!(what, Lost::Null | Lost::QosNull) {
        frame.extend([0xaa, 0xaa, 0x03, 0, 0, 0, 0x88, 0xb5]);
        frame.extend((0..32).map(|octet: u8| octet ^ 0x33));
    }
    if sealed {
        frame.extend([0; 8]);
        CcmpAssociation::new(Spp::NotNegotiated)
            .seal(&mut SoftwareAes128, &Ccmp128Key::new(&KEY), &mut frame)
            .expect("the host seals its own frame");
    }
    frame
}

/// The words of the dump of errors, and what `libpp[hal_debug.o]::dbg_dump_rx_errors` puts there.
const DUMP: [u16; 3] = [0x0a4, 0x0e8, 0x0ec];

struct Strange {
    ap: [u8; 6],
    client: [u8; 6],
    number: u8,
}

impl Strange {
    fn row(
        &mut self,
        cx: &mut Cx<'_>,
        table: &mut Table,
        when: &str,
        what: Lost,
    ) -> Result<(), Failure> {
        self.number += 1;
        let octets = frame(what, self.ap, self.client, self.number);
        let before = mac(cx)?;
        let posted = cx.device(RECEIVER)?.post(Window {
            millis: 600,
            record: Record::Counts,
        })?;
        std::thread::sleep(std::time::Duration::from_millis(60));
        let sent: FrameSent = cx.device(SENDER)?.call(
            SendFrame {
                octets: octets.iter().copied().collect(),
                times: TIMES,
                gap_micros: 2_000,
            },
            STEP,
        )?;
        let windowed: Windowed = cx.device(RECEIVER)?.wait(posted, STEP)?;
        let others = match &windowed {
            Windowed::Counted {
                counts, foreign, ..
            } => Some(serde_json::json!({
                "singles": counts.singles,
                "chains": counts.chains,
                "foreign": counts.foreign,
                "named": foreign,
            })),
            _ => None,
        };
        let after = mac(cx)?;
        let kinds = match cx.device(RECEIVER)?.call(Strangers, STEP)? {
            StrangersAre::Kinds(kinds) => kinds,
            other @ StrangersAre::Refused(_) => {
                return Err(Failure::Fail(format!("strangers: {other:?}")));
            }
        };
        told(
            table,
            serde_json::json!({
                "when": when,
                "row": format!("{what:?}"),
                "sent": format!("{sent:?}"),
                "came": kinds,
                "window": others,
                "counters": moved(&before, &after),
            }),
        );
        Ok(())
    }
}

/// The counters that moved, by their names.
fn moved<T: serde::Serialize>(before: &T, after: &T) -> serde_json::Value {
    let flat = |of: &T| {
        let mut flat = std::collections::BTreeMap::new();
        if let Ok(serde_json::Value::Array(parts)) = serde_json::to_value(of) {
            for part in parts {
                if let serde_json::Value::Object(fields) = part {
                    for (name, value) in fields {
                        if let Some(value) = value.as_u64() {
                            flat.insert(name, value);
                        }
                    }
                }
            }
        }
        flat
    };
    let before = flat(before);
    flat(after)
        .into_iter()
        .filter_map(|(name, value)| {
            let was = before.get(&name).copied().unwrap_or(0);
            (was != value).then(|| (name, serde_json::json!([was, value])))
        })
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// U: what the access point's interface gives of a client that it does not know.
pub(crate) fn strangers(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    let (client, _) = pair(cx)?;
    let ap = match cx.device(RECEIVER)?.call(Network, STEP)? {
        NetworkIs::Open(ap) => ap,
        other @ NetworkIs::Refused(_) => return Err(Failure::Fail(format!("network: {other:?}"))),
    };
    let mut strange = Strange {
        ap,
        client,
        number: 0,
    };
    let as_started = words(cx, RECEIVER, &[], &DUMP)?;
    told(
        &mut table,
        serde_json::json!({ "words": as_started.iter().map(|word| format!("{word:08x}")).collect::<Vec<_>>() }),
    );
    let &[first, station, access_point] = as_started.as_slice() else {
        return Err(Failure::Fail("three words were asked".into()));
    };
    const ON: u32 = 1 << 16;
    const MASK: u32 = 0x3ff << 17;
    let select = |interfaces: u32| first & !0xf000 | interfaces << 12;
    let started = [first, station, access_point];
    let settings = [
        ("as started", started),
        ("bit 12, 0x0e8", [select(1), station | ON, access_point]),
        ("bit 12, 0x0ec", [select(1), station, access_point | ON]),
        ("bit 13, 0x0e8", [select(2), station | ON, access_point]),
        ("bit 13, 0x0ec", [select(2), station, access_point | ON]),
        (
            "bit 13, 0x0ec, mask 0",
            [select(2), station, access_point & !MASK | ON],
        ),
        (
            "bit 13, 0x0ec, mask whole",
            [select(2), station, access_point | MASK | ON],
        ),
        ("bit 13, 0x0ec, off", [select(2), station, access_point]),
        ("both", [select(3), station | ON, access_point | ON]),
    ];
    let set = |cx: &mut Cx<'_>, to: [u32; 3]| {
        let writes = [(DUMP[0], to[0]), (DUMP[1], to[1]), (DUMP[2], to[2])];
        words(cx, RECEIVER, &writes, &DUMP)
    };
    for (name, to) in settings {
        let read = set(cx, to)?;
        let when = format!("{name}: {read:08x?}");
        for what in [Lost::SealedData, Lost::SealedQosData] {
            strange.row(cx, &mut table, &when, what)?;
        }
        // What comes unsealed comes so still.
        if to == started || name == "bit 13, 0x0ec" {
            for what in [
                Lost::Data,
                Lost::Null,
                Lost::QosNull,
                Lost::PsPoll,
                Lost::BlockAckReq,
                Lost::BlockAck,
            ] {
                strange.row(cx, &mut table, &when, what)?;
            }
        }
    }
    // The price: nobody of ours sends.
    for turn in 0..3 {
        for (name, to) in [settings[0], settings[1], settings[4], settings[5]] {
            set(cx, to)?;
            let windowed: Windowed = cx.device(RECEIVER)?.call(
                Window {
                    millis: 3_000,
                    record: Record::Counts,
                },
                within(3_000),
            )?;
            let Windowed::Counted {
                counts, foreign, ..
            } = windowed
            else {
                return Err(Failure::Fail(format!("{name}: {windowed:?}")));
            };
            told(
                &mut table,
                serde_json::json!({
                    "price": name,
                    "turn": turn,
                    "singles": counts.singles,
                    "chains": counts.chains,
                    "named": foreign,
                }),
            );
        }
    }
    set(cx, started)?;
    strange.row(cx, &mut table, "as started again", Lost::SealedData)?;
    keep(cx, RECEIVER, "strangers", &table);
    stop_receiver(cx)
}

const CCA_CONTROL: u16 = 0xc5c;
const SND20: u16 = 0xc94;

/// W: what a 40 MHz chain does while the second channel is said to be busy.
pub(crate) fn narrow(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    pair(cx)?;
    let short = stream(800, 1_500, ht(7, Width::Mhz40));
    let long = Stream {
        frames: 480,
        bound: Bound::ItsOwn,
        ..stream(480, 1_500, ht(0, Width::Mhz40))
    };
    let at_20 = stream(200, 1_500, ht(7, Width::Mhz20));
    let start = words(cx, SENDER, &[], &[CCA_CONTROL, SND20])?;
    for (name, aux, force, sent_20, stream) in [
        ("control: a rate of 20 MHz", 0, 0, 0x2020, at_20),
        ("W0 short", 0, 0, 0x2020, short),
        ("W0 long", 0, 0, 0x2020, long),
        ("W1 short, aux 3", 3, 0, 0x2020, short),
        ("W1 long, aux 3", 3, 0, 0x2020, long),
        ("W2 short, aux 2", 2, 0, 0x2020, short),
        ("aux 1 short", 1, 0, 0x2020, short),
        ("W4 short, 0xff", 0, 0, 0x20ff, short),
        ("W4 short, 0xff, aux 3", 3, 0, 0x20ff, short),
        ("W5 short", 0, 0, 0x2020, short),
        ("force 2 short", 0, 2, 0x2020, short),
        ("W3 short, force 3", 0, 3, 0x2020, short),
    ] {
        let cca = words(cx, SENDER, &[], &[CCA_CONTROL])?
            .first()
            .copied()
            .unwrap_or(0);
        let read = words(
            cx,
            SENDER,
            &[
                (CCA_CONTROL, cca & 0x0fff_ffff | aux << 28 | force << 30),
                (SND20, sent_20),
            ],
            &[CCA_CONTROL, SND20],
        )?;
        let (sent, came) = streamed(cx, stream, 2_500)?;
        let after = words(cx, SENDER, &[], &[CCA_CONTROL, SND20])?;
        let units = match &came {
            Windowed::Counted { stream, .. } => Some(*stream),
            _ => None,
        };
        let hex = |words: &[u32]| {
            words
                .iter()
                .map(|word| format!("{word:08x}"))
                .collect::<Vec<_>>()
        };
        told(
            &mut table,
            serde_json::json!({
                "row": name,
                "words": hex(&read),
                "words after": hex(&after),
                "ended": sent.ended,
                "tally": sent.tally,
                "chain": sent.chain,
                "came": units,
            }),
        );
        if sent.ended != StreamEnded::Sent {
            stop_receiver(cx)?;
            pair(cx)?;
        } else {
            words(
                cx,
                SENDER,
                &[(CCA_CONTROL, cca & 0x0fff_ffff), (SND20, 0x2020)],
                &[],
            )?;
        }
    }
    told(
        &mut table,
        serde_json::json!({ "words at the start": start }),
    );
    keep(cx, SENDER, "narrow", &table);
    stop_receiver(cx)
}

/// The third board's power index, and where it sends.
fn aside(cx: &mut Cx<'_>, power: Option<i8>, to: service::Where) -> Result<(), Failure> {
    match cx
        .device(JAMMER)?
        .call(service::Aside { power, to }, STEP)?
    {
        service::AsideIs::There => Ok(()),
        other => Err(Failure::Fail(format!("jammer: {other:?}"))),
    }
}

/// How the receiver, on channel 9, has the third board's frames: how many of 100, and their RSSI.
fn heard(cx: &mut Cx<'_>, table: &mut Table, name: String) -> Result<(), Failure> {
    let posted = cx.device(RECEIVER)?.post(Window {
        millis: 700,
        record: Record::Counts,
    })?;
    std::thread::sleep(std::time::Duration::from_millis(60));
    let sent: Bursted = cx.device(JAMMER)?.call(
        Burst {
            to: To::Receiver { length: 100 },
            frames: 100,
            gap_micros: 1_000,
            rate: Rate::Ofdm6M,
        },
        STEP,
    )?;
    let windowed: Windowed = cx.device(RECEIVER)?.wait(posted, STEP)?;
    let Windowed::Counted { counts, signal, .. } = windowed else {
        return Err(Failure::Fail(format!("{name}: {windowed:?}")));
    };
    told(
        table,
        serde_json::json!({
            "heard": name,
            "patterns": counts.patterns,
            "signal": signal,
            "jammer": format!("{sent:?}").chars().take(80).collect::<String>(),
        }),
    );
    Ok(())
}

/// One row: `stream` with the third board silent or sending 1 500 octets at 6 Mb/s one after
/// another; the mean of its chains' spans, in cycles.
fn jam_row(
    cx: &mut Cx<'_>,
    table: &mut Table,
    name: &str,
    jams: bool,
    (aux, sent_20): (u32, u32),
    stream: Stream,
) -> Result<u32, Failure> {
    words(
        cx,
        SENDER,
        &[(CCA_CONTROL, aux << 28), (SND20, sent_20)],
        &[],
    )?;
    let burst = match jams {
        false => None,
        true => Some(cx.device(JAMMER)?.post(Burst {
            to: To::ProbeRequest { length: 1_500 },
            frames: 700,
            gap_micros: 0,
            rate: Rate::Ofdm6M,
        })?),
    };
    let (sent, came) = streamed(cx, stream, 1_300)?;
    let jam: Option<Bursted> = match burst {
        None => None,
        Some(burst) => Some(cx.device(JAMMER)?.wait(burst, within(8_000))?),
    };
    if jams && !matches!(jam, Some(Bursted::Sent { ended: 700, .. })) {
        return Err(Failure::Fail(format!("{name}: the jammer: {jam:?}")));
    }
    let units = match &came {
        Windowed::Counted { stream, .. } => Some(*stream),
        _ => None,
    };
    told(
        table,
        serde_json::json!({
            "row": name,
            "ended": sent.ended,
            "tally": sent.tally,
            "chain": sent.chain,
            "came": units,
        }),
    );
    if sent.ended != StreamEnded::Sent {
        return Err(Failure::Fail(format!("{name}: {:?}", sent.ended)));
    }
    Ok(sent
        .chain
        .sum
        .checked_div(u32::from(sent.chain.count))
        .unwrap_or(0))
}

/// W with a third board on the second channel, at powers from its own down: the boards lie so near
/// that a loud one is heard in both halves.
pub(crate) fn jammed(cx: &mut Cx<'_>) -> Result<(), Failure> {
    use service::Where;
    const POWERS: [Option<i8>; 7] = [
        None,
        Some(32),
        Some(24),
        Some(16),
        Some(8),
        Some(0),
        Some(-8),
    ];
    let mut table = Table::new();
    let (sender, receiver) = pair(cx)?;
    let device = cx.device(JAMMER)?;
    device.reset()?;
    let up = device.call(service::BringUp, crate::BRING_UP)?;
    let service::BroughtUp::Up {
        station: jammer, ..
    } = up
    else {
        return Err(Failure::Fail(format!("jammer: {up:?}")));
    };
    let aimed = device.call(service::Target { receiver }, STEP)?;
    if aimed != service::Targeted::Targeted {
        return Err(Failure::Fail(format!("jammer: {aimed:?}")));
    }
    let expect = |cx: &mut Cx<'_>, sender| match cx
        .device(RECEIVER)?
        .call(service::Expect { sender }, STEP)?
    {
        service::Expecting::Expecting => Ok(()),
        other @ service::Expecting::Refused(_) => {
            Err(Failure::Fail(format!("receiver: expect: {other:?}")))
        }
    };
    expect(cx, jammer)?;
    for power in POWERS {
        aside(cx, power, Where::Stays)?;
        heard(cx, &mut table, format!("on 9 at {power:?}"))?;
    }
    aside(cx, None, Where::Channel13)?;
    heard(cx, &mut table, "on 13 at its own".into())?;
    expect(cx, sender)?;

    let short = stream(400, 1_500, ht(7, Width::Mhz40));
    let at_20 = stream(200, 1_500, ht(7, Width::Mhz20));
    let long = Stream {
        bound: Bound::ItsOwn,
        ..stream(200, 1_500, ht(0, Width::Mhz40))
    };
    let own = (0, 0x2020);
    let quiet_20 = jam_row(cx, &mut table, "quiet, 20 MHz", false, own, at_20)?;
    jam_row(cx, &mut table, "quiet, short", false, own, short)?;
    jam_row(cx, &mut table, "quiet, long", false, own, long)?;
    let mut clean = None;
    for power in POWERS {
        aside(cx, power, Where::Stays)?;
        let name = format!("20 MHz under {power:?}");
        let control = jam_row(cx, &mut table, &name, true, own, at_20)?;
        let name = format!("short under {power:?}");
        jam_row(cx, &mut table, &name, true, own, short)?;
        // The loudest that leaves the primary channel alone, within a tenth.
        if clean.is_none() && control < quiet_20 + quiet_20 / 10 {
            clean = Some(power);
        }
    }
    if let Some(power) = clean {
        aside(cx, power, Where::Stays)?;
        for (name, settings, stream) in [
            ("long", own, long),
            ("aux 1", (1, 0x2020), short),
            ("aux 2", (2, 0x2020), short),
            ("aux 3", (3, 0x2020), short),
            ("0x00", (0, 0x2000), short),
            ("0xff", (0, 0x20ff), short),
            ("short again", own, short),
        ] {
            let name = format!("{name} under {power:?}");
            jam_row(cx, &mut table, &name, true, settings, stream)?;
        }
    }
    jam_row(cx, &mut table, "quiet, short, again", false, own, short)?;
    keep(cx, SENDER, "jammed", &table);
    stop_receiver(cx)
}

/// 752/17b: a chain with the vendor's two ends under a third board on the second channel, at the powers
/// at which the primary channel is left alone.
pub(crate) fn two_ends(cx: &mut Cx<'_>) -> Result<(), Failure> {
    use service::{Ends, Where};
    let mut table = Table::new();
    let (_, receiver) = pair(cx)?;
    let device = cx.device(JAMMER)?;
    device.reset()?;
    let up = device.call(service::BringUp, crate::BRING_UP)?;
    if !matches!(up, service::BroughtUp::Up { .. }) {
        return Err(Failure::Fail(format!("jammer: {up:?}")));
    }
    let aimed = device.call(service::Target { receiver }, STEP)?;
    if aimed != service::Targeted::Targeted {
        return Err(Failure::Fail(format!("jammer: {aimed:?}")));
    }
    aside(cx, None, Where::Channel13)?;
    let short = stream(400, 1_500, ht(7, Width::Mhz40));
    let at_20 = stream(200, 1_500, ht(7, Width::Mhz20));
    let own = (0, 0x2020);
    for turn in 0..2 {
        // The third board's power: none, -26 dBm and -28 dBm at the receiver.
        for power in [None, Some(-8), Some(32)] {
            if power.is_some() {
                aside(cx, power, Where::Stays)?;
            }
            for (row, stream) in [
                ("20 MHz", at_20),
                ("one end", short),
                (
                    "two ends",
                    Stream {
                        ends: Ends::Two,
                        ..short
                    },
                ),
                (
                    "the last alone",
                    Stream {
                        ends: Ends::LastAlone,
                        ..short
                    },
                ),
            ] {
                let name = format!("{turn} {row} under {power:?}");
                jam_row(cx, &mut table, &name, power.is_some(), own, stream)?;
                // Queue 0's HT_SIGNAL, HT_DESCRIPTOR_COUNTS, DATA_LENGTH and LENGTH_CONTROL, as its
                // last chain left them.
                let read = words(cx, SENDER, &[], &[0x14e8, 0x1504, 0x150c, 0x1510])?;
                println!("measure words {name}: {read:08x?}");
                told(
                    &mut table,
                    serde_json::json!({ "words of": name, "read": format!("{read:08x?}") }),
                );
            }
        }
    }
    keep(cx, SENDER, "two-ends", &table);
    stop_receiver(cx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_client_s_frames_have_their_lengths_and_the_sealed_ones_hide_their_body() {
        let (ap, client) = ([2; 6], [4; 6]);
        for (what, length) in [
            (Lost::Data, 24 + 8 + 32),
            (Lost::SealedData, 24 + 8 + 8 + 32 + 8),
            (Lost::SealedQosData, 26 + 8 + 8 + 32 + 8),
            (Lost::Null, 24),
            (Lost::QosNull, 26),
            (Lost::PsPoll, 16),
            (Lost::BlockAckReq, 20),
            (Lost::BlockAck, 28),
        ] {
            let frame = frame(what, ap, client, 7);
            assert_eq!(frame.len(), length, "{what:?}");
            assert_eq!((&frame[4..10], &frame[10..16]), (&ap[..], &client[..]));
            assert!(frame.len() <= service::FRAME_OCTETS);
        }
        let sealed = frame(Lost::SealedQosData, ap, client, 7);
        assert_ne!(sealed[34..42], [0xaa, 0xaa, 0x03, 0, 0, 0, 0x88, 0xb5]);
    }

    #[test]
    fn the_counters_that_moved_are_named() {
        let mac = service::MacCounters::default();
        let after = service::MacCounters { mpdu: 5, ..mac };
        let decode = service::DecodeCounters::default();
        assert_eq!(
            moved(&(mac, decode), &(after, decode)),
            serde_json::json!({ "mpdu": [0, 5] })
        );
    }
}
