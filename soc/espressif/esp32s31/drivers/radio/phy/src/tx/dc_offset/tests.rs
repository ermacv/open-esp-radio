use super::*;

#[test]
fn gain_table_matches_complete_rom_object() {
    assert_eq!(PhyTxDcMode::Wifi.gains(), [0, 128, 256, 32, 160]);
    assert_eq!(PhyTxDcMode::Bluetooth.gains(), [0, 0x80, 0x100]);
}

#[test]
fn dco_adjustment_saturates_at_exact_nine_bit_limits() {
    assert_eq!(
        TransmitDcCode::of(10).moved(CodeDistance::new(20), DcoMove::Down),
        TransmitDcCode::of(0)
    );
    assert_eq!(
        TransmitDcCode::of(500).moved(CodeDistance::new(20), DcoMove::Up),
        TransmitDcCode::of(511)
    );
    assert_eq!(
        TransmitDcCode::of(256).moved(CodeDistance::new(124), DcoMove::Down),
        TransmitDcCode::of(132)
    );
    assert_eq!(
        TransmitDcCode::of(256).moved(CodeDistance::new(124), DcoMove::Up),
        TransmitDcCode::of(380)
    );
}

#[test]
fn twelve_step_search_averages_only_last_four_adjusted_values() {
    let mut search = Search::new(GainPosition::FIRST);
    let mut expected_step = [124, 63, 32, 17, 9, 5, 3, 2, 1, 1, 1, 1].into_iter();
    while search.iteration != PHY_TX_DC_ITERATION_COUNT {
        assert_eq!(search.step.get(), expected_step.next().unwrap());
        search.apply_comparators(TxDcComparators {
            i: OffsetReads::Low,
            q: OffsetReads::Low,
        });
    }
    assert_eq!(search.average(), [511, 511].map(TransmitDcCode::of));
}
