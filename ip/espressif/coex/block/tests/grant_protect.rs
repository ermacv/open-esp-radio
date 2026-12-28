//! The PHY's request on a journal of register accesses, against literal words.

use oer_ip_espressif_coex_block::{
    grant_protect::{Priority, clocks},
    registers::{GrantProtect, SIZE},
};
use oer_portable_machine_mmio::{Block, ClockedBy, hook::Hooked};
use oer_portable_machine_model::{AsWritten, Direction, JournalLog, Region};
use oer_portable_values_address_space::Address;

const REGION: Region = match Region::new("coex", Address::new(0x1000), SIZE) {
    Some(region) => region,
    None => panic!("the block's words are a region"),
};

/// The block's clock, which a journal's memory does not ask for.
struct Clock;

impl ClockedBy<clocks::Function, Clock> for Hooked<'_, JournalLog<AsWritten>> {}

/// The request's writes stand while its guard lives, the withdrawal's two follow at its end, and
/// every bit that no field of them names is kept. Timer five lies at `+0x50`.
///
/// SOURCE(esp32s31): BLOB_LIBCOEX_HW_TIMER, BLOB_LIBCOEX_PHY_GRANT_PROTECT.
#[test]
fn the_request_stands_as_long_as_its_guard() {
    for fill in [0, u32::MAX] {
        let mut log = JournalLog::new(AsWritten);
        let memory = log.block(REGION, fill);
        let log = &log;
        let writes = || -> Vec<(u32, u32)> {
            let accesses = log.accesses();
            let written = accesses
                .iter()
                .filter(|access| access.direction == Direction::Write);
            written
                .map(|access| (access.offset.get(), access.value))
                .collect()
        };
        let mut timer = GrantProtect::new(Block::hooked(log, memory).expect("the block's words"));
        let mut clocked = timer.clocked(&Clock);
        assert_eq!(writes(), []);
        let requested = clocked.request(Priority::constant::<9>());
        let client = fill & !0x3000_0000;
        let priority = client & !0x0f00_0000 | 0x0900_0000;
        let begun = [
            (0x50, client),
            (0x50, priority),
            (0x50, priority & !0x00ff_ffff),
            (0x54, fill & !0x00ff_ffff),
            (0x5c, fill & !1),
            (0x58, fill | 1),
        ];
        assert_eq!(writes(), begun);
        drop(requested);
        assert_eq!(writes()[..6], begun);
        assert_eq!(writes()[6..], [(0x58, fill & !1), (0x5c, fill | 1)]);
    }
}
