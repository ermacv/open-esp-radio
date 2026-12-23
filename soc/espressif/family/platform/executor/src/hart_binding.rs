//! The executor route and its affine execution token name the same hart.

pub(crate) fn check<const H: u8, W: oer_soc_espressif_family_interrupt_table::Entry>() {
    const {
        if W::HART != H {
            panic!("executor route is on this hart");
        }
    };
}

/// The proof of a binding of the executor's own lines, its wake and its alarm: no
/// driver enables an interrupt with it, since the executor raises the one and the
/// time driver programs the other.
pub(crate) fn unasked<E: oer_soc_espressif_family_interrupt_table::Entry>(
    _proof: oer_soc_espressif_family_interrupt_table::Bound<E>,
) {
}
