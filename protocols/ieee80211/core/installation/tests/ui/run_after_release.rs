#![no_std]
use oer_protocols_ieee80211_core_installation::{Network, Permit, Request, Spent};
// After a release's request the controller's permit is `Spent`: it asks a
// release alone; a run and a halt take a live permit and cannot be written.
pub fn after<'id>(spent: Spent<'id>) -> Request<'id, u8> {
    #[cfg(ui_reject)]
    let _run = Request::<u8>::run(spent, 6, None); // ui-error: E0308
    #[cfg(ui_reject)]
    let _halt = Request::<u8>::halt(spent, None); // ui-error: E0308
    Request::release(Permit::Spent(spent), Network::Stays, None)
}
