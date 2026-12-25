#[path = "__SOFTWARE_LINE__"]
mod software_line;
use software_line::SoftwareInterrupt;
#[cfg(ui_reject)]
const INDEX: u8 = 2;
#[cfg(not(ui_reject))]
const INDEX: u8 = 1;
pub fn identity() -> SoftwareInterrupt {
    SoftwareInterrupt::constant::<INDEX>()
}
