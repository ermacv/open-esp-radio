use super::*;

#[test]
fn gain_table_matches_complete_rom_object() {
    assert_eq!(
        (0..PHY_TX_DC_GAIN_COUNT)
            .map(tx_bb_gain)
            .collect::<std::vec::Vec<_>>(),
        [0, 128, 256, 32, 160]
    );
    assert_eq!(tx_bb_gain(5), 128);
}

#[test]
fn dco_adjustment_saturates_at_exact_nine_bit_limits() {
    assert_eq!(adjusted_dco(10, 20, DcoMove::Down), 0);
    assert_eq!(adjusted_dco(500, 20, DcoMove::Up), 511);
    assert_eq!(adjusted_dco(256, 124, DcoMove::Down), 132);
    assert_eq!(adjusted_dco(256, 124, DcoMove::Up), 380);
}

#[test]
fn twelve_step_search_averages_only_last_four_adjusted_values() {
    let mut search = Search::new(GainPosition::FIRST);
    let mut expected_step = [124, 63, 32, 17, 9, 5, 3, 2, 1, 1, 1, 1].into_iter();
    while search.iteration != PHY_TX_DC_ITERATION_COUNT {
        assert_eq!(search.step, expected_step.next().unwrap());
        search.apply_comparators([false, false]);
    }
    assert_eq!(search.average(), [511, 511]);
}
