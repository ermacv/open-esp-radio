//! The HIL services the image mounts.

#[cfg(not(oer_profile))]
oer_protocols_hil_agent::image_keys! {
    /// The station image: the base module and the station service.
    pub KEYS = [oer_hil_services_station::Request]
}
#[cfg(oer_profile)]
oer_protocols_hil_agent::image_keys! {
    /// The same, and the sampler beside it.
    pub KEYS = [oer_hil_services_profile::sampler::Request, oer_hil_services_station::Request]
}

/// What the image announces in its Hello.
#[cfg(target_arch = "riscv32")]
pub const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image {
    keys: KEYS,
    well: oer_hil_agent::SaysWell::Link,
};

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use oer_protocols_host_link_wire::base::Base;
    use oer_protocols_host_link_wire::{Key, Service};

    #[test]
    fn the_image_reports_the_base_module_and_the_station_service() {
        let expected: BTreeSet<Key> = Base::KEYS
            .iter()
            .chain(oer_protocols_hil_agent::evidence::Evidence::KEYS)
            .chain(<oer_hil_services_station::Request as Service>::KEYS)
            .copied()
            .collect();
        assert_eq!(
            KEYS.keys().iter().copied().collect::<BTreeSet<_>>(),
            expected
        );
    }
}
