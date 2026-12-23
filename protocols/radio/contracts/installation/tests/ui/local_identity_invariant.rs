#![no_std]
use oer_protocols_radio_contracts_installation::LocalId;

pub fn select<'long: 'short, 'short>(
    own: LocalId<'short>,
    longer: LocalId<'long>,
) -> LocalId<'short> {
    #[cfg(ui_reject)]
    return longer; // ui-error: lifetime may not live long enough
    #[cfg(not(ui_reject))]
    own
}
