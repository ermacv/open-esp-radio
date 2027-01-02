//! The HIL services the image mounts.

#[cfg(all(not(oer_profile), not(feature = "names")))]
oer_protocols_hil_agent::image_keys! {
    /// The station image: the base module, and the link and the station services.
    pub KEYS = [oer_hil_services_link::Request, oer_hil_services_station::Request]
}
#[cfg(all(oer_profile, not(feature = "names")))]
oer_protocols_hil_agent::image_keys! {
    /// The same, and the sampler beside it.
    pub KEYS = [oer_hil_services_profile::sampler::Request, oer_hil_services_link::Request, oer_hil_services_station::Request]
}
#[cfg(all(not(oer_profile), feature = "names"))]
oer_protocols_hil_agent::image_keys! {
    /// The station image, and the service of names.
    pub KEYS = [oer_hil_services_names::Request, oer_hil_services_link::Request, oer_hil_services_station::Request]
}
#[cfg(all(oer_profile, feature = "names"))]
oer_protocols_hil_agent::image_keys! {
    /// The same, and the sampler beside it.
    pub KEYS = [oer_hil_services_profile::sampler::Request, oer_hil_services_names::Request, oer_hil_services_link::Request, oer_hil_services_station::Request]
}

/// One service more than the images have, for a probe that starts as they do.
#[cfg(target_arch = "riscv32")]
pub trait Extra: Sized {
    type Requests: oer_hil_agent::serve::Serve<Self, Command: oer_hil_agent::serve::Run<Self::Commander>>;
    /// It runs the service's commands.
    type Commander;
    const COMMANDER: Self::Commander;
    /// What the image announces in its Hello, the service's keys among the others.
    const IMAGE: oer_hil_agent::Image;
}

/// The images have none.
#[cfg(target_arch = "riscv32")]
pub struct NoExtra;
#[cfg(target_arch = "riscv32")]
impl Extra for NoExtra {
    type Requests = oer_hil_agent::NoRequests;
    type Commander = ();
    const COMMANDER: () = ();
    const IMAGE: oer_hil_agent::Image = IMAGE;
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
    fn the_image_reports_the_base_module_the_link_and_the_station() {
        let expected: BTreeSet<Key> = Base::KEYS
            .iter()
            .chain(oer_protocols_hil_agent::evidence::Evidence::KEYS)
            .chain(<oer_hil_services_link::Request as Service>::KEYS)
            .chain(<oer_hil_services_station::Request as Service>::KEYS)
            .copied()
            .collect();
        assert_eq!(
            KEYS.keys().iter().copied().collect::<BTreeSet<_>>(),
            expected
        );
    }
}
