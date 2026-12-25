//! MEASURE (`tasks/754`, H2): octets 56 to 63 of a receive buffer behind its release, by format.

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{
    Above, AboveIs, Agreed, Agreement, AmpduAir, Burst, Bursted, Category, Disturb, Guard, HeAir,
    HeGuard, HtAir, Rate, Record, RtsThreshold, Spacing, Stream, StreamBss, StreamCipher,
    StreamPpdu, Streamed, To, Width, Window, Windowed,
};

use crate::first_frame::{fresh_receiver, fresh_sender, stop_receiver, target};
use crate::{RECEIVER, SENDER, STEP, keep, within};

type Table = Vec<serde_json::Value>;

fn told(table: &mut Table, line: serde_json::Value) {
    println!("{line}");
    table.push(line);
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
            entry: 0,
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
    agreement(cx, Agreement::Close { entry: 0 })?;
    Ok((sent, windowed))
}

fn counts(cx: &mut Cx<'_>) -> Result<[u32; 9], Failure> {
    match cx.device(RECEIVER)?.call(Above, STEP)? {
        AboveIs::Counts(counts) => Ok(counts),
        other @ AboveIs::Refused(_) => Err(Failure::Fail(format!("above: {other:?}"))),
    }
}

fn row(name: &str, sent: &serde_json::Value, counts: [u32; 9]) -> serde_json::Value {
    let [units, no_56, no_60, again, at_56, at_60, late, least, most] = counts;
    serde_json::json!({
        "row": name, "sent": sent, "units": units,
        "unwritten at the release": [no_56, no_60],
        "read again": again, "changed": [at_56, at_60],
        "again after 100 us": late, "cycles between": [least, most],
    })
}

pub(crate) fn above(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Table::new();
    pair(cx)?;
    for (name, length, rate) in [
        ("1500 at 6M", 1_500, Rate::Ofdm6M),
        ("1500 at 54M", 1_500, Rate::Ofdm54M),
        ("100 at 54M", 100, Rate::Ofdm54M),
    ] {
        let _cleared = counts(cx)?;
        let posted = cx.device(RECEIVER)?.post(Window {
            millis: 1_500,
            record: Record::Counts,
        })?;
        std::thread::sleep(std::time::Duration::from_millis(100));
        let sent: Bursted = cx.device(SENDER)?.call(
            Burst {
                to: To::Receiver { length },
                frames: 400,
                gap_micros: 300,
                rate,
            },
            within(1_500),
        )?;
        let _windowed: Windowed = cx.device(RECEIVER)?.wait(posted, within(1_500))?;
        let counts = counts(cx)?;
        told(
            &mut table,
            row(name, &serde_json::json!(format!("{sent:?}")), counts),
        );
    }
    let he = |mcs, guard| AmpduAir::He(HeAir { mcs, guard });
    for (name, frames, length, rate, millis) in [
        ("HT MCS 7, 1500", 2_000, 1_500, ht(7, Width::Mhz20), 1_000),
        ("HT MCS 0, 1500", 400, 1_500, ht(0, Width::Mhz20), 1_500),
        ("HT MCS 7, 100", 2_000, 100, ht(7, Width::Mhz20), 1_000),
        (
            "HE MCS 4, 1500",
            2_000,
            1_500,
            he(4, HeGuard::Ltf2xNs800),
            1_500,
        ),
        (
            "HE MCS 9, 1500",
            2_000,
            1_500,
            he(9, HeGuard::Ltf2xNs800),
            1_000,
        ),
        (
            "HE MCS 0, 1500",
            400,
            1_500,
            he(0, HeGuard::Ltf4xNs3200),
            1_500,
        ),
        (
            "HE MCS 9, 100",
            2_000,
            100,
            he(9, HeGuard::Ltf2xNs800),
            1_000,
        ),
    ] {
        let _cleared = counts(cx)?;
        let (sent, windowed) = streamed(cx, stream(frames, length, rate), millis)?;
        let counts = counts(cx)?;
        let carried = format!("{windowed:?}");
        let mut line = row(name, &serde_json::json!(sent), counts);
        line["window"] = serde_json::json!(carried);
        told(&mut table, line);
    }
    keep(cx, RECEIVER, "above", &table);
    stop_receiver(cx)
}
