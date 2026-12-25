//! The HIL services the image mounts and the key set it reports: the union
//! of the keys of the AES service and of the base module.

oer_protocols_hil_agent::image_keys! {
    /// The image: the base module and the AES service.
    pub(crate) KEYS = [oer_hil_services_aes::Request]
}

/// What the image announces in its Hello.
#[cfg(target_arch = "riscv32")]
pub(crate) const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image {
    keys: KEYS,
    well: oer_hil_agent::SaysWell::Agent,
};

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use oer_protocols_host_link_wire::base::Base;
    use oer_protocols_host_link_wire::{Key, MAX_PAYLOAD, Service};

    #[test]
    fn the_image_reports_the_base_module_and_the_aes_service() {
        let expected: BTreeSet<Key> = Base::KEYS
            .iter()
            .chain(oer_protocols_hil_agent::evidence::Evidence::KEYS)
            .chain(<oer_hil_services_aes::Request as Service>::KEYS)
            .copied()
            .collect();
        assert_eq!(
            KEYS.keys().iter().copied().collect::<BTreeSet<_>>(),
            expected
        );
        assert!(KEYS.keys().windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn an_unwrap_request_of_the_largest_input_fits_one_frame() {
        let request = oer_hil_services_aes::UnwrapKey {
            kek: [0xa5; 16],
            wrapped: heapless::Vec::from_slice(&[0x5a; oer_hil_services_aes::MAX_WRAPPED]).unwrap(),
        };
        let mut buffer = [0; 2 * MAX_PAYLOAD];
        let encoded = postcard::to_slice(&request, &mut buffer).unwrap();
        assert!(encoded.len() <= MAX_PAYLOAD, "{} bytes", encoded.len());
    }
}
