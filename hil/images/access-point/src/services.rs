//! The HIL services the image mounts.

oer_protocols_hil_agent::image_keys! {
    /// The access point image: the base module, and the link and the access point services.
    pub KEYS = [oer_hil_services_link::Request, oer_hil_services_access_point::Request]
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
    fn the_image_reports_the_base_module_the_link_and_the_access_point() {
        let expected: BTreeSet<Key> = Base::KEYS
            .iter()
            .chain(oer_protocols_hil_agent::evidence::Evidence::KEYS)
            .chain(<oer_hil_services_link::Request as Service>::KEYS)
            .chain(<oer_hil_services_access_point::Request as Service>::KEYS)
            .copied()
            .collect();
        assert_eq!(
            KEYS.keys().iter().copied().collect::<BTreeSet<_>>(),
            expected
        );
    }
}
