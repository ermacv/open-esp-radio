//! MEASURE, not for main: the cache's windows, and the leakage about the parabola's codes over the
//! forced passes of half a minute.

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{
    BringUp, BroughtUp, LEAKAGE_ON, Numbers, NumbersRead, PassThreshold, Passes, SetPasses,
};

use crate::{BRING_UP, RECEIVER, STEP};

fn page(cx: &mut Cx<'_>, page: u8) -> Result<[u32; 32], Failure> {
    match cx.device(RECEIVER)?.call(Numbers { page }, STEP)? {
        NumbersRead::Page(numbers) => Ok(numbers),
        other @ NumbersRead::Refused(_) => Err(Failure::Fail(format!("{other:?}"))),
    }
}

pub(crate) fn cache_windows(cx: &mut Cx<'_>) -> Result<(), Failure> {
    cx.device(RECEIVER)?.reset()?;
    for window in 0..8 {
        let numbers = page(cx, window)?;
        cx.measure(
            format!("cache.{window}"),
            serde_json::json!(numbers.to_vec()),
        );
    }
    Ok(())
}

pub(crate) fn leakage(cx: &mut Cx<'_>) -> Result<(), Failure> {
    cx.device(RECEIVER)?.reset()?;
    match cx.device(RECEIVER)?.call(BringUp, BRING_UP)? {
        BroughtUp::Up { .. } => {}
        other => return Err(Failure::Fail(format!("bring-up: {other:?}"))),
    }
    page(cx, LEAKAGE_ON)?;
    let passes = Passes::Every {
        millis: 200,
        threshold: PassThreshold::Zero,
    };
    cx.device(RECEIVER)?.call(SetPasses { passes }, STEP)?;
    std::thread::sleep(std::time::Duration::from_secs(30));
    let tally = cx.device(RECEIVER)?.call(
        SetPasses {
            passes: Passes::Vendor,
        },
        STEP,
    )?;
    cx.measure("leakage.tally", serde_json::json!(format!("{tally:?}")));
    for number in 8..12 {
        let numbers = page(cx, number)?;
        cx.measure(
            format!("leakage.{number}"),
            serde_json::json!(numbers.to_vec()),
        );
    }
    Ok(())
}
