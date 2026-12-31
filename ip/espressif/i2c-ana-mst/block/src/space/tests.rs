//! The transport's values: a block's code and byte address, and a route's
//! read selection.

use super::*;

#[test]
fn a_block_names_its_code_and_an_address_its_block_and_byte() {
    let block = BlockCode::new(0x66);
    assert_eq!(block.code(), 0x66);
    let address = block.register(3);
    assert_eq!((address.block(), address.index()), (0x66, 3));
}

#[test]
fn a_route_s_read_mask_is_the_complemented_selection_with_0xff_above() {
    let route = |read_mask_bits| Route {
        request_code: 0x62,
        command_code: 0x66,
        host: Host::Host1,
        read_select: 0x0102,
        read_mask_bits,
    };
    assert_eq!(route(24).read_mask_octets(), [0xfd, 0xfe, 0xff]);
    assert_eq!(route(32).read_mask_octets(), [0xfd, 0xfe, 0xff]);
    let address = route(24).address(7);
    assert_eq!((address.block(), address.index()), (0x66, 7));
}
