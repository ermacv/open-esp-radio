//! The alarm of hart 1's executor over the table's entry.

use oer_soc_espressif_esp32s31_composition::{
    Esp32s31,
    secondary::{Hart1, Second},
    start::Time,
};
use oer_soc_espressif_esp32s31_hal::peripherals::system_timer::SystimerAlarm0;
use oer_soc_espressif_family_platform_executor::{AlarmGrant, grant};

use crate::{Alarm1Token, InterruptTable};

/// The alarm of hart 1's executor: what crosses to that hart, which opens it for as long
/// as its tasks wait for a time.
pub type Alarm = AlarmGrant<Esp32s31, 1, Alarm1Token>;

/// Give hart 1's executor `part`, a comparator that hart 0 programs.
pub fn alarm<S: Second<Table = InterruptTable>>(
    time: &mut Time,
    hart1: &Hart1<S>,
    token: Alarm1Token,
    part: SystimerAlarm0,
) -> Alarm {
    grant::<Esp32s31, 1, _, _, _, _>(time, hart1.rows(), token, part)
}
