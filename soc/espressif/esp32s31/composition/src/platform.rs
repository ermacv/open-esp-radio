//! The entropy an application's image draws from.
use oer_soc_espressif_esp32s31_hal::peripherals as hw;

/// The unique entropy owner, which draws the image's seeds at boot.
pub struct Entropy(
    hw::entropy::Entropy<oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter>,
);
impl Entropy {
    pub fn new(
        registers: hw::entropy::EntropyRegisters,
        counter: oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
    ) -> Self {
        Self(hw::entropy::Entropy::new(registers, counter))
    }
    pub fn is_healthy(&self) -> bool {
        self.0.status().is_healthy()
    }
    /// MEASURE
    pub fn measure(&mut self, rows: &mut [[u32; 8]; hw::entropy::measure::ROWS]) {
        hw::entropy::measure::run(&mut self.0, rows);
    }
    pub fn random(&mut self) -> Result<u32, hw::entropy::EntropyError> {
        self.0.random()
    }
    pub fn fill(&mut self, bytes: &mut [u8]) -> Result<(), hw::entropy::EntropyError> {
        self.0.fill(bytes)
    }
}
