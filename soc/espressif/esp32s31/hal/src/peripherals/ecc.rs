//! The ECC accelerator's owners: its words and its status
//! (`ip/espressif/ecc`), and the power of its memories. Its gate and its reset
//! are lent by the crypto clocks (`Hardware::crypto_clocks`). Adopting the
//! parts performs no hardware writes.

pub use oer_ip_espressif_ecc_block::{
    Calculation, Done, Ecc, Memory, ModBase, Number, Polled, Polling, Raising, ResetLine, Right,
    SecurityMode, VerificationResult, WorkMode,
    registers::{Engine, Status},
    split,
};
use oer_portable_machine_mmio::At;
pub use oer_soc_espressif_esp32s31_ip_hp_sys_block::EccMemories;
use oer_soc_espressif_esp32s31_pac::{efuse, hp_sys_clkrst, instances, ownership::EccPeripherals};

/// Where the accelerator lies.
pub type EccPlacement = At<instances::Ecc>;

/// Where its memories' power lies.
pub type EccMemoriesPlacement = At<instances::HpSys>;

/// The accelerator, split once from Root.
pub struct EccParts {
    /// The driver's words.
    pub engine: Engine<EccPlacement>,
    /// The status of a calculation, source 57's, of which the driver and the
    /// interrupt's handler each hold a value ([`split`]).
    pub status: Status<EccPlacement>,
    pub memories: EccMemories,
    pub surroundings: EccSurroundings,
}

/// What else the accelerator's clock and its constant-time mode hang on, as
/// the words themselves: no operation is over them yet.
pub struct EccSurroundings {
    /// The divider after the crypto blocks' selector, HMAC's, ECC's and
    /// ECDSA's.
    pub divider: hp_sys_clkrst::EccClockDivider,
    /// The eFuse's forced constant-time mode and DPA level.
    pub fuses: efuse::EccFuses,
}

impl EccParts {
    pub(crate) fn new(parts: EccPeripherals) -> Self {
        Self {
            engine: parts.ecc_engine,
            status: parts.ecc_status,
            memories: EccMemories::new(parts.ecc_memory_power),
            surroundings: EccSurroundings {
                divider: parts.ecc_clock_divider,
                fuses: parts.ecc_fuses,
            },
        }
    }
}
