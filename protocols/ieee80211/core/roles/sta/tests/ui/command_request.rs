#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::InstanceChannel;
use oer_protocols_ieee80211_core_roles_sta::machine::{StaRequest, StaTypes, Station};

pub fn submit<'id, T: StaTypes, C: InstanceChannel>(
    station: &mut Station<'_, 'id, T, C>,
    now: oer_portable_time_values::Instant,
    request: StaRequest<'id, T::ConfigurationPath>,
) {
    let result = station.command(now, request);
    #[cfg(ui_reject)]
    let _correlation = request.correlation(); // ui-error: E0382
    #[cfg(not(ui_reject))]
    if let Err(refused) = result {
        let _original = refused.request;
    }
}
