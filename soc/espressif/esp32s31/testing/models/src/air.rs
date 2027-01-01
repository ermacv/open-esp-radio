//! What the chip's radio writes by itself while it stands: the MAC's local time and the noise that the
//! baseband hears, for a run whose own models have neither.

use core::cell::Cell;

use oer_ip_espressif_modem_pwr_block::registers::counter;
use oer_ip_espressif_wifi_bb_block::registers::noise_floor_measurement as noise;
use oer_ip_espressif_wifi_mac_block::registers::rx_error_dump;
use oer_portable_machine_model::{
    Answers, BlockFacts, BlockWords, Read, Region, RunInstant, Write, offset,
};
use oer_portable_values_bounded::bits::U32;

use crate::{facts, regions};

/// The floor that a board heard once it was steady, -92 dBm, in sixteenths of a dB of twelve bits.
///
/// SOURCE: HW_WIFI_NOISE_FLOOR_SETTLES_20261226 (steady some ten seconds into a boot), and the
/// register's description for the figure.
const SETTLED: U32<{ noise::SIGNED_SIXTEENTH_DB_CODE_WIDTH }> =
    U32::constant::<{ 4_096 - 16 * 92 }>();

/// The air round the chip, every other word at the facts.
#[derive(Debug)]
pub struct Air {
    /// Where the MAC's local time stands as the run begins, in microseconds.
    began: u32,
    floor: Cell<U32<{ noise::SIGNED_SIXTEENTH_DB_CODE_WIDTH }>>,
    /// The receive status beside the floor.
    status: U32<{ noise::BITS_12_18_OPAQUE_WIDTH }>,
}

impl Air {
    /// The air with the noise that a board heard. `began` is where the MAC's local time stands as the run
    /// begins, which wraps as the hardware's does; `status` is what the receiver's status beside it reads,
    /// of which no record says anything: a run that uses it says why.
    pub const fn new(began: u32, status: U32<{ noise::BITS_12_18_OPAQUE_WIDTH }>) -> Self {
        Self {
            began,
            floor: Cell::new(SETTLED),
            status,
        }
    }

    /// The MAC's local time at the run's `now`: a tick a microsecond, over its wrap.
    ///
    /// SOURCE: HIL_OPEN_MAC_LOCAL_TIME_RATE_2026_10_03.
    pub const fn local_time(&self, now: RunInstant) -> u32 {
        let [a, b, c, d, ..] = now.as_micros().to_le_bytes();
        self.began.wrapping_add(u32::from_le_bytes([a, b, c, d]))
    }

    /// The noise is `floor` from now on, in sixteenths of a dB.
    pub fn hears(&self, floor: U32<{ noise::SIGNED_SIXTEENTH_DB_CODE_WIDTH }>) {
        self.floor.set(floor);
    }
}

impl Answers for Air {
    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        if read.region == regions::modem_pwr::REGION && read.offset == offset!(counter::OFFSET) {
            block.set(read.offset, self.local_time(read.now));
        } else if read.region == regions::wifi_bb::REGION && read.offset == offset!(noise::OFFSET) {
            let floor = self
                .floor
                .get()
                .place::<{ noise::SIGNED_SIXTEENTH_DB_CODE_START }>(0);
            let word = self
                .status
                .place::<{ noise::BITS_12_18_OPAQUE_START }>(floor);
            let heard = noise::SIGNED_SIXTEENTH_DB_CODE_MASK | noise::BITS_12_18_OPAQUE_MASK;
            block.put(read.offset, heard, word);
        } else if read.region == regions::wifi_mac::REGION
            && read.offset == offset!(rx_error_dump::OFFSET + 4)
        {
            // What the baseband counts beside the access point's half of the dump of errors, which nothing of ours reads.
            //
            // SOURCE: HW_WIFIMAC_ERROR_DUMP_OF_A_STRANGER_20261224: the word read 0x07860000 behind the start.
            let heard = rx_error_dump::BB_ERROR_CODE_MASK
                | rx_error_dump::BITS_8_15_OPAQUE_MASK
                | rx_error_dump::BITS_27_31_OPAQUE_MASK;
            block.put(read.offset, heard, 0);
        } else {
            // No word of the air's.
        }
    }

    fn written(&self, _block: &mut BlockWords<'_>, _write: &Write) {}

    fn facts(&self, region: Region) -> Option<&'static BlockFacts> {
        facts::of(region)
    }
}
