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
    pub fn is_healthy(&mut self) -> bool {
        self.0.status().is_healthy()
    }
    /// MEASURE
    pub fn bare(&mut self) {
        self.0.bare();
    }
    /// MEASURE
    pub fn pause(&self, micros: u32) {
        self.0.pause(micros);
    }
    /// MEASURE
    pub fn four(&mut self) -> [u32; 4] {
        self.0.four()
    }
    /// MEASURE
    pub fn look(&mut self) -> [u32; 2] {
        self.0.look()
    }
    /// MEASURE
    pub fn again(&mut self, repetition: u32, adaptive: u32) {
        self.0.again(repetition, adaptive);
    }
    pub fn random(&mut self) -> Result<u32, hw::entropy::EntropyError> {
        self.0.random()
    }
    pub fn fill(&mut self, bytes: &mut [u8]) -> Result<(), hw::entropy::EntropyError> {
        self.0.fill(bytes)
    }
}

/// The lines of each hart, by its number, that raised an interrupt since the chip's reset though nobody
/// serves them, a bit a line. Each was closed at its first entry.
pub fn unserved_lines() -> [u64; 2] {
    use oer_soc_espressif_esp32s31_hal::system::platform::{Hart, interrupt_controller::unserved};
    [Hart::H0, Hart::H1].map(|hart| {
        unserved(hart).fold(0, |lines, line| {
            lines | 1_u64.checked_shl(line.to_u8().into()).unwrap_or(0)
        })
    })
}
