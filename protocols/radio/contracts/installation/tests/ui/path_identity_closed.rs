#![no_std]
use oer_protocols_radio_contracts_installation::{LocalId, PathIdentity};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Foreign;

#[cfg(ui_reject)]
impl PathIdentity for Foreign {} // ui-error: E0277

#[cfg(not(ui_reject))]
pub fn accepted<'scope>() {
    fn identity<Id: PathIdentity>() {}
    identity::<LocalId<'scope>>();
}
