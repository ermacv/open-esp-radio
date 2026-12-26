use oer_portable_values_bounded::bits::U16;

use super::*;

#[test]
fn the_mpdu_length_bound_is_the_length_field_width() {
    let bound = u16::try_from(MAX_ENCODED_MPDU_LEN).unwrap_or(u16::MAX);
    assert!(U16::<{ WifiTxDmaDescriptorControl::LENGTH_WIDTH }>::new(bound).is_ok());
    assert!(U16::<{ WifiTxDmaDescriptorControl::LENGTH_WIDTH }>::new(bound + 1).is_err());
}
