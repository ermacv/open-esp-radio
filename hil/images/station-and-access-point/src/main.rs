#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![forbid(unsafe_code)]

//! The HIL image of a Wi-Fi station and an access point on one radio. What a role has of the host is that role's image's
//! ([`oer_hil_images_station`], [`oer_hil_images_access_point`]); this is the two of them together.

#[cfg(target_arch = "riscv32")]
mod commands;
#[cfg(target_arch = "riscv32")]
mod services;
#[cfg(target_arch = "riscv32")]
mod settings {
    //! The numbers of this application: each role's are those of its own image.
    pub mod start;
}
#[cfg(target_arch = "riscv32")]
mod start;
#[cfg(not(target_arch = "riscv32"))]
fn main() {}
