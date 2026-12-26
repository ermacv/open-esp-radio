#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::{
    PhyRate, PortRates, Protection, SinglePpdu, SingleWent, TxResponse, TxStage,
};
use oer_protocols_ieee80211_wire::he::BssColor;
// A publication is of its call too; what went of it, as plain values, stays.
pub struct Chain<'k, K> {
    pub went: Option<SingleWent>,
    pub plan: Option<SinglePpdu<'k, K>>,
}
pub fn publishes<'id, P: PortRates<'id>>(
    port: &mut P,
    chain: &mut Chain<'_, P::Caps>,
    rate: PhyRate,
) {
    port.on_channel(|_, on| {
        if let Some(rate) = on.rate(rate) { // ui-error: E0521
            let stage = TxStage {
                rate,
                protection: Protection::None,
                response: TxResponse::Ack,
            };
            let plan = stage.in_bss(BssColor::ZERO);
            chain.went = Some(plan.went());
            #[cfg(ui_reject)]
            {
                chain.plan = Some(plan); // ui-error: E0521
            }
        }
    });
}
