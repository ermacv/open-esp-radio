//! MEASURE, not for main: a boot for each set of the three gates.

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{
    BringUp, BroughtUp, PassThreshold, Passes, PassesSet, SetPasses,
};

use crate::{BRING_UP, RECEIVER, STEP};

pub(crate) fn brx_clock(cx: &mut Cx<'_>) -> Result<(), Failure> {
    for gates in 0..8_u32 {
        let receiver = cx.device(RECEIVER)?;
        receiver.reset()?;
        let ask = SetPasses {
            passes: Passes::Every {
                millis: 0xc10c_0000 | gates,
                threshold: PassThreshold::Vendor,
            },
        };
        receiver.call(ask, STEP)?;
        let ended = match receiver.request(BringUp, BRING_UP) {
            Ok(BroughtUp::Up { .. }) => match receiver.call(ask, STEP)? {
                PassesSet::Set(told) => format!(
                    "answers: gates {:#x}, then {:#x}, loaded {:#x}",
                    told.passes, told.recalibrated, told.longest_light_micros
                ),
                other @ PassesSet::Refused(_) => format!("{other:?}"),
            },
            Ok(other) => format!("{other:?}"),
            Err(oer_board_host_link::CallError::Rebooted { .. }) => {
                receiver.follow_restart()?;
                "the board started again".to_owned()
            }
            Err(error) => return Err(Failure::Incomplete(error.to_string())),
        };
        let name = ["apb", "44m", "bb"]
            .iter()
            .enumerate()
            .filter(|(at, _)| gates >> at & 1 == 1)
            .map(|(_, name)| *name)
            .collect::<Vec<_>>()
            .join("+");
        println!("brx-clock [{name}]: {ended}");
        cx.measure(format!("brx-clock.{name}"), serde_json::json!(ended));
    }
    Ok(())
}
