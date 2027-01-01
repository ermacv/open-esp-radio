//! The HIL services the image mounts.

oer_protocols_hil_agent::image_keys! {
    /// The base module, and the link, the station and the access point services.
    pub KEYS = [
        oer_hil_services_link::Request,
        oer_hil_services_station::Request,
        oer_hil_services_access_point::Request
    ]
}

/// What the image announces in its Hello.
pub const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image {
    keys: KEYS,
    well: oer_hil_agent::SaysWell::Link,
};
