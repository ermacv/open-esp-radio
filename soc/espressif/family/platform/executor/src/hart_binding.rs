//! The executor route and its affine execution token name the same hart.

pub(crate) fn check<const H: u8, W: oer_soc_espressif_family_platform_interrupt_table::Entry>() {
    const {
        if W::HART != H {
            panic!("executor route is on this hart");
        }
    };
}
