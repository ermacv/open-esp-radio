//! PBUS's operations on the journal of register accesses, each against the accessors with literal
//! values on a second journal.

use crate::on_journal;
use oer_ip_espressif_fe_block::{
    pbus::{PbusPoint, PhyClockPair, SidesForce},
    registers::{
        dictionaries::SideForce,
        mode::WorkModeEnable,
        pbus_command::{DebugModeEnable, Path as PbusPath, Selector},
        status_clock_force::{Bit14Opaque, Bit15Opaque, TxClockEnablePair},
    },
};
use oer_portable_machine_model::{JournalLog, OneBlock, compare_runs};

type Hardware<'l> = on_journal::FrontEnd<'l, OneBlock>;

/// `operation` and `expected` make the same accesses in the same order.
fn same_accesses(
    operation: impl FnOnce(&mut Hardware<'_>),
    expected: impl FnOnce(&mut Hardware<'_>),
) {
    on_journal::same(
        || OneBlock(&oer_ip_espressif_testing_words::FE),
        0,
        operation,
        expected,
    );
}

#[test]
fn a_force_of_the_sides_replaces_both_fields_at_once() {
    // SOURCE(esp32s31): ROM_REV0_PHY_CLOCK_FORCE (`phy_force_txrx_off` at
    // 0x2f827bb0: a fresh read and replacement of bits 11:8, the values 8, 10, 2 and 0).
    for (transmit, receive) in [
        (SideForce::Off, SideForce::Released),
        (SideForce::Off, SideForce::Off),
        (SideForce::Released, SideForce::Off),
        (SideForce::Released, SideForce::Released),
    ] {
        same_accesses(
            |hardware| hardware.pbus.force_sides(SidesForce { transmit, receive }),
            |hardware| {
                hardware.pbus.modify_status_clock_force(|w| {
                    w.set_rx_force(receive).set_tx_force(transmit);
                });
            },
        );
    }
}

/// An answer that gives every nine-bit field of every word a value of its
/// own: word `n`'s fields at bits 0, 9 and 18 read `3n + 1`, `3n + 2` and
/// `3n + 3`.
fn every_field_its_own(read: &oer_portable_machine_model::Read) -> u32 {
    let word = read.offset.get() / 4;
    let field = |place: u32| word.wrapping_mul(3).wrapping_add(place) & 0x1ff;
    field(1) | field(2) << 9 | field(3) << 18
}

type Answer = fn(&oer_portable_machine_model::Read) -> u32;
type Answered<'l> = on_journal::FrontEnd<'l, Answer>;

#[test]
fn each_point_reads_its_own_field() {
    // SOURCE(esp32s31): ROM_REV0_PHY_PBUS (`phy_pbus_rd` and its jump tables at
    // 0x2f84d910 and 0x2f84d924): one read of the point's result word, the
    // point's nine-bit field of it.
    use PbusPath::{First, Second};
    use Selector::{Bb, DcoA, DcoB, Rfrx, RftxA, RftxB};
    type Field = fn(&Answered<'_>) -> oer_portable_values_bounded::bits::U32<9>;
    let fields: [(Selector, PbusPath, Field); 12] = [
        (Rfrx, First, |h| {
            h.pbus.read_read_result_3().bits_18_26_opaque()
        }),
        (Rfrx, Second, |h| {
            h.pbus.read_read_result_3().bits_9_17_opaque()
        }),
        (Bb, First, |h| {
            h.pbus.read_read_result_0().bits_9_17_opaque()
        }),
        (Bb, Second, |h| {
            h.pbus.read_read_result_0().result_window_0_rx_dco()
        }),
        (DcoA, First, |h| {
            h.pbus.read_read_result_1().bits_0_8_opaque()
        }),
        (DcoA, Second, |h| {
            h.pbus.read_read_result_2().bits_18_26_opaque()
        }),
        (DcoB, First, |h| {
            h.pbus.read_read_result_2().bits_9_17_opaque()
        }),
        (DcoB, Second, |h| {
            h.pbus.read_read_result_2().bits_0_8_opaque()
        }),
        (RftxA, First, |h| {
            h.pbus.read_read_result_3().bits_0_8_opaque()
        }),
        (RftxA, Second, |h| {
            h.pbus.read_read_result_4().bits_18_26_opaque()
        }),
        (RftxB, First, |h| {
            h.pbus.read_read_result_4().bits_9_17_opaque()
        }),
        (RftxB, Second, |h| {
            h.pbus.read_read_result_4().bits_9_17_opaque()
        }),
    ];
    let on = |log: &mut JournalLog<Answer>, run: &dyn Fn(&Answered<'_>) -> u32| {
        on_journal::on_journal(log, 0, |hardware| run(hardware))
    };
    for (selector, path, field) in fields {
        let (mut read, mut expected) = (0, 0);
        let difference = compare_runs(
            || every_field_its_own as Answer,
            |log| {
                read = on(log, &|hardware| {
                    u32::from(
                        hardware
                            .pbus
                            .read_result(PbusPoint::new(selector, path))
                            .get(),
                    )
                });
            },
            |log| expected = on(log, &|hardware| field(hardware).get()),
        );
        assert_eq!(difference, None, "{selector:?} {path:?}");
        assert_eq!(read, expected, "{selector:?} {path:?}");
    }
}

#[test]
fn each_point_reads_its_own_result_and_the_fifth_selector_one_for_both_paths() {
    use oer_portable_machine_model::Read;
    // Every word answers an image of its own: a field read from it names
    // the word and its place in it.
    let answers = |read: &Read| read.offset.get().wrapping_mul(0x9e37_79b1).rotate_left(7);
    let selectors = [
        Selector::Rfrx,
        Selector::Bb,
        Selector::DcoA,
        Selector::DcoB,
        Selector::RftxA,
        Selector::RftxB,
    ];
    let mut results = Vec::new();
    for selector in selectors {
        for path in [PbusPath::First, PbusPath::Second] {
            let mut log = JournalLog::new(answers);
            let result = on_journal::on_journal(&mut log, 0, |hardware| {
                hardware
                    .pbus
                    .read_result(PbusPoint::new(selector, path))
                    .get()
            });
            // One read of one word, a nine-bit result.
            let accesses = log.accesses();
            assert_eq!(accesses.len(), 1, "{selector:?} {path:?}");
            assert!(result < 1 << 9, "{selector:?} {path:?}");
            results.push(((selector, path), result));
        }
    }
    // The fifth selector answers both paths from one window.
    let fifth: Vec<u16> = results
        .iter()
        .filter(|((selector, _), _)| *selector == Selector::RftxB)
        .map(|(_, result)| *result)
        .collect();
    assert_eq!(fifth.len(), 2);
    assert_eq!(fifth[0], fifth[1]);
    // The other points, and the fifth once, read eleven different results.
    let mut distinct: Vec<u16> = results
        .iter()
        .filter(|((selector, path), _)| *selector != Selector::RftxB || *path == PbusPath::First)
        .map(|(_, result)| *result)
        .collect();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(distinct.len(), 11, "{results:?}");
}

#[test]
fn the_rx_clock_pair_sets_both_its_bits_together() {
    // SOURCE(esp32s31): ROM_REV0_PHY_CLOCK_FORCE (`phy_set_rxclk_en` at 0x2f827cf6:
    // one read-modify-write of bits 14 and 15).
    for (pair, first, second) in [
        (
            PhyClockPair::Enabled,
            Bit14Opaque::Enabled,
            Bit15Opaque::Enabled,
        ),
        (
            PhyClockPair::Disabled,
            Bit14Opaque::Disabled,
            Bit15Opaque::Disabled,
        ),
    ] {
        same_accesses(
            |hardware| hardware.pbus.set_rx_clock_pair(pair),
            |hardware| {
                hardware.pbus.modify_status_clock_force(|w| {
                    w.set_bit_14_opaque(first).set_bit_15_opaque(second);
                });
            },
        );
    }
}

#[test]
fn the_tx_clock_pair_sets_its_field() {
    // SOURCE(esp32s31): ROM_REV0_PHY_CLOCK_FORCE (`phy_set_txclk_en` at 0x2f827cd2:
    // one read-modify-write of the pair).
    for (pair, field) in [
        (PhyClockPair::Enabled, TxClockEnablePair::Enabled),
        (PhyClockPair::Disabled, TxClockEnablePair::Disabled),
    ] {
        same_accesses(
            |hardware| hardware.pbus.set_tx_clock_pair(pair),
            |hardware| {
                hardware.pbus.modify_status_clock_force(|w| {
                    w.set_tx_clock_enable_pair(field);
                });
            },
        );
    }
}

#[test]
fn the_rxiq_root_status_sets_its_two_bits_one_after_the_other_and_clears_the_second() {
    // SOURCE(esp32s31): BLOB_LIBPHY_PHY_RXIQ_CAL_INIT: two read-modify-writes, bit 14
    // then bit 15; the suffix clears bit 15.
    same_accesses(
        |hardware| {
            hardware.pbus.configure_rxiq_root_status();
            hardware.pbus.clear_rxiq_root_status_second();
        },
        |hardware| {
            let pbus = &mut hardware.pbus;
            pbus.modify_status_clock_force(|w| {
                w.set_bit_14_opaque(Bit14Opaque::Enabled);
            });
            pbus.modify_status_clock_force(|w| {
                w.set_bit_15_opaque(Bit15Opaque::Enabled);
            });
            pbus.modify_status_clock_force(|w| {
                w.set_bit_15_opaque(Bit15Opaque::Disabled);
            });
        },
    );
}

#[test]
fn the_front_end_s_pbus_edge_sets_bit_20_of_the_first_result_word() {
    // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_INIT: its first edge.
    same_accesses(
        |hardware| hardware.pbus.initialize_front_end(),
        |hardware| {
            hardware.pbus.modify_read_result_0(|w| {
                w.set_bit_20_opaque();
            });
        },
    );
}

/// SOURCE(esp32s31): ROM_REV0_PHY_PBUS (`phy_pbus_force_mode`): the work mode in `MODE`, the debug
/// mode in the command word.
#[test]
fn each_mode_is_one_read_modify_write_of_its_own_word() {
    for (work, debug) in [
        (WorkModeEnable::Enabled, DebugModeEnable::Enabled),
        (WorkModeEnable::Disabled, DebugModeEnable::Disabled),
    ] {
        same_accesses(
            |hardware| {
                hardware.pbus.set_work_mode(work);
                hardware.pbus.set_debug_mode(debug);
            },
            |hardware| {
                hardware.pbus.modify_mode(|w| {
                    w.set_work_mode_enable(work);
                });
                hardware.pbus.modify_pbus_command(|w| {
                    w.set_debug_mode_enable(debug);
                });
            },
        );
    }
}
