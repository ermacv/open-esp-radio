//! The code of the LP system's bias reference.

/// A code of the bias reference (the ULP bandgap), from which the regulators and the analog
/// blocks have their voltages and currents.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BiasCode(u8);

impl BiasCode {
    /// The code `code`.
    pub const fn new(code: u8) -> Self {
        Self(code)
    }

    /// The code.
    pub const fn get(self) -> u8 {
        self.0
    }
}
