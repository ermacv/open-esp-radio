#![no_std]
use oer_protocols_ieee80211_core_roles_sta::ftm::FtmTransmission;

pub fn body(mut _transmission: FtmTransmission<'_>) -> u8 {
    #[cfg(ui_reject)]
    {
        _transmission.body[0] = 0; // ui-error: E0616
    }
    _transmission.body()[0]
}
