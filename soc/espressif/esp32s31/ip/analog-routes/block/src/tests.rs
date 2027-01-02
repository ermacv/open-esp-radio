//! The chip's routes.

use oer_soc_espressif_esp32s31_pac::analog_i2c::{self, Host, Route};

use super::*;

/// The normal profile's way to a block on each host, written out, and an address that no host serves.
/// SOURCE: ROM_REV0_PHY_I2C (the normal profile's block table).
#[test]
fn a_byte_is_routed_by_the_normal_profile_and_one_of_no_host_is_none() {
    let route = |code, host, read_select| Route {
        request_code: code,
        command_code: code,
        host,
        read_select,
        read_mask_bits: 24,
    };
    for (address, way) in [
        (
            analog_i2c::bbtop::rf_close_control::ADDRESS,
            route(0x67, Host::Host1, 4),
        ),
        (
            analog_i2c::txrf::byte_0a_opaque::PHY_SET_RATE_CLASS.address(),
            route(0x6b, Host::Host1, 8),
        ),
        (
            analog_i2c::saradc::adc_sar2_initial_code_high_addr::ADC_SAR2_INITIAL_CODE_HIGH_ADDR
                .address(),
            route(0x69, Host::Host0, 0x800),
        ),
    ] {
        let byte = routed(address).expect("a host serves it");
        assert_eq!((byte.route(), byte.address()), (way, address));
    }
    assert_eq!(routed(Address::new(0xff, 0)), None);
    let field = analog_i2c::txrf::byte_0a_opaque::PHY_SET_RATE_CLASS;
    let on_its_byte = routed_field(field).expect("a host serves it");
    assert!(field.same_lanes(on_its_byte));
}
