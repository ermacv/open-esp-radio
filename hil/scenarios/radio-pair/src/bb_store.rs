//! MEASURE, not for main: what a store into WIFI_BB does with CLK_WIFI_APB_EN shut, in three boots.

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{
    BringUp, BroughtUp, PassThreshold, Passes, PassesSet, SetPasses,
};

use crate::{BRING_UP, RECEIVER, STEP};

pub(crate) fn bb_store(cx: &mut Cx<'_>) -> Result<(), Failure> {
    for boot in 0..3_u32 {
        let receiver = cx.device(RECEIVER)?;
        receiver.reset()?;
        match receiver.request(BringUp, BRING_UP) {
            Ok(BroughtUp::Up { .. }) => {}
            other => {
                println!("bb-store [{boot}]: no bring-up, {other:?}");
                receiver.follow_restart()?;
                continue;
            }
        }
        let mut words = Vec::new();
        for at in 0..6 {
            let ask = SetPasses {
                passes: Passes::Every {
                    millis: 0xc80c_0000 | at,
                    threshold: PassThreshold::Vendor,
                },
            };
            let PassesSet::Set(told) = receiver.call(ask, STEP)? else {
                return Err(Failure::Incomplete("refused".to_owned()));
            };
            words.extend([told.passes, told.recalibrated, told.longest_light_micros]);
        }
        let hex: Vec<_> = words.iter().map(|word| format!("{word:#x}")).collect();
        println!("bb-store [{boot}]: gates {}", hex[0]);
        println!("bb-store [{boot}]: +0x30 {}", hex[1..9].join(" "));
        println!("bb-store [{boot}]: +0xc80 {}", hex[9..17].join(" "));
        cx.measure(format!("bb-store.{boot}"), serde_json::json!(hex));
    }
    Ok(())
}
